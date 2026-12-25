#include "proof.h"

static bool valid(dg_str s) { return dg_utf8_valid((const unsigned char*)s.ptr, s.len); }

#define SIZE_PROOFS(ITEM) \
void proof_grow_items_of_##ITEM(void) { \
    int64_t cap = any_i64(), old = cap; \
    ASSUME(cap >= 0 && cap <= PTRDIFF_MAX / ITEM); \
    void* p = dg_grow(NULL, &cap, ITEM); \
    PROVE(cap > old && __CPROVER_OBJECT_SIZE(p) >= (size_t)cap * ITEM, "room for one more"); \
    dg_free(p); \
} \
void proof_reserve_items_of_##ITEM(void) { \
    int64_t cap = any_i64(), len = any_i64(), more = any_i64(); \
    ASSUME(len >= 0 && len <= cap && more > 0 && cap <= PTRDIFF_MAX / ITEM); \
    void* p = dg_reserve(NULL, &cap, len, more, ITEM); \
    PROVE(cap - len >= more && __CPROVER_OBJECT_SIZE(p) >= (size_t)cap * ITEM, "room for all"); \
    dg_free(p); \
}
SIZE_PROOFS(1)
SIZE_PROOFS(8)
SIZE_PROOFS(24)

void proof_builder_any_size(void) {
    dg_sb sb = { NULL, 0, 0 };
    int64_t extra = any_i64();
    ASSUME(extra >= 0);
    dg_sb_reserve(&sb, extra);
    PROVE(sb.cap >= extra && (extra == 0 || __CPROVER_OBJECT_SIZE(sb.mem) >= (size_t)extra + 16), "room");
    dg_free(sb.mem);
}

void proof_encode_decode(void) {
    uint32_t c = any_u32();
    ASSUME(c <= 0x10FFFF && !(c >= 0xD800 && c <= 0xDFFF));
    char out[4];
    int n = dg_utf8_encode(c, out), used;
    PROVE(n >= 1 && n <= 4 && dg_utf8_valid((const unsigned char*)out, n), "encodes valid utf-8");
    PROVE(dg_utf8_decode((const unsigned char*)out, n, &used) == c && used == n, "decodes what it encoded");
}

void proof_valid_text_is_scalars_u7(void) {
    dg_str s = any_utf8(6);
    int64_t i = 0;
    while (i < s.len) {
        int used;
        uint32_t c = dg_utf8_decode((const unsigned char*)s.ptr + i, s.len - i, &used);
        PROVE(c <= 0x10FFFF && !(c >= 0xD800 && c <= 0xDFFF), "only scalar values");
        i += used;
    }
    PROVE(i == s.len, "ends on a boundary");
    dg_drop_str(&s);
}

static void prove_joined(dg_str r, dg_str a, dg_str b) {
    PROVE(r.len == a.len + b.len, "nothing lost");
    int64_t i = any_i64();
    ASSUME(i >= 0 && i < r.len);
    PROVE(r.ptr[i] == (i < a.len ? a.ptr[i] : b.ptr[i - a.len]), "every byte is in place");
}

void proof_concat_unique_u4(void) {
    dg_str a = any_str_of(8), b = any_str_of(8);
    dg_str r = dg_str_concat(a, b, "");
    if (any_bool()) prove_joined(r, a, b);
    dg_drop_str(&a); dg_drop_str(&b); dg_drop_str(&r);
}

void proof_concat_full_buffer_u4(void) {
    dg_str a = any_str_of(16), b = any_str_of(16);
    dg_str r = dg_str_concat(a, b, "");
    if (any_bool()) prove_joined(r, a, b);
    dg_drop_str(&a); dg_drop_str(&b); dg_drop_str(&r);
}

void proof_concat_shared_u4(void) {
    dg_str a = any_str_of(4), other = any_str_of(4), c = any_str_of(4);
    dg_str b = any_bool() ? a : other;
    dg_str first = dg_str_concat(a, b, ""), second = dg_str_concat(a, c, "");
    if (any_bool()) prove_joined(first, a, b); else prove_joined(second, a, c);
    dg_drop_str(&a); dg_drop_str(&other); dg_drop_str(&c); dg_drop_str(&first); dg_drop_str(&second);
}

void proof_slice_u6(void) {
    dg_str s = any_utf8(5);
    int64_t a = any_i64(), b = any_i64();
    dg_str part = dg_str_slice(s, a, b, "L");
    dg_drop_str(&s);
    PROVE(valid(part), "a slice is valid text and keeps its buffer alive");
    dg_drop_str(&part);
}

void proof_at_u5(void) {
    dg_str s = any_utf8(4);
    int64_t i = any_i64();
    uint32_t c = dg_str_at(s, i, "L");
    PROVE(i >= 0 && i < s.len && c <= 0x10FFFF, "in range or panics");
    dg_drop_str(&s);
}

void proof_trim_u5(void) {
    dg_str s = any_utf8(4);
    dg_str part = dg_str_trim(s);
    dg_drop_str(&s);
    PROVE(valid(part), "trimmed text is valid");
    dg_drop_str(&part);
}

static void drop_parts(dg_list_str l) {
    for (int64_t i = 0; i < l.len; i++) { PROVE(valid(l.data[i]), "every part is valid text"); dg_drop_str(&l.data[i]); }
    dg_free(l.data);
}

void proof_split_u5(void) {
    dg_str s = any_utf8(3), sep = any_utf8(2);
    dg_list_str l = dg_str_split(s, sep);
    dg_drop_str(&s); dg_drop_str(&sep);
    drop_parts(l);
}

void proof_lines_u4(void) {
    dg_str s = any_utf8(3);
    dg_list_str l = dg_str_lines(s);
    dg_drop_str(&s);
    drop_parts(l);
}

void proof_chars_u5(void) {
    dg_str s = any_utf8(4);
    dg_list_char l = dg_str_chars(s);
    PROVE(l.len <= s.len, "no more characters than bytes");
    dg_free(l.data);
    dg_drop_str(&s);
}

void proof_parse_int_u22(void) {
    char digits[20];
    int64_t n = any_i64(), out;
    ASSUME(n >= 0 && n <= 20);
    (void)dg_str_parse_int(dg_str_lit(digits, n), &out);
}

void proof_int_text_round_trip_u7(void) {
    int32_t v = any_i32(); int64_t back;
    ASSUME(v > -100000 && v < 100000);
    dg_sb sb = { NULL, 0, 0 };
    dg_sb_i64(&sb, v);
    dg_str s = dg_sb_finish(&sb);
    PROVE(dg_str_parse_int(s, &back) && back == v, "prints what it parses");
    dg_drop_str(&s);
}
