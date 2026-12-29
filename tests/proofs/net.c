#define PANIC_IS_FINE 0
#define DG_ALLOC_CHECK 1
#define DG_OWNER_PAGE 2
#define DG_SLOT_LAST 3
#include "proof.h"
#include "locks.h"

static int closed;
int close(int fd) { (void)fd; closed++; return 0; }
int epoll_ctl(int set, int op, int fd, struct epoll_event* e) { (void)set; (void)op; (void)fd; (void)e; return any_bool() ? 0 : -1; }
static void another_thread_acts(void) { PROVE(0, "nobody waits for a thread"); }

size_t strlen(const char* text) { return __CPROVER_OBJECT_SIZE(text) - 1; }
void* memchr(const void* bytes, int wanted, size_t n) {
    const unsigned char* b = (const unsigned char*)bytes;
    for (size_t i = 0; i < n; i++) if (b[i] == (unsigned char)wanted) return (void*)(b + i);
    return NULL;
}

static int64_t room;
static int os_error;
int* __errno_location(void) { return &os_error; }
ssize_t send(int fd, const void* data, size_t n, int flags) {
    (void)fd;
    (void)flags;
    PROVE(n == 0 || __CPROVER_r_ok(data, n), "only bytes of the buffer are sent");
    PROVE((int64_t)n <= room, "never past the end");
    int64_t sent = any_i64();
    ASSUME(sent >= -1 && sent <= (int64_t)n);
    os_error = EAGAIN;
    return sent;
}

void proof_net_address_u7(void) {
    dg_exec_main();
    dg_str addr = any_str_of(5), msg = { NULL, 0, NULL };
    int64_t colon = -1;
    bool has_nul = false;
    for (int64_t i = 0; i < 5; i++) if (i < addr.len) {
        if (addr.ptr[i] == ':') colon = i;
        has_nul = has_nul || addr.ptr[i] == 0;
    }
    dg_dns* d = NULL;
    int64_t rc = dg_dns_parse(addr, &d, &msg);
    PROVE((rc == 0) == (colon >= 0 && !has_nul), "needs a colon and no NUL byte");
    if (rc == 0) {
        bool brackets = colon >= 2 && addr.ptr[0] == '[' && addr.ptr[colon - 1] == ']';
        int64_t host = 0, port = 0;
        while (d->host[host]) host++;
        while (d->port[port]) port++;
        PROVE(host == colon - 2 * brackets && port == addr.len - colon - 1, "host and port are whole and end with NUL");
        for (int64_t i = 0; i < port; i++) PROVE(d->port[i] == addr.ptr[colon + 1 + i], "the port is copied");
        for (int64_t i = 0; i < host; i++) PROVE(d->host[i] == addr.ptr[brackets + i], "the host is copied without brackets");
        PROVE(d->refs == 1 && d->key == 0 && !d->home, "nothing is asked yet");
        dg_dns_release(d);
    }
    dg_drop_str(&msg);
    dg_drop_str(&addr);
}

void proof_net_send_range_u3(void) {
    dg_exec_main();
    int64_t len = any_i64(), off = any_i64(), sent = -1;
    ASSUME(len >= 0 && len <= 3 << 20);
    char* data = (char*)dg_alloc((size_t)len);
    room = len - (off < 0 || off > len ? 0 : off);
    dg_str msg = { NULL, 0, NULL };
    int64_t rc = dg_net_send(-1, data, len, off, &sent, &msg);
    PROVE(rc == 0 || rc == 5 || rc == 10, "sent, refused or not ready");
    PROVE(off >= 0 && off <= len || rc == 5, "an offset outside the buffer is refused");
    PROVE(rc != 0 || sent >= 0 && sent <= room, "the count stays inside the buffer");
    dg_drop_str(&msg);
    dg_free(data);
}

void proof_net_deadline(void) {
    dg_exec_main();
    int64_t now = any_i64(), ms = any_i64();
    ASSUME(now >= 0);
    int64_t at = dg_deadline(now, ms);
    PROVE(at >= now, "a deadline is never in the past");
    PROVE(ms <= 0 ? at == now : at == INT64_MAX || at - now == ms, "exact, or never");
}

void proof_net_split_text_u7(void) {
    dg_exec_main();
    char bytes[6];
    int64_t n = any_i64();
    ASSUME(n >= 0 && n <= 6);
    int64_t cut = dg_utf8_cut(bytes, n);
    PROVE(cut >= 0 && cut <= n && n - cut <= 3, "at most three bytes wait for the rest of a character");
    PROVE(cut == n || !dg_utf8_valid((const unsigned char*)bytes + cut, n - cut), "only an unfinished character waits");
}

void proof_net_kept_bytes_u5(void) {
    dg_exec_main();
    for (int n = 1; n <= 3; n++) {
        char bytes[4], kept[4];
        dg_part_put(7, bytes, n);
        PROVE(dg_part_take(8, kept) == 0, "another socket does not get them");
        PROVE(dg_part_take(7, kept) == n, "the same socket gets them back");
        for (int i = 0; i < n; i++) PROVE(kept[i] == bytes[i], "unchanged");
        PROVE(dg_part_take(7, kept) == 0 && dg_nparts == 0, "only once");
    }
    free(dg_parts);
}

