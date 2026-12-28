#define PANIC_IS_FINE 0
#define DG_ALLOC_CHECK 1
#include "proof.h"
#include "locks.h"

static int64_t clock_ms = 1;
int clock_gettime(clockid_t which, struct timespec* t) {
    (void)which;
    t->tv_sec = 0;
    t->tv_nsec = (long)clock_ms * 1000000;
    return 0;
}
int nanosleep(const struct timespec* wait, struct timespec* left) {
    (void)left;
    PROVE(wait->tv_sec >= 0 && wait->tv_nsec >= 0 && wait->tv_nsec < 1000000000, "a valid sleep");
    clock_ms += wait->tv_nsec / 1000000;
    return 0;
}
int fprintf(FILE* to, const char* format, ...) { (void)to; (void)format; return 0; }
static void another_thread_acts(void) { PROVE(0, "nobody waits for a thread"); }

enum { TIMERS = 6 };
static dg_chan timed[TIMERS];

static bool heap_is_right(void) {
    bool right = true;
    for (int64_t i = 0; i < TIMERS; i++) if (i < dg_x.ntimers) {
        right = right && dg_x.timers[i].c->timer == i + 1;
        right = right && (i == 0 || !dg_timer_less(&dg_x.timers[i], &dg_x.timers[(i - 1) / 2]));
    }
    return right;
}

static void any_timer_heap(int64_t count) {
    dg_x.captimers = count;
    dg_x.timers = (dg_timer*)malloc((size_t)count * sizeof(dg_timer));
    dg_x.ntimers = count;
    dg_x.timer_seq = TIMERS;
    for (int64_t i = 0; i < count; i++) {
        dg_x.timers[i] = (dg_timer){ any_i64(), any_u8() % TIMERS, &timed[i], -1, NULL };
        timed[i].timer = i + 1;
    }
    ASSUME(heap_is_right());
}

void proof_timer_add_u8(void) {
    dg_x.on = true;
    any_timer_heap(4);
    dg_timer t = { any_i64(), 0, &timed[4], -1, NULL };
    dg_timer_add(&dg_x, t);
    PROVE(dg_x.ntimers == 5 && dg_x.captimers == 8 && heap_is_right(), "still a heap, and each channel knows where its timer is");
    PROVE(timed[4].timer > 0 && dg_x.timers[timed[4].timer - 1].at == t.at, "the new timer is in it");
    free(dg_x.timers);
}

static void take_timer(int64_t count, int64_t at) {
    any_timer_heap(count);
    dg_timer t = dg_timer_take(&dg_x, at);
    PROVE(t.c == &timed[at] && t.c->timer == 0, "the asked timer is taken and forgotten");
    PROVE(dg_x.ntimers == count - 1 && heap_is_right(), "still a heap, and each channel knows where its timer is");
    free(dg_x.timers);
}

void proof_timer_take_first_u8(void) { take_timer(5, 0); }
void proof_timer_take_that_moves_up_u8(void) { take_timer(6, 3); }

static const int64_t keys[3] = { 1, 1 + DG_PARK_BUCKETS, 2 };

static void check_parked(int64_t bucket, int n) {
    int seen = 0;
    dg_parked* before = NULL;
    for (dg_parked* p = dg_park_tab[bucket]; p; p = p->next) {
        PROVE(p->prev == before && p->key % DG_PARK_BUCKETS == bucket && p->c->senders > 0, "the bucket is linked both ways");
        before = p;
        seen++;
    }
    PROVE(seen == n, "the bucket holds exactly the waiting tasks");
}

static void expire_first_timer(void) {
    dg_timer t = dg_timer_take(&dg_x, 0);
    dg_chan* c = dg_park_remove((dg_parked*)t.wait);
    PROVE(c == t.c, "the timer and the parked entry share one channel");
    dg_drop_tx(&c);
    int64_t z = 1;
    dg_chan_send(t.c, &z);
    dg_drop_tx(&t.c);
}

static void check_answer(dg_chan** rx, bool answered, int64_t want) {
    int64_t got = -1;
    PROVE(dg_chan_try_recv(*rx, &got) == answered && (!answered || got == want), "one answer, from the event that came first");
    PROVE(!dg_chan_try_recv(*rx, &got), "never a second answer");
    PROVE((*rx)->refs == (answered ? 1 : (*rx)->senders + 1), "no reference is lost");
    dg_drop_rx(rx);
}

