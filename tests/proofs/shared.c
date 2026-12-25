#define PANIC_IS_FINE 0
static void peer_may_run(void);
#define __atomic_add_fetch(...) (peer_may_run(), __atomic_add_fetch(__VA_ARGS__))
#define __atomic_compare_exchange_n(...) (peer_may_run(), __atomic_compare_exchange_n(__VA_ARGS__))
#include "proof.h"
#include "locks.h"

static dg_rc* peer_owner;
static bool peer_drops;
static void peer_may_run(void) {
    if (!peer_drops || any_bool()) return;
    peer_drops = false;
    dg_drop_arc(&peer_owner);
}

static int dropped;
static void drop_value(void* p) { (void)p; dropped++; }

static void drop_strong(dg_rc** p, bool atomic) { if (atomic) dg_drop_arc(p); else dg_drop_rc(p); }
static dg_rc* clone_strong(dg_rc* const* p, bool atomic) { return atomic ? dg_clone_arc(p) : dg_clone_rc(p); }

static void any_owner_order(bool atomic) {
    int64_t value = 7;
    dg_rc *strong[2] = { dg_rc_new(sizeof value, drop_value, &value, atomic), NULL }, *weak[2] = { NULL, NULL };
    weak[0] = dg_rc_downgrade(strong[0]);
    int owners = 1;
    dropped = 0;
    for (int step = 0; step < 4; step++) {
        int s = any_bool(), w = any_bool(), op = any_u8() % 5;
        if (op == 0 && strong[s] && !strong[1 - s]) { strong[1 - s] = clone_strong(&strong[s], atomic); owners++; }
        if (op == 1 && strong[s]) { drop_strong(&strong[s], atomic); owners--; }
        if (op == 2 && strong[s] && !weak[w]) weak[w] = dg_rc_downgrade(strong[s]);
        if (op == 3 && weak[w] && !strong[s]) {
            bool alive = dg_rc_upgrade(weak[w], &strong[s]);
            PROVE(alive == (owners > 0), "upgrade succeeds exactly while an owner is left");
            if (alive) owners++;
        }
        if (op == 4) dg_drop_weak(&weak[w]);
        PROVE(dropped == (owners == 0), "the value is dropped once, with the last owner");
        for (int i = 0; i < 2; i++) if (strong[i]) PROVE(strong[i]->refs == owners && *(int64_t*)dg_rc_val(strong[i]) == 7, "an owner sees the value");
    }
    for (int i = 0; i < 2; i++) { drop_strong(&strong[i], atomic); dg_drop_weak(&weak[i]); }
    PROVE(dropped == 1, "the value is dropped once");
}

void proof_shared_rc_any_order_u5(void) { any_owner_order(false); }
void proof_shared_arc_any_order_u5(void) { any_owner_order(true); }

static void drop_inner(void* p) { dropped++; dg_drop_arcn((dg_rc**)p); }

void proof_shared_nested_owners_u5(void) {
    dg_rc* inner = NULL;
    dg_rc* watch = NULL;
    for (int depth = 0; depth < 2; depth++) {
        dg_rc* outer = dg_rc_new(sizeof inner, drop_inner, &inner, true);
        if (depth == 0) watch = dg_rc_downgrade(outer);
        inner = outer;
    }
    bool kept = any_bool();
    dg_rc* again = NULL;
    if (kept) PROVE(dg_rc_upgrade(watch, &again), "an owned value upgrades");
    dg_drop_arcn(&inner);
    PROVE(dropped == (kept ? 1 : 2), "only values without an owner are dropped");
    dg_drop_arcn(&again);
    PROVE(dropped == 2 && !dg_rc_draining && !dg_rc_dead, "every value of the chain is dropped once");
    dg_drop_weak(&watch);
}

void proof_shared_arc_drop_race_u3(void) {
    int64_t value = 7;
    peer_owner = dg_rc_new(sizeof value, drop_value, &value, true);
    dg_rc* mine = dg_clone_arc(&peer_owner);
    peer_drops = true;
    dg_drop_arc(&mine);
    peer_drops = false;
    dg_drop_arc(&peer_owner);
    PROVE(dropped == 1, "the last of two threads drops the value once");
}