int fcntl(int fd, int what, ...) { (void)fd; (void)what; return 0; }

static void two_sockets(void) {
    dg_capslots = 2;
    dg_slots = (dg_slot*)calloc(2, sizeof(dg_slot));
    uint32_t gen = any_u32();
    ASSUME(gen <= 0x7ffffffe && !(gen & 1));
    *dg_net_owner(1, true) = gen;
}

void proof_net_stale_handle_u4(void) {
    dg_exec_main();
    two_sockets();
    int64_t old = dg_net_handle(1), other = dg_net_handle(0);
    PROVE(old >= 0 && dg_net_os(old) == 1 && dg_net_os(other) == 0, "an open handle names its socket");
    dg_net_close(old);
    PROVE(closed == 1 && dg_net_os(old) == -1, "a closed handle names nothing");
    dg_net_close(old);
    PROVE(closed == 1, "closing twice closes once");
    int64_t next = dg_net_handle(1), any = any_i64();
    PROVE(next != old && dg_net_os(next) == 1 && dg_net_os(old) == -1, "an old handle never reaches a reused socket");
    int64_t fd = dg_net_os(any);
    PROVE(fd == -1 || any == next && fd == 1 || any == other && fd == 0, "no other number is a handle");
    free(dg_slots);
    free(dg_net_owners[0]);
}

void proof_net_hand_over_u4(void) {
    dg_exec_main();
    dg_main_in.up = true;
    two_sockets();
    dg_u8s held = { NULL, 0, 0 };
    dg_str msg = { NULL, 0, NULL };
    int64_t first = dg_net_handle(1), loose = -1, second = -1, again = -1;
    PROVE(dg_net_detach(first, &loose, &held, &msg) == 0, "an open socket can leave its thread");
    PROVE(dg_net_os(first) == -1 && dg_net_os(loose) == -1, "on its way it belongs to nobody");
    PROVE(dg_net_detach(first, &again, &held, &msg) == 3, "it leaves once");
    dg_x.seat = 2;
    PROVE(dg_net_attach(first, &held, &again, &msg) == 3, "the old handle does not bring it back");
    PROVE(dg_net_attach(loose, &held, &second, &msg) == 0 && dg_net_os(second) == 1, "the next thread owns it");
    PROVE(dg_net_attach(loose, &held, &again, &msg) == 3, "only one thread gets it");
    PROVE(dg_net_os(first) == -1 && dg_net_os(loose) == -1 && closed == 0, "older handles name nothing");
    free(held.data);
    free(dg_slots);
    free(dg_net_owners[0]);
}

static dg_chan* wait_on(dg_chan** list, int64_t at) {
    dg_chan* c = dg_chan_new(sizeof(int64_t), NULL);
    dg_slot_add(list, c);
    return dg_net_limit(c, 0, at);
}

static void check_wait(dg_chan** rx, int64_t want) {
    int64_t got = -1;
    PROVE(dg_chan_try_recv(*rx, &got) && got == want, "one answer: ready, or past the deadline");
    PROVE(!dg_chan_try_recv(*rx, &got) && (*rx)->refs == 1, "never a second answer, and no reference is lost");
    dg_drop_rx(rx);
}

static void wait_and_wake(int64_t first, int64_t second, bool writing) {
    dg_chan** list = writing ? &dg_slots[0].w : &dg_slots[0].r;
    dg_chan* a = wait_on(list, first);
    dg_chan* b = wait_on(list, second);
    PROVE(dg_nwaiters == 2 && dg_x.ntimers == (first != INT64_MAX) + (second != INT64_MAX), "both wait");
    bool late = dg_x.ntimers > 0, a_late = late && dg_x.timers[0].c == a;
    if (late) {
        dg_timer t = dg_timer_take(&dg_x, 0);
        dg_net_expire(&t);
        int64_t z = 1;
        dg_chan_send(t.c, &z);
        dg_drop_tx(&t.c);
        PROVE(dg_nwaiters == 1, "a waiter past its deadline leaves the list");
    }
    dg_slot_wake(list);
    PROVE(dg_nwaiters == 0 && dg_x.ntimers == 0 && !*list, "nobody waits and no timer is left");
    check_wait(&a, a_late);
    check_wait(&b, late && !a_late);
    PROVE(dg_live_allocs == 0, "nothing is left");
}

void proof_net_waiters_u65(void) {
    dg_exec_main();
    dg_capslots = 1;
    dg_slots = (dg_slot*)calloc(1, sizeof(dg_slot));
    wait_and_wake(INT64_MAX, INT64_MAX, false);
    wait_and_wake(5, INT64_MAX, true);
    wait_and_wake(9, 5, false);
    wait_and_wake(5, 5, true);
    free(dg_x.timers);
    free(dg_slots);
}