static void park_three_unpark(const int64_t* key, int64_t first) {
    dg_chan* rx[3];
    int left = 0;
    for (int i = 0; i < 3; i++) {
        rx[i] = dg_task_park(key[i], INT64_MAX);
        left += key[i] != first;
    }
    check_parked(1, 3);
    dg_task_unpark(first);
    check_parked(1, left);
    for (int i = 0; i < 3; i++) if (key[i] == first) check_answer(&rx[i], true, 0);
    dg_park_end();
    check_parked(1, 0);
    for (int i = 0; i < 3; i++) if (rx[i]) check_answer(&rx[i], false, 0);
    PROVE(dg_live_allocs == 0, "nothing is left");
}

void proof_park_unpark_any_order_u257(void) {
    dg_x.on = true;
    dg_park_last = 1 + DG_PARK_BUCKETS;
    for (int order = 0; order < 8; order++) {
        int64_t key[3];
        for (int i = 0; i < 3; i++) key[i] = keys[order >> i & 1];
        park_three_unpark(key, keys[0]);
    }
}

static void park_two_with_deadlines(int64_t at, int64_t other, bool unpark_first) {
    dg_chan* a = dg_task_park(1, at);
    dg_chan* b = dg_task_park(1 + DG_PARK_BUCKETS, other);
    PROVE(dg_x.ntimers == 2 && a->refs == 3 && b->refs == 3, "the timer owns its own end");
    bool a_first = at <= other;
    PROVE((dg_x.timers[0].c == a) == a_first, "the earlier deadline is first");
    if (unpark_first) {
        dg_task_unpark(1);
        PROVE(dg_x.ntimers == 1 && dg_x.timers[0].c == b && b->timer == 1, "unparking takes the timer away");
        check_answer(&a, true, 0);
        expire_first_timer();
        check_answer(&b, true, 1);
    } else {
        expire_first_timer();
        dg_task_unpark(a_first ? 1 : 1 + DG_PARK_BUCKETS);
        PROVE(dg_x.ntimers == 1, "a late unpark finds nobody");
        check_answer(a_first ? &a : &b, true, 1);
        expire_first_timer();
        check_answer(a_first ? &b : &a, true, 1);
    }
    check_parked(1, 0);
    PROVE(dg_live_allocs == 0 && dg_x.ntimers == 0, "nothing is left");
}

void proof_park_with_deadline_u65(void) {
    dg_x.on = true;
    dg_park_last = 1 + DG_PARK_BUCKETS;
    for (int way = 0; way < 4; way++) park_two_with_deadlines(way & 1 ? 5 : 9, 7, way & 2);
    free(dg_x.timers);
}

typedef struct frame {
    dg_clo clo;
    void* env[1];
    dg_chan *tx, *future, *kids[2];
    dg_group* group;
    int id;
} frame;

enum { OWNER, FIRST, SECOND, INNER, TASKS };
static int ended[TASKS], freed[TASKS];
static int64_t delay[TASKS] = { 0, 1, 2, 3 };
static dg_chan* sleeping[TASKS];
static int panics, inner_kind;
static bool panics_at_once, panicked;
enum { NO_INNER, INNER_IN_GROUP, INNER_AWAITED };

static bool poll_task(dg_clo* c);

static void drop_frame(dg_clo* c) {
    frame* f = (frame*)c;
    freed[f->id]++;
    dg_drop_tx(&f->tx);
}

static dg_chan* start(int id) {
    dg_x.on = true;
    frame* f = (frame*)dg_alloc(sizeof *f);
    memset(f, 0, sizeof *f);
    f->clo.drop = drop_frame;
    f->clo.env = f->env;
    f->clo.envn = 1;
    f->env[0] = &f->tx;
    f->id = id;
    dg_chan* rx = f->tx = dg_chan_new(sizeof(int64_t), NULL);
    dg_task_spawn(&f->clo, poll_task);
    return rx;
}

static bool finish(frame* f, bool with_value) {
    PROVE(++ended[f->id] == 1, "a task ends once");
    for (int i = 0; i < 2; i++) dg_drop_rx(&f->kids[i]);
    dg_drop_rx(&f->future);
    if (f->group) dg_group_end(f->group);
    f->group = NULL;
    int64_t v = f->id;
    if (with_value) dg_chan_send(f->tx, &v);
    return true;
}

static bool panic_in(frame* f) {
    panicked = true;
    dg_task_cancel_on_panic();
    for (int i = 0; i < TASKS; i++) PROVE(ended[i] <= 1 && ended[i] == freed[i], "a cancelled task is freed once");
    for (dg_task* t = dg_x.suspended; t; t = t->anext) PROVE(t->mark == 1, "only the panicking task and its callers are left");
    return finish(f, false);
}

