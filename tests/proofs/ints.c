#include "proof.h"

#define INT_PROOF(K, T, WIDE, ANY, BITS) \
void proof_add_sub_##K(void) { \
    T a = ANY(), b = ANY(); \
    if (any_bool()) { T r = dg_add_##K(a, b, "L"); PROVE((WIDE)a + (WIDE)b == (WIDE)r, "add is exact or panics"); } \
    else { T r = dg_sub_##K(a, b, "L"); PROVE((WIDE)a - (WIDE)b == (WIDE)r, "sub is exact or panics"); } \
} \
void proof_shift_neg_##K(void) { \
    T a = ANY(), b = ANY(); \
    switch (any_u8() % 4) { \
    case 0: (void)dg_shl_##K(a, b, "L"); PROVE(b >= 0 && (uint64_t)b < BITS, "shl count checked"); break; \
    case 1: (void)dg_shr_##K(a, b, "L"); PROVE(b >= 0 && (uint64_t)b < BITS, "shr count checked"); break; \
    case 2: { T r = dg_neg_##K(a, "L"); PROVE(-(WIDE)a == (WIDE)r, "neg is exact or panics"); break; } \
    default: { T r = dg_abs_##K(a, "L"); PROVE(r >= 0 && ((WIDE)r == (WIDE)a || (WIDE)r == -(WIDE)a), "abs is exact or panics"); } \
    } \
}

#define DIV_MUL_PROOF(K, T, ANY) \
void proof_mul_div_##K(void) { \
    T a = ANY(), b = ANY(); \
    switch (any_u8() % 3) { \
    case 0: { T r = dg_mul_##K(a, b, "L"); PROVE((int64_t)a * b == r, "mul is exact or panics"); break; } \
    case 1: { T r = dg_div_##K(a, b, "L"); PROVE(b != 0 && (int64_t)a / b == r, "div is exact or panics"); break; } \
    default: { T r = dg_mod_##K(a, b, "L"); PROVE(b != 0 && (int64_t)a % b == r, "mod is exact or panics"); } \
    } \
}

int16_t nondet_i16(void);
uint16_t nondet_u16(void);
#define any_i16 nondet_i16
#define any_u16 nondet_u16

INT_PROOF(i8, int8_t, int32_t, any_i8, 8)
INT_PROOF(i16, int16_t, int32_t, any_i16, 16)
INT_PROOF(i32, int32_t, int64_t, any_i32, 32)
INT_PROOF(i64, int64_t, __int128, any_i64, 64)
INT_PROOF(u8, uint8_t, int32_t, any_u8, 8)
INT_PROOF(u16, uint16_t, int32_t, any_u16, 16)
INT_PROOF(u32, uint32_t, int64_t, any_u32, 32)
INT_PROOF(u64, uint64_t, __int128, any_u64, 64)
DIV_MUL_PROOF(i8, int8_t, any_i8)
DIV_MUL_PROOF(u8, uint8_t, any_u8)

void proof_div_i64(void) {
    int64_t a = any_i64(), b = any_i64();
    if (any_bool()) (void)dg_div_i64(a, b, "L"); else (void)dg_mod_i64(a, b, "L");
    PROVE(b != 0 && !(a == INT64_MIN && b == -1), "only defined divisions run");
}

void proof_float_to_int(void) {
    double v = any_f64();
    int64_t r = dg_f2i_s(v, -9223372036854775808.0, 9223372036854775808.0, "L");
    PROVE(v == v, "nan panics");
    (void)r;
}

void proof_to_char(void) {
    uint32_t c = any_bool() ? dg_to_char_u(any_u64(), "L") : dg_to_char_s(any_i64(), "L");
    PROVE(c <= 0x10FFFF && !(c >= 0xD800 && c <= 0xDFFF), "always a scalar value");
}
