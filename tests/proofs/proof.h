#include <stdint.h>
#include <stdbool.h>
#include <stdio.h>

#define ASSUME(c) __CPROVER_assume(c)
#define PROVE(c, what) __CPROVER_assert(c, what)

#ifndef PANIC_IS_FINE
#define PANIC_IS_FINE 1
#endif

_Noreturn void abort(void) { PROVE(PANIC_IS_FINE, "no panic"); ASSUME(0); while (1) {} }
_Noreturn void exit(int code) { (void)code; abort(); }
_Noreturn static void dg_panic_at(const char* at, const char* text, int64_t n) { (void)at; (void)text; (void)n; abort(); }
_Noreturn static void dg_panic_cstr_at(const char* at, const char* text) { (void)at; (void)text; abort(); }
_Noreturn static void dg_panic_cstr(const char* text) { (void)text; abort(); }
_Noreturn static void dg_panic_index(int64_t i, int64_t n, const char* at) { (void)i; (void)n; (void)at; abort(); }
_Noreturn static void dg_panic_boundary(int64_t i, const char* at) { (void)i; (void)at; abort(); }

uint8_t __CPROVER_uninterpreted_hash(uint64_t);
static inline uint64_t dg_hash_int(uint64_t x);

#define main program_main
#include PROGRAM
#undef main

static inline uint64_t dg_hash_int(uint64_t x) {
    uint8_t any = __CPROVER_uninterpreted_hash(x);
    return (uint64_t)any << 60 | any >> 4;
}

void* memmove(void* to, const void* from, size_t n) {
    PROVE(n % sizeof(void*) == 0, "only whole words move");
    void** d = (void**)to;
    void* const* s = (void* const*)from;
    size_t words = n / sizeof(void*);
    if (__CPROVER_POINTER_OFFSET(to) <= __CPROVER_POINTER_OFFSET(from)) for (size_t i = 0; i < words; i++) d[i] = s[i];
    else for (size_t i = words; i > 0; i--) d[i - 1] = s[i - 1];
    return to;
}

int64_t nondet_i64(void);
#define any_i64 nondet_i64
uint64_t nondet_u64(void);
#define any_u64 nondet_u64
int32_t nondet_i32(void);
#define any_i32 nondet_i32
int8_t nondet_i8(void);
#define any_i8 nondet_i8
uint8_t nondet_u8(void);
#define any_u8 nondet_u8
uint32_t nondet_u32(void);
#define any_u32 nondet_u32
double nondet_f64(void);
#define any_f64 nondet_f64
bool nondet_bool(void);
#define any_bool nondet_bool

static dg_str any_str_of(int64_t max) {
    dg_str s = { NULL, any_i64(), NULL };
    ASSUME(s.len >= 0 && s.len <= max);
    if (s.len == 0) return s;
    s.rc = (int64_t*)dg_alloc(2 * sizeof(int64_t) + 16);
    s.rc[0] = 1;
    s.rc[1] = 16;
    s.ptr = (const char*)(s.rc + 2);
    return s;
}

static dg_str any_heap_str(void) { return any_str_of(1); }

static dg_str any_utf8(int64_t max) {
    dg_str s = any_str_of(max);
    ASSUME(dg_utf8_valid((const unsigned char*)s.ptr, s.len));
    return s;
}