static bool poll_owner(frame* f) {
    if (!f->group) {
        f->group = dg_group_new();
        for (int i = 0; i < 2; i++) {
            if (f->id == FIRST && i == 1) break;
            f->kids[i] = start(f->id == FIRST ? INNER : FIRST + i);
            if (panicked) return finish(f, false);
            dg_group_add(f->group, f->kids[i]);
        }
        if (panics == f->id && panics_at_once) return panic_in(f);
    }
    if (!dg_group_wait(f->group, NULL)) return false;
    int64_t v;
    PROVE(dg_chan_try_recv(f->kids[0], &v), "the group wakes its owner when every child has answered");
    return finish(f, true);
}

static bool poll_leaf(frame* f) {
    if (!f->future) {
        if (panics == f->id && panics_at_once) return panic_in(f);
        if (f->id == FIRST && inner_kind == INNER_AWAITED) f->future = start(INNER);
        else {
            f->future = dg_task_sleep(delay[f->id]);
            sleeping[f->id] = f->future;
        }
        if (panicked) return finish(f, false);
    }
    int64_t v;
    if (!dg_chan_try_recv(f->future, &v)) {
        dg_task_wait(f->future, NULL);
        return false;
    }
    if (panics == f->id) return panic_in(f);
    return finish(f, true);
}

static bool poll_task(dg_clo* c) {
    frame* f = (frame*)c;
    PROVE(!ended[f->id] && !freed[f->id], "a finished task never runs again");
    if (dg_task_cancelled()) return finish(f, false);
    if (f->id == OWNER || (f->id == FIRST && inner_kind == INNER_IN_GROUP)) return poll_owner(f);
    return poll_leaf(f);
}

static void nothing_left(int64_t tasks) {
    for (int i = 0; i < tasks; i++) PROVE(ended[i] == 1 && freed[i] == 1, "every task ended and was freed once");
    PROVE(!dg_x.suspended && dg_x.ntimers == 0, "no task and no timer is left");
    PROVE(dg_live_allocs == 0, "no memory is left");
    free(dg_x.timers);
}

static void wake_up(int id) {
    dg_timer t = dg_timer_take(&dg_x, sleeping[id]->timer - 1);
    int64_t z = 1;
    dg_chan_send(t.c, &z);
    dg_drop_tx(&t.c);
    dg_run_ready(&dg_x);
}

static void panic_case(int who, bool at_once, int inner) {
    panics = who;
    panics_at_once = at_once;
    inner_kind = inner;
    dg_chan* rx = start(OWNER);
    if (!at_once) wake_up(who);
    PROVE(panicked, "the panic happened");
    dg_drop_rx(&rx);
    nothing_left(0);
}

void proof_cancel_child_panics_owner_suspended_u257(void) { panic_case(SECOND, false, NO_INNER); }
void proof_cancel_owner_panics_u257(void) { panic_case(OWNER, true, INNER_IN_GROUP); }
void proof_cancel_eager_child_panics_u257(void) { panic_case(SECOND, true, INNER_AWAITED); }
void proof_cancel_inner_group_panics_u257(void) { panic_case(INNER, false, INNER_IN_GROUP); }
void proof_cancel_awaited_task_panics_u257(void) { panic_case(INNER, false, INNER_AWAITED); }
void proof_cancel_sibling_of_inner_panics_u257(void) { panic_case(SECOND, false, INNER_IN_GROUP); }

static void run_group(int inner, int64_t first, int64_t second) {
    panics = -1;
    inner_kind = inner;
    delay[FIRST] = delay[INNER] = first;
    delay[SECOND] = second;
    dg_chan* rx = start(OWNER);
    dg_run_loop(rx);
    int64_t v;
    PROVE(dg_chan_try_recv(rx, &v) && v == OWNER, "the first task answers");
    dg_drop_rx(&rx);
    nothing_left(inner == NO_INNER ? 3 : 4);
}

void proof_tasks_group_first_child_first_u257(void) { run_group(NO_INNER, 1, 2); }
void proof_tasks_group_second_child_first_u257(void) { run_group(NO_INNER, 2, 1); }
void proof_tasks_group_same_deadline_u257(void) { run_group(NO_INNER, 0, 0); }
void proof_tasks_inner_group_last_u257(void) { run_group(INNER_IN_GROUP, 2, 1); }
void proof_tasks_awaited_task_first_u257(void) { run_group(INNER_AWAITED, 1, 2); }

static void end_early(int inner, bool one_answered) {
    panics = -1;
    inner_kind = inner;
    dg_chan* rx = start(OWNER);
    if (one_answered) wake_up(SECOND);
    dg_tasks_end();
    dg_drop_rx(&rx);
    nothing_left(4);
}

void proof_tasks_end_cancels_inner_group_u257(void) { end_early(INNER_IN_GROUP, false); }
void proof_tasks_end_cancels_awaited_task_u257(void) { end_early(INNER_AWAITED, true); }