void proof_shared_arc_upgrade_race_u3(void) {
    int64_t value = 7;
    peer_owner = dg_rc_new(sizeof value, drop_value, &value, true);
    dg_rc *watch = dg_rc_downgrade(peer_owner), *got = NULL;
    peer_drops = true;
    if (dg_rc_upgrade(watch, &got)) {
        PROVE(dropped == 0 && *(int64_t*)dg_rc_val(got) == 7, "an upgraded value is alive");
        dg_drop_arc(&got);
    }
    dg_drop_weak(&watch);
    peer_drops = false;
    dg_drop_arc(&peer_owner);
    PROVE(dropped == 1, "the value is dropped once");
}

static void drop_text(void* p) { dropped++; dg_drop_str((dg_str*)p); }

static dg_chan* chan_with(int64_t cap, int64_t max) {
    dg_chan* c = dg_chan_new(sizeof(dg_str), drop_text);
    c->buf = (char*)dg_alloc((size_t)cap * sizeof(dg_str));
    c->cap = cap;
    c->head = any_i64();
    c->len = any_i64();
    ASSUME(c->head >= 0 && c->head < cap && c->len >= 0 && c->len <= max);
    for (int64_t i = 0; i < cap; i++) ((dg_str*)c->buf)[i] = (dg_str){ NULL, 0, NULL };
    for (int64_t i = 0; i < max; i++) if (i < c->len) {
        dg_str s = any_heap_str();
        s.len = i;
        ((dg_str*)c->buf)[(c->head + i) % cap] = s;
    }
    return c;
}

void proof_shared_chan_fifo_u5(void) {
    dg_chan* tx = chan_with(3, 3);
    dg_chan* rx = tx;
    int64_t before = tx->len;
    dg_str extra = any_heap_str();
    extra.len = before;
    dg_chan_send(tx, &extra);
    PROVE(tx->len == before + 1 && tx->len <= tx->cap, "one more value, inside the ring");
    dg_drop_tx(&tx);
    int64_t taken = any_i64();
    ASSUME(taken >= 0 && taken <= before + 1);
    dg_str out;
    for (int64_t i = 0; i < 4; i++) if (i < taken) {
        PROVE(dg_chan_try_recv(rx, &out) && out.len == i, "values come out in the order they went in");
        dg_drop_str(&out);
    }
    PROVE(taken <= before || !dg_chan_try_recv(rx, &out), "an empty channel gives nothing");
    dg_drop_rx(&rx);
    PROVE(dropped == before + 1 - taken, "values nobody received are dropped once");
}

static dg_chan* peer;
static bool peer_sends;
static void another_thread_acts(void) {
    int64_t v = 7;
    if (peer_sends) dg_chan_send(peer, &v); else dg_drop_tx(&peer);
    peer_sends = false;
}

void proof_shared_chan_blocking_u3(void) {
    peer = dg_chan_new(sizeof(int64_t), NULL);
    dg_chan* rx = peer;
    int64_t v = 0;
    bool sends = peer_sends = any_bool();
    if (any_bool()) another_thread_acts();
    PROVE(dg_chan_next(rx, &v) == sends && (!sends || v == 7), "waits for the value or for the closed channel");
    if (sends) PROVE(!dg_chan_next(rx, &v), "then the closed channel ends the loop");
    PROVE(!peer, "the last sender is gone");
    dg_drop_rx(&rx);
}

static void drop_ends(int order) {
    dg_chan* tx[2] = { dg_chan_new(sizeof(int64_t), drop_value), NULL };
    dg_chan* rx[2] = { dg_clone_rx(&tx[0]), NULL };
    tx[1] = dg_clone_tx(&tx[0]);
    rx[1] = tx[0];
    PROVE(tx[0]->senders == 2 && tx[0]->refs == 4, "every end is counted");
    int64_t v = 7;
    dg_chan_send(tx[1], &v);
    dropped = 0;
    int senders = 0, receivers = 0;
    for (int step = 0; step < 4; step++) {
        PROVE(!dropped, "the value lives as long as an end");
        if (order >> step & 1) dg_drop_tx(&tx[senders++]); else dg_drop_rx(&rx[receivers++]);
    }
    PROVE(dropped == 1, "the value nobody received is dropped once");
}

void proof_shared_chan_ends_any_order_u9(void) {
    const int orders[6] = { 3, 5, 6, 9, 10, 12 };
    for (int i = 0; i < 6; i++) drop_ends(orders[i]);
}
