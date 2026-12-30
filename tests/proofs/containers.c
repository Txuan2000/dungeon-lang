#include "proof.h"

static dg_list_str any_list(int64_t cap) {
    dg_list_str l = { (dg_str*)dg_alloc((size_t)cap * sizeof(dg_str)), any_i64(), cap };
    ASSUME(l.len >= 0 && l.len <= cap);
    for (int64_t i = 0; i < cap; i++) if (i < l.len) l.data[i] = any_heap_str();
    return l;
}

static void drop_checked(dg_list_str* l, int64_t len) {
    PROVE(l->len == len && l->len <= l->cap, "the length is right and fits");
    dg_drop_list_str(l);
}

void proof_list_push_u4(void) {
    dg_list_str l = any_list(2);
    int64_t before = l.len;
    dg_f0_push(&l, any_heap_str());
    drop_checked(&l, before + 1);
}

void proof_list_insert_u10(void) {
    dg_list_str l = any_list(2);
    int64_t before = l.len, at = any_i64();
    dg_f1_insert(&l, at, any_heap_str());
    PROVE(at >= 0 && at <= before, "outside the list panics");
    drop_checked(&l, before + 1);
}

void proof_list_remove_u10(void) {
    dg_list_str l = any_list(3);
    int64_t before = l.len, at = any_i64();
    dg_str third = l.data[2];
    dg_str x = dg_f2_remove(&l, at);
    PROVE(at >= 0 && at < before, "outside the list panics");
    PROVE(before < 3 || at == 2 || l.data[1].rc == third.rc, "later items move down");
    dg_drop_str(&x);
    drop_checked(&l, before - 1);
}

void proof_list_clone_u4(void) {
    dg_list_str l = any_list(3);
    int64_t before = l.len;
    dg_list_str c = dg_clone_list_str(&l);
    dg_drop_list_str(&l);
    drop_checked(&c, before);
}

void proof_list_extend_u4(void) {
    dg_list_str l = any_list(1), o = any_list(2);
    int64_t before = l.len, more = o.len;
    dg_extend_list_str(&l, &o, "");
    dg_drop_list_str(&o);
    drop_checked(&l, before + more);
}

void proof_list_index_u17(void) {
    int64_t len = any_i64(), at = any_i64();
    ASSUME(len >= 0 && len <= 16);
    int64_t* items = (int64_t*)dg_alloc(16 * sizeof(int64_t));
    dg_l0 l = { items, len, 16 };
    int64_t v = dg_f3_get(&l, at);
    PROVE(at >= 0 && at < len && v == items[at], "in range or panics");
    dg_drop_l0(&l);
}

static int64_t any_key(void) { int64_t k = any_i64(); ASSUME(k >= 0 && k < 3); return k; }

static void put_key(dg_d0* d, bool* has) { int64_t k = any_key(); dg_f4_put(d, k, any_heap_str()); has[k] = true; }

static void take_key(dg_d0* d, bool* has) {
    int64_t k = any_key();
    dg_t1_Option_str_ old = dg_f5_take(d, k);
    PROVE((old.tag == 0) == has[k], "returns a value exactly when the key was there");
    dg_drop_t1_Option_str_(&old);
    has[k] = false;
}

static void check_dict(dg_d0* d, const bool* has) {
    int64_t k = any_key();
    PROVE(dg_f6_has(d, k) == has[k], "holds exactly what was put in and not taken out");
    PROVE(d->len == has[0] + has[1] + has[2], "the count is right");
    PROVE(d->len <= d->used && d->used <= d->cap, "the entries fit");
    dg_drop_d0(d);
}

void proof_dict_put_take_u10(void) {
    dg_hash_ready = 2;
    dg_d0 d = { 0 };
    bool has[3] = { false, false, false };
    put_key(&d, has);
    put_key(&d, has);
    take_key(&d, has);
    check_dict(&d, has);
}

void proof_dict_reuse_after_take_u10(void) {
    dg_hash_ready = 2;
    dg_d0 d = { 0 };
    bool has[3] = { false, false, false };
    put_key(&d, has);
    take_key(&d, has);
    put_key(&d, has);
    check_dict(&d, has);
}

void proof_dict_put_after_shift_u10(void) {
    dg_hash_ready = 2;
    dg_d0 d = { 0 };
    bool has[3] = { false, false, false };
    put_key(&d, has);
    put_key(&d, has);
    take_key(&d, has);
    put_key(&d, has);
    check_dict(&d, has);
}

static dg_d0 full_dict_of_four(void) {
    dg_d0 d = { 0 };
    d.len = d.used = d.cap = 4;
    d.icap = 8;
    d.keys = (int64_t*)dg_alloc(4 * sizeof(int64_t));
    d.vals = (dg_str*)dg_alloc(4 * sizeof(dg_str));
    d.idx = (int64_t*)dg_alloc(8 * sizeof(int64_t));
    for (int i = 0; i < 4; i++) { d.keys[i] = i; d.vals[i] = (dg_str){ NULL, 0, NULL }; }
    for (int i = 0; i < 8; i++) d.idx[i] = 0;
    return d;
}

void proof_dict_grows_u10(void) {
    dg_hash_ready = 2;
    dg_d0 d = full_dict_of_four();
    int64_t k = any_i64();
    ASSUME(k >= 0 && k < 6);
    dg_f4_put(&d, 4, (dg_str){ NULL, 0, NULL });
    PROVE(d.len == 5 && d.cap == 8 && d.icap == 16, "both tables doubled");
    PROVE(dg_f6_has(&d, k) == (k < 5), "every key is found in the bigger table");
    dg_drop_d0(&d);
}

static bool alive_after(dg_rc** strong, dg_rc** weak) {
    if (*strong) { dg_drop_rc(strong); }
    return dg_f9_alive(weak);
}

void proof_rc_last_owner_frees_u3(void) {
    dg_rc* a = dg_f10_node(any_heap_str());
    dg_rc* b = dg_f7_share(&a);
    if (any_bool()) { dg_rc* t = a; a = b; b = t; }
    dg_drop_rc(&a);
    PROVE(b->refs == 1, "one owner is left");
    dg_drop_rc(&b);
}

void proof_rc_weak_never_dangles_u3(void) {
    dg_rc* a = dg_f10_node(any_heap_str());
    dg_rc* w = dg_f8_watch(&a);
    PROVE(dg_f9_alive(&w), "alive while owned");
    if (any_bool()) {
        dg_drop_weak(&w);
        dg_drop_rc(&a);
    } else {
        PROVE(!alive_after(&a, &w), "gone after the last owner");
        dg_drop_weak(&w);
    }
}
