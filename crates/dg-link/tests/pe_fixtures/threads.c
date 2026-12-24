#define DG_WINDOWS_H 1
#define DG_THREADS 1
/* Dungeon C runtime (embedded by dg-cgen). All symbols are prefixed `dg_`. */
#if (defined(__linux__) || defined(__wasi__)) && !defined(_DEFAULT_SOURCE)
#define _DEFAULT_SOURCE 1 /* std.fs/os/time: stat, dirent, clock_gettime, nanosleep under -std=c11 */
#endif
#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#if defined(_WIN32) && defined(DG_WINDOWS_H) /* set by dg-cgen when threads / OS random are used */
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <ntsecapi.h> /* RtlGenRandom */
#endif

/* ---------------------------------------------------------------- panic */

#if defined(__GNUC__) || defined(__clang__)
#define DG_COLD __attribute__((cold, noinline))
#else
#define DG_COLD
#endif

/* Atomics: GCC/clang builtins on plain integers (refcounts, leak counter, panic flag). */
#define DG_ATOMIC_ADD(p, d) __atomic_add_fetch((p), (d), __ATOMIC_ACQ_REL)

#ifdef __wasm__
#define DG_NO_CB_CATCH /* wasi has no setjmp/longjmp: a panic in a C callback exits at once */
#else
#include <setjmp.h>
#ifdef DG_CUSTOM_SJLJ
/* Cranelift code (`dg-clif`) has no Windows unwind tables, and the CRT's `longjmp` unwinds frame by
   frame (STATUS_BAD_FUNCTION_TABLE): use the helper unit's plain register save/restore instead. */
int dg_sj_set(void* b) __attribute__((returns_twice));
_Noreturn void dg_sj_long(void* b);
#undef setjmp
#undef longjmp
#define setjmp(b) dg_sj_set((void*)(b))
#define longjmp(b, v) dg_sj_long((void*)(b))
#endif
#endif
/* C callbacks (CFnPtr wrappers): a panic inside a callback that C called from within a `c_abi` call
   must not unwind through C frames. The wrapper's jump buffer is `dg_cb_jmp`; the panic path stores the
   message here and longjmps to the wrapper, which returns zero to C. `dg_cabi_out`, run when the c_abi
   call returns to Dungeon, re-raises it.
   Cleanup frames: a function reachable from a callback / Python export registers its owned locals in a
   per-thread stack of `dg_frame`s (`DG_FR_ENTER` .. `DG_FR_LEAVE`). Before the panic path longjmps it
   drops every frame above the wrapper's base (`dg_fr_unwind`), so the aborted call leaks nothing. */
#ifndef DG_NO_CB_CATCH
static _Thread_local jmp_buf* dg_cb_jmp;
typedef struct dg_frame { struct dg_frame* prev; void (*drop)(void**); void** slots; } dg_frame;
static _Thread_local dg_frame* dg_fr_top;
static _Thread_local dg_frame* dg_cb_base;
#define DG_FR_ENTER(dropfn, ...) void* dg_sl[] = { __VA_ARGS__ }; dg_frame dg_fr = { dg_fr_top, dropfn, dg_sl }; dg_fr_top = &dg_fr;
#define DG_FR_LEAVE() (dg_fr_top = dg_fr.prev)
static DG_COLD void dg_fr_unwind(dg_frame* base) {
    while (dg_fr_top && dg_fr_top != base) {
        dg_frame* f = dg_fr_top;
        dg_fr_top = f->prev;
        f->drop(f->slots);
    }
}
#else
#define DG_FR_ENTER(...)
#define DG_FR_LEAVE() ((void)0)
#endif
static _Thread_local int dg_cabi_depth; /* c_abi calls in flight on this thread */
static _Thread_local int dg_cb_pend;
static _Thread_local int64_t dg_cb_len;
static _Thread_local char dg_cb_msg[1024];
#ifdef DG_PYEXT
/* @export_python: while a wrapper's jump buffer is set on this thread, a panic longjmps back to it. */
static _Thread_local jmp_buf* dg_py_jmp;
static _Thread_local dg_frame* dg_py_base;
static _Thread_local char dg_py_msg[256];
#endif

/* Source locations are static "file:line:col" C strings passed (as the last argument, `L`) only to the code that
   can panic, so the happy path stores nothing. `dg_loc_p` is the exception: set just before the few non-inlined
   runtime calls (extern_c fns, channel recv, spawn) whose deep panics have no `L`; read by `dg_panic_bytes`. */
static _Thread_local const char* dg_loc_p;
static _Thread_local const char* dg_cb_loc;
static _Noreturn DG_COLD void dg_panic_at(const char* L, const char* msg, int64_t len) {
#ifndef DG_NO_CB_CATCH
    if (dg_cb_jmp) {
        dg_cb_loc = L;
        size_t k = len > 0 ? (size_t)len : 0;
        if (k > sizeof dg_cb_msg) { k = sizeof dg_cb_msg; while (k > 0 && ((unsigned char)msg[k] & 0xC0) == 0x80) k--; }
        if (k) memcpy(dg_cb_msg, msg, k);
        dg_cb_len = (int64_t)k;
        dg_cb_pend = 1;
        dg_fr_unwind(dg_cb_base); /* after the copy above: msg may live in a dropped value */
        longjmp(*dg_cb_jmp, 1);
    }
#endif
#ifdef DG_PYEXT
    if (dg_py_jmp) {
        size_t k = len > 0 ? (size_t)len : 0, cap = sizeof dg_py_msg - 8;
        if (k > cap) { k = cap; while (k > 0 && ((unsigned char)msg[k] & 0xC0) == 0x80) k--; } /* cut on a UTF-8 boundary */
        memcpy(dg_py_msg, "panic: ", 7);
        if (k) memcpy(dg_py_msg + 7, msg, k);
        dg_py_msg[7 + k] = 0;
        fflush(stdout);
        dg_fr_unwind(dg_py_base);
        longjmp(*dg_py_jmp, 1);
    }
#endif
    static int panicking = 0;
    /* Only the first panicking thread reports and exits; others wait to be killed by exit(). */
    if (__atomic_exchange_n(&panicking, 1, __ATOMIC_ACQ_REL)) for (;;) {}
    fflush(stdout);
    fputs("panic: ", stderr);
    if (len > 0) fwrite(msg, 1, (size_t)len, stderr);
    fputc('\n', stderr);
    if (L && *L) { fputs("  t\xE1\xBA\xA1i ", stderr); fputs(L, stderr); fputc('\n', stderr); }
    fflush(stderr);
    exit(101);
}
static _Noreturn DG_COLD void dg_panic_bytes(const char* msg, int64_t len) { dg_panic_at(dg_loc_p, msg, len); }
static inline void dg_cabi_in(void) { dg_cabi_depth++; }
static DG_COLD void dg_cb_reraise(void) {
    char buf[sizeof dg_cb_msg];
    int64_t n = dg_cb_len;
    memcpy(buf, dg_cb_msg, (size_t)n);
    dg_cb_pend = 0;
    dg_panic_at(dg_cb_loc, buf, n);
}
static inline void dg_cabi_out(void) {
    dg_cabi_depth--;
    if (dg_cb_pend) dg_cb_reraise();
}
static _Noreturn DG_COLD void dg_panic_cstr(const char* msg) { dg_panic_bytes(msg, (int64_t)strlen(msg)); }
static _Noreturn DG_COLD void dg_panic_cstr_at(const char* L, const char* msg) { dg_panic_at(L, msg, (int64_t)strlen(msg)); }
static _Noreturn DG_COLD void dg_panic_overflow(const char* L) { dg_panic_cstr_at(L, "tràn số nguyên"); }
static _Noreturn DG_COLD void dg_panic_div0(const char* L) { dg_panic_cstr_at(L, "chia cho 0"); }
static _Noreturn DG_COLD void dg_panic_cast(const char* L) { dg_panic_cstr_at(L, "chuyển kiểu không vừa"); }
static _Noreturn DG_COLD void dg_panic_oom(void) { dg_panic_cstr_at(NULL, "hết bộ nhớ"); }

/* ---------------------------------------------------------------- memory */

#ifdef DG_ALLOC_CHECK
/* Test-only: count live allocations; main() reports leaks / double frees. */
static int64_t dg_live_allocs = 0;
#define DG_COUNT(d) ((void)DG_ATOMIC_ADD(&dg_live_allocs, (d)))
#else
#define DG_COUNT(d) ((void)0)
#endif

static void* dg_alloc(size_t n) {
    void* p = malloc(n ? n : 1);
    if (!p) dg_panic_oom();
    DG_COUNT(1);
    return p;
}
static void* dg_realloc(void* p, size_t n) {
    void* q = realloc(p, n ? n : 1);
    if (!q) dg_panic_oom();
    if (!p) DG_COUNT(1);
    return q;
}
static void dg_free(void* p) {
    if (p) { DG_COUNT(-1); free(p); }
}
/* Grow a list buffer so that one more element fits. */
static void* dg_grow(void* data, int64_t* cap, size_t elsz) {
    int64_t nc = *cap ? *cap * 2 : 4;
    if (nc < *cap || (uint64_t)nc > (uint64_t)PTRDIFF_MAX / (elsz ? elsz : 1)) dg_panic_oom();
    *cap = nc;
    return dg_realloc(data, (size_t)nc * elsz);
}

/* ---------------------------------------------------------------- str */

typedef struct dg_str { const char* ptr; int64_t len; int64_t* rc; } dg_str;
typedef struct dg_list_str { dg_str* data; int64_t len; int64_t cap; } dg_list_str;
typedef struct dg_list_char { uint32_t* data; int64_t len; int64_t cap; } dg_list_char;

static inline void dg_drop_str(dg_str* s) {
    if (s->rc && DG_ATOMIC_ADD(s->rc, -1) == 0) dg_free(s->rc);
    s->ptr = NULL; s->len = 0; s->rc = NULL;
}
static inline dg_str dg_clone_str(const dg_str* s) {
    if (s->rc) DG_ATOMIC_ADD(s->rc, 1);
    return *s;
}
static inline dg_str dg_str_share(dg_str s, int64_t a, int64_t b) {
    if (s.rc) DG_ATOMIC_ADD(s.rc, 1);
    dg_str r = { s.ptr ? s.ptr + a : s.ptr, b - a, s.rc };
    return r;
}

/* String builder: buffer = [int64_t rc][int64_t cap][bytes...], so finishing never copies and a
   uniquely owned heap str can be appended to in place (see dg_str_concat). */
typedef struct dg_sb { int64_t* mem; int64_t len; int64_t cap; } dg_sb;

static void dg_sb_reserve(dg_sb* sb, int64_t extra) {
    if (sb->len + extra <= sb->cap) return;
    int64_t nc = sb->cap ? sb->cap : 16;
    while (nc < sb->len + extra) { nc *= 2; if (nc <= 0) dg_panic_oom(); }
    sb->mem = (int64_t*)dg_realloc(sb->mem, 2 * sizeof(int64_t) + (size_t)nc);
    sb->cap = nc;
}
static inline void dg_sb_lit(dg_sb* sb, const char* p, int64_t n) {
    if (n <= 0) return;
    dg_sb_reserve(sb, n);
    memcpy((char*)(sb->mem + 2) + sb->len, p, (size_t)n);
    sb->len += n;
}
static inline void dg_sb_byte(dg_sb* sb, char c) { dg_sb_lit(sb, &c, 1); }
static inline void dg_sb_str(dg_sb* sb, dg_str s) { dg_sb_lit(sb, s.ptr, s.len); }
static dg_str dg_sb_finish(dg_sb* sb) {
    dg_str r = { NULL, 0, NULL };
    if (sb->len == 0) { dg_free(sb->mem); return r; }
    sb->mem[0] = 1; sb->mem[1] = sb->cap;
    r.ptr = (const char*)(sb->mem + 2); r.len = sb->len; r.rc = sb->mem;
    return r;
}

/* ---------------------------------------------------------------- utf-8 */

static int dg_utf8_encode(uint32_t c, char* out) {
    if (c < 0x80) { out[0] = (char)c; return 1; }
    if (c < 0x800) { out[0] = (char)(0xC0 | (c >> 6)); out[1] = (char)(0x80 | (c & 0x3F)); return 2; }
    if (c < 0x10000) {
        out[0] = (char)(0xE0 | (c >> 12)); out[1] = (char)(0x80 | ((c >> 6) & 0x3F));
        out[2] = (char)(0x80 | (c & 0x3F)); return 3;
    }
    out[0] = (char)(0xF0 | (c >> 18)); out[1] = (char)(0x80 | ((c >> 12) & 0x3F));
    out[2] = (char)(0x80 | ((c >> 6) & 0x3F)); out[3] = (char)(0x80 | (c & 0x3F)); return 4;
}
/* Decode the scalar at p (valid UTF-8 assumed: every dg_str is valid). */
static uint32_t dg_utf8_decode(const unsigned char* p, int64_t n, int* adv) {
    uint32_t b = p[0];
    if (b < 0x80 || n < 2) { *adv = 1; return b; }
    if (b < 0xE0) { *adv = 2; return ((b & 0x1F) << 6) | (p[1] & 0x3F); }
    if (b < 0xF0 || n < 4) { *adv = 3; return ((b & 0x0F) << 12) | ((p[1] & 0x3Fu) << 6) | (p[2] & 0x3F); }
    *adv = 4;
    return ((b & 0x07) << 18) | ((p[1] & 0x3Fu) << 12) | ((p[2] & 0x3Fu) << 6) | (p[3] & 0x3F);
}
/* Full validation (used for data entering from outside, e.g. files). */
static bool dg_utf8_valid(const unsigned char* p, int64_t n) {
    int64_t i = 0;
    while (i < n) {
        uint32_t b = p[i];
        int k; uint32_t c, lo_;
        if (b < 0x80) { i++; continue; }
        else if ((b & 0xE0) == 0xC0) { k = 1; c = b & 0x1F; lo_ = 0x80; }
        else if ((b & 0xF0) == 0xE0) { k = 2; c = b & 0x0F; lo_ = 0x800; }
        else if ((b & 0xF8) == 0xF0) { k = 3; c = b & 0x07; lo_ = 0x10000; }
        else return false;
        if (i + k >= n) return false;
        for (int j = 1; j <= k; j++) {
            if ((p[i + j] & 0xC0) != 0x80) return false;
            c = (c << 6) | (p[i + j] & 0x3F);
        }
        if (c < lo_ || c > 0x10FFFF || (c >= 0xD800 && c <= 0xDFFF)) return false;
        i += k + 1;
    }
    return true;
}
static inline bool dg_is_boundary(dg_str s, int64_t i) {
    return i == 0 || i == s.len || (i > 0 && i < s.len && (((unsigned char)s.ptr[i]) & 0xC0) != 0x80);
}

/* ---------------------------------------------------------------- fmt */

static void dg_sb_u64(dg_sb* sb, uint64_t v) {
    char buf[24]; int n = 0;
    do { buf[sizeof buf - 1 - n++] = (char)('0' + v % 10); v /= 10; } while (v);
    dg_sb_lit(sb, buf + sizeof buf - n, n);
}
static void dg_sb_i64(dg_sb* sb, int64_t v) {
    if (v < 0) { dg_sb_byte(sb, '-'); dg_sb_u64(sb, (uint64_t)0 - (uint64_t)v); }
    else dg_sb_u64(sb, (uint64_t)v);
}
static inline void dg_sb_char(dg_sb* sb, uint32_t c) {
    char b[4]; dg_sb_lit(sb, b, dg_utf8_encode(c, b));
}
/* Normalize printf %g output: exponent with at least 2 digits, no extra zeros (msvcrt prints 3). */
static void dg_sb_float_text(dg_sb* sb, const char* s) {
    const char* e = strchr(s, 'e');
    bool plain = true;
    for (const char* q = s; *q; q++) if (!(*q == '-' || (*q >= '0' && *q <= '9'))) plain = false;
    if (!e) {
        dg_sb_lit(sb, s, (int64_t)strlen(s));
        if (plain) dg_sb_lit(sb, ".0", 2);
        return;
    }
    dg_sb_lit(sb, s, (int64_t)(e - s) + 2); /* mantissa + "e" + sign */
    const char* d = e + 2;
    while (*d == '0' && strlen(d) > 2) d++;
    dg_sb_lit(sb, d, (int64_t)strlen(d));
}
/* NaN/inf spelled the same on every libc (glibc/musl print "-nan", the Windows CRT "-nan(ind)"). */
static bool dg_sb_nonfinite(dg_sb* sb, double v) {
    if (v != v) { dg_sb_lit(sb, "nan", 3); return true; }
    if (v - v != 0.0) {
        if (v < 0) dg_sb_lit(sb, "-inf", 4); else dg_sb_lit(sb, "inf", 3);
        return true;
    }
    return false;
}
static void dg_fmt_f64(dg_sb* sb, const double* v) {
    if (dg_sb_nonfinite(sb, *v)) return;
    char buf[40];
    for (int p = 15; p <= 17; p++) {
        snprintf(buf, sizeof buf, "%.*g", p, *v);
        if (strtod(buf, NULL) == *v) break;
    }
    dg_sb_float_text(sb, buf);
}
static void dg_fmt_f32(dg_sb* sb, const float* v) {
    if (dg_sb_nonfinite(sb, (double)*v)) return;
    char buf[40];
    for (int p = 6; p <= 9; p++) {
        snprintf(buf, sizeof buf, "%.*g", p, (double)*v);
        if (strtof(buf, NULL) == *v) break;
    }
    dg_sb_float_text(sb, buf);
}
static void dg_fmt_i8(dg_sb* sb, const int8_t* v) { dg_sb_i64(sb, *v); }
static void dg_fmt_i16(dg_sb* sb, const int16_t* v) { dg_sb_i64(sb, *v); }
static void dg_fmt_i32(dg_sb* sb, const int32_t* v) { dg_sb_i64(sb, *v); }
static void dg_fmt_i64(dg_sb* sb, const int64_t* v) { dg_sb_i64(sb, *v); }
static void dg_fmt_u8(dg_sb* sb, const uint8_t* v) { dg_sb_u64(sb, *v); }
static void dg_fmt_u16(dg_sb* sb, const uint16_t* v) { dg_sb_u64(sb, *v); }
static void dg_fmt_u32(dg_sb* sb, const uint32_t* v) { dg_sb_u64(sb, *v); }
static void dg_fmt_u64(dg_sb* sb, const uint64_t* v) { dg_sb_u64(sb, *v); }
static void dg_fmt_bool(dg_sb* sb, const bool* v) {
    if (*v) dg_sb_lit(sb, "true", 4); else dg_sb_lit(sb, "false", 5);
}
static void dg_sb_escaped(dg_sb* sb, uint32_t c, uint32_t quote) {
    if (c == quote || c == '\\') { dg_sb_byte(sb, '\\'); dg_sb_char(sb, c); }
    else if (c == '\n') dg_sb_lit(sb, "\\n", 2);
    else if (c == '\t') dg_sb_lit(sb, "\\t", 2);
    else if (c == '\r') dg_sb_lit(sb, "\\r", 2);
    else if (c == 0) dg_sb_lit(sb, "\\0", 2);
    else dg_sb_char(sb, c);
}
/* Nested (inside composites) display: quoted. */
static void dg_fmt_char(dg_sb* sb, const uint32_t* v) {
    dg_sb_byte(sb, '\''); dg_sb_escaped(sb, *v, '\''); dg_sb_byte(sb, '\'');
}
static void dg_fmt_str(dg_sb* sb, const dg_str* v) {
    dg_sb_byte(sb, '"');
    int64_t i = 0;
    while (i < v->len) {
        int adv;
        uint32_t c = dg_utf8_decode((const unsigned char*)v->ptr + i, v->len - i, &adv);
        dg_sb_escaped(sb, c, '"');
        i += adv;
    }
    dg_sb_byte(sb, '"');
}

/* ---------------------------------------------------------------- checks */

static _Noreturn DG_COLD void dg_panic_index(int64_t i, int64_t n, const char* L) {
    dg_sb sb = { NULL, 0, 0 };
    dg_sb_lit(&sb, "chỉ số ngoài phạm vi: ", (int64_t)strlen("chỉ số ngoài phạm vi: "));
    dg_sb_i64(&sb, i);
    dg_sb_lit(&sb, " (độ dài ", (int64_t)strlen(" (độ dài "));
    dg_sb_i64(&sb, n);
    dg_sb_byte(&sb, ')');
    dg_panic_at(L, (const char*)(sb.mem + 2), sb.len);
}
static inline int64_t dg_idx(int64_t i, int64_t n, const char* L) {
    if (i < 0 || i >= n) dg_panic_index(i, n, L);
    return i;
}
static _Noreturn DG_COLD void dg_panic_boundary(int64_t i, const char* L) {
    dg_sb sb = { NULL, 0, 0 };
    dg_sb_lit(&sb, "chỉ số không nằm ở ranh giới ký tự: ", (int64_t)strlen("chỉ số không nằm ở ranh giới ký tự: "));
    dg_sb_i64(&sb, i);
    dg_panic_at(L, (const char*)(sb.mem + 2), sb.len);
}

/* Integer ops per type: K = suffix, T = type, UT = unsigned type for shifts, S = signed?, MIN, BITS. */
#define DG_INT_OPS(K, T, UT, S, MIN, BITS) \
static inline T dg_add_##K(T a, T b, const char* L) { T r; if (__builtin_add_overflow(a, b, &r)) dg_panic_overflow(L); return r; } \
static inline T dg_sub_##K(T a, T b, const char* L) { T r; if (__builtin_sub_overflow(a, b, &r)) dg_panic_overflow(L); return r; } \
static inline T dg_mul_##K(T a, T b, const char* L) { T r; if (__builtin_mul_overflow(a, b, &r)) dg_panic_overflow(L); return r; } \
static inline T dg_wadd_##K(T a, T b) { T r; (void)__builtin_add_overflow(a, b, &r); return r; } \
static inline T dg_wsub_##K(T a, T b) { T r; (void)__builtin_sub_overflow(a, b, &r); return r; } \
static inline T dg_wmul_##K(T a, T b) { T r; (void)__builtin_mul_overflow(a, b, &r); return r; } \
static inline T dg_div_##K(T a, T b, const char* L) { \
    if (b == 0) dg_panic_div0(L); \
    if (S && a == (T)(MIN) && b == (T)-1) dg_panic_overflow(L); \
    return (T)(a / b); } \
static inline T dg_mod_##K(T a, T b, const char* L) { \
    if (b == 0) dg_panic_div0(L); \
    if (S && a == (T)(MIN) && b == (T)-1) dg_panic_overflow(L); \
    return (T)(a % b); } \
static inline T dg_neg_##K(T a, const char* L) { T r; if (__builtin_sub_overflow((T)0, a, &r)) dg_panic_overflow(L); return r; } \
static inline T dg_abs_##K(T a, const char* L) { return (S && a < (T)0) ? dg_neg_##K(a, L) : a; } \
static inline T dg_shl_##K(T a, T b, const char* L) { \
    if ((int64_t)b < 0 || (int64_t)b >= BITS) dg_panic_overflow(L); \
    return (T)((UT)a << (int)b); } \
static inline T dg_shr_##K(T a, T b, const char* L) { \
    if ((int64_t)b < 0 || (int64_t)b >= BITS) dg_panic_overflow(L); \
    return (T)(a >> (int)b); }

DG_INT_OPS(i8, int8_t, uint32_t, 1, INT8_MIN, 8)
DG_INT_OPS(i16, int16_t, uint32_t, 1, INT16_MIN, 16)
DG_INT_OPS(i32, int32_t, uint32_t, 1, INT32_MIN, 32)
DG_INT_OPS(i64, int64_t, uint64_t, 1, INT64_MIN, 64)
DG_INT_OPS(u8, uint8_t, uint32_t, 0, 0, 8)
DG_INT_OPS(u16, uint16_t, uint32_t, 0, 0, 16)
DG_INT_OPS(u32, uint32_t, uint32_t, 0, 0, 32)
DG_INT_OPS(u64, uint64_t, uint64_t, 0, 0, 64)

/* Checked numeric casts. */
static inline int64_t dg_cast_si(int64_t v, int64_t lo, uint64_t hi, const char* L) {
    if (v < lo || (v > 0 && (uint64_t)v > hi)) dg_panic_cast(L);
    return v;
}
static inline uint64_t dg_cast_ui(uint64_t v, uint64_t hi, const char* L) {
    if (v > hi) dg_panic_cast(L);
    return v;
}
static inline int64_t dg_f2i_s(double v, double lo, double hi, const char* L) {
    if (!(v < hi && (v >= lo || v > lo - 1.0))) dg_panic_cast(L);
    return (int64_t)v;
}
static inline uint64_t dg_f2i_u(double v, double hi, const char* L) {
    if (!(v > -1.0 && v < hi)) dg_panic_cast(L);
    return (uint64_t)v;
}
static inline uint32_t dg_to_char_u(uint64_t v, const char* L) {
    if (v > 0x10FFFF || (v >= 0xD800 && v <= 0xDFFF)) dg_panic_cast(L);
    return (uint32_t)v;
}
static inline uint32_t dg_to_char_s(int64_t v, const char* L) {
    if (v < 0) dg_panic_cast(L);
    return dg_to_char_u((uint64_t)v, L);
}

/* ---------------------------------------------------------------- str ops */

static inline dg_str dg_str_lit(const char* p, int64_t n) { dg_str s = { p, n, NULL }; return s; }
static bool dg_bytes_eq(const char* a, const char* b, int64_t n) { return n == 0 || memcmp(a, b, (size_t)n) == 0; }
static inline bool dg_str_eq(dg_str a, dg_str b) { return a.len == b.len && dg_bytes_eq(a.ptr, b.ptr, a.len); }
static int dg_str_cmp(dg_str a, dg_str b) {
    int64_t n = a.len < b.len ? a.len : b.len;
    int c = n ? memcmp(a.ptr, b.ptr, (size_t)n) : 0;
    if (c) return c < 0 ? -1 : 1;
    return a.len < b.len ? -1 : (a.len > b.len ? 1 : 0);
}
/* `a` is borrowed (the caller drops it afterwards). If it is the sole owner of a heap buffer with spare
   capacity, append in place and return a second reference to the same buffer: `a` keeps its own len, so
   neither it nor any alias observes the bytes past its end. Otherwise copy into a buffer whose capacity
   rounds up to a power of two >= 16, which makes repeated `s += x` amortized O(len(x)). */
static dg_str dg_str_concat(dg_str a, dg_str b) {
    if (a.rc && a.rc != b.rc && a.ptr == (const char*)(a.rc + 2) && __atomic_load_n(a.rc, __ATOMIC_ACQUIRE) == 1
        && a.len + b.len <= a.rc[1]) {
        if (b.len > 0) memcpy((char*)a.ptr + a.len, b.ptr, (size_t)b.len);
        DG_ATOMIC_ADD(a.rc, 1);
        a.len += b.len;
        return a;
    }
    dg_sb sb = { NULL, 0, 0 };
    dg_sb_reserve(&sb, a.len + b.len);
    dg_sb_str(&sb, a); dg_sb_str(&sb, b);
    return dg_sb_finish(&sb);
}
static uint32_t dg_str_at(dg_str s, int64_t i, const char* L) {
    if (i < 0 || i >= s.len) dg_panic_index(i, s.len, L);
    if (!dg_is_boundary(s, i)) dg_panic_boundary(i, L);
    int adv;
    return dg_utf8_decode((const unsigned char*)s.ptr + i, s.len - i, &adv);
}
static dg_str dg_str_slice(dg_str s, int64_t a, int64_t b, const char* L) {
    if (a < 0 || a > s.len) dg_panic_index(a, s.len, L);
    if (b < a || b > s.len) dg_panic_index(b, s.len, L);
    if (!dg_is_boundary(s, a)) dg_panic_boundary(a, L);
    if (!dg_is_boundary(s, b)) dg_panic_boundary(b, L);
    return dg_str_share(s, a, b);
}
static bool dg_char_is_space(uint32_t c) {
    return (c >= 0x09 && c <= 0x0D) || c == 0x20 || c == 0x85 || c == 0xA0 || c == 0x1680 ||
           (c >= 0x2000 && c <= 0x200A) || c == 0x2028 || c == 0x2029 || c == 0x202F ||
           c == 0x205F || c == 0x3000;
}
static inline bool dg_char_is_digit(uint32_t c) { return c >= '0' && c <= '9'; }
/* shortcut: range table of the main alphabetic blocks, not the full Unicode Alphabetic property;
   upgrade to a generated table if a script outside these blocks matters. */
static bool dg_char_is_alpha(uint32_t c) {
    if (c < 0x80) return (c | 0x20) >= 'a' && (c | 0x20) <= 'z';
    static const uint32_t r[][2] = {
        {0xAA, 0xAA}, {0xB5, 0xB5}, {0xBA, 0xBA}, {0xC0, 0xD6}, {0xD8, 0xF6}, {0xF8, 0x2C1},
        {0x2C6, 0x2D1}, {0x370, 0x374}, {0x376, 0x377}, {0x37A, 0x37D}, {0x386, 0x386},
        {0x388, 0x3FF}, {0x400, 0x481}, {0x48A, 0x52F}, {0x531, 0x556}, {0x561, 0x587},
        {0x5D0, 0x5EA}, {0x620, 0x64A}, {0x671, 0x6D3}, {0x904, 0x939}, {0xE01, 0xE30},
        {0x10A0, 0x10FF}, {0x1100, 0x11FF}, {0x1E00, 0x1FBC}, {0x2C00, 0x2CE4},
        {0x3041, 0x3096}, {0x30A1, 0x30FA}, {0x3400, 0x4DBF}, {0x4E00, 0x9FFF},
        {0xAC00, 0xD7A3}, {0xF900, 0xFAFF}, {0xFF21, 0xFF3A}, {0xFF41, 0xFF5A},
    };
    for (size_t i = 0; i < sizeof r / sizeof r[0]; i++) if (c >= r[i][0] && c <= r[i][1]) return true;
    return false;
}
static dg_str dg_str_trim(dg_str s) {
    int64_t a = 0, b = s.len;
    while (a < b) {
        int adv;
        uint32_t c = dg_utf8_decode((const unsigned char*)s.ptr + a, b - a, &adv);
        if (!dg_char_is_space(c)) break;
        a += adv;
    }
    while (b > a) {
        int64_t st = b - 1;
        while (st > a && (((unsigned char)s.ptr[st]) & 0xC0) == 0x80) st--;
        int adv;
        uint32_t c = dg_utf8_decode((const unsigned char*)s.ptr + st, b - st, &adv);
        if (!dg_char_is_space(c)) break;
        b = st;
    }
    return dg_str_share(s, a, b);
}
static bool dg_str_parse_int(dg_str s, int64_t* out) {
    int64_t i = 0; bool neg = false; uint64_t v = 0;
    if (s.len > 0 && (s.ptr[0] == '-' || s.ptr[0] == '+')) { neg = s.ptr[0] == '-'; i = 1; }
    if (i == s.len) return false;
    for (; i < s.len; i++) {
        char c = s.ptr[i];
        if (c < '0' || c > '9') return false;
        if (v > (UINT64_C(1) << 63) / 10) return false;
        v = v * 10 + (uint64_t)(c - '0');
        if (v > (UINT64_C(1) << 63)) return false;
    }
    if (!neg && v > (uint64_t)INT64_MAX) return false;
    *out = neg ? (int64_t)((uint64_t)0 - v) : (int64_t)v;
    return true;
}
static bool dg_str_find(dg_str s, dg_str needle, int64_t from, int64_t* at) {
    for (int64_t i = from; i + needle.len <= s.len; i++)
        if (dg_bytes_eq(s.ptr + i, needle.ptr, needle.len)) { *at = i; return true; }
    return false;
}
static bool dg_str_contains(dg_str s, dg_str n) { int64_t at; return dg_str_find(s, n, 0, &at); }
static bool dg_str_starts_with(dg_str s, dg_str p) { return p.len <= s.len && dg_bytes_eq(s.ptr, p.ptr, p.len); }
static bool dg_str_ends_with(dg_str s, dg_str p) {
    return p.len <= s.len && dg_bytes_eq(s.ptr + (s.len - p.len), p.ptr, p.len);
}
static void dg_rt_push_str(dg_list_str* l, dg_str v) {
    if (l->len == l->cap) l->data = (dg_str*)dg_grow(l->data, &l->cap, sizeof(dg_str));
    l->data[l->len++] = v;
}
/* Rust `str::split` semantics; empty separator yields [s]. */
static dg_list_str dg_str_split(dg_str s, dg_str sep) {
    dg_list_str l = { NULL, 0, 0 };
    if (sep.len == 0) { dg_rt_push_str(&l, dg_str_share(s, 0, s.len)); return l; }
    int64_t start = 0, at;
    while (dg_str_find(s, sep, start, &at)) {
        dg_rt_push_str(&l, dg_str_share(s, start, at));
        start = at + sep.len;
    }
    dg_rt_push_str(&l, dg_str_share(s, start, s.len));
    return l;
}
/* Rust `str::lines` semantics: split on \n, strip one trailing \r, no trailing empty line. */
static dg_list_str dg_str_lines(dg_str s) {
    dg_list_str l = { NULL, 0, 0 };
    int64_t start = 0;
    while (start < s.len) {
        int64_t e = start;
        while (e < s.len && s.ptr[e] != '\n') e++;
        int64_t ce = (e > start && s.ptr[e - 1] == '\r') ? e - 1 : e;
        dg_rt_push_str(&l, dg_str_share(s, start, ce));
        start = e + 1;
    }
    return l;
}
static dg_list_char dg_str_chars(dg_str s) {
    dg_list_char l = { NULL, 0, 0 };
    int64_t i = 0;
    while (i < s.len) {
        int adv;
        uint32_t c = dg_utf8_decode((const unsigned char*)s.ptr + i, s.len - i, &adv);
        if (l.len == l.cap) l.data = (uint32_t*)dg_grow(l.data, &l.cap, sizeof(uint32_t));
        l.data[l.len++] = c;
        i += adv;
    }
    return l;
}

/* ---------------------------------------------------------------- dict support */

static void* dg_realloc_n(void* p, int64_t n, size_t elsz) {
    if (n < 0 || (uint64_t)n > (uint64_t)PTRDIFF_MAX / (elsz ? elsz : 1)) dg_panic_oom();
    return dg_realloc(p, (size_t)n * elsz);
}
/* shortcut: fixed-seed hashes keep output reproducible but are open to HashDoS with adversarial
   keys; add a per-process random seed if untrusted input is hashed at scale. */
static inline uint64_t dg_hash_u64(uint64_t x) { /* splitmix64 finalizer */
    x += UINT64_C(0x9E3779B97F4A7C15);
    x = (x ^ (x >> 30)) * UINT64_C(0xBF58476D1CE4E5B9);
    x = (x ^ (x >> 27)) * UINT64_C(0x94D049BB133111EB);
    return x ^ (x >> 31);
}
static inline uint64_t dg_hash_int(uint64_t x) { return x * UINT64_C(0x9E3779B97F4A7C15); } /* callers use the high bits */
static uint64_t dg_hash_str(dg_str s) { /* FNV-1a, then mixed so low bits are usable */
    uint64_t h = UINT64_C(0xCBF29CE484222325);
    for (int64_t i = 0; i < s.len; i++) { h ^= (unsigned char)s.ptr[i]; h *= UINT64_C(0x100000001B3); }
    return dg_hash_u64(h);
}

/* ---------------------------------------------------------------- format specs */

static void dg_sb_radix_u(dg_sb* sb, uint64_t v, unsigned base, bool upper) {
    const char* dig = upper ? "0123456789ABCDEF" : "0123456789abcdef";
    char buf[64]; int n = 0;
    do { buf[sizeof buf - 1 - n++] = dig[v % base]; v /= base; } while (v);
    dg_sb_lit(sb, buf + sizeof buf - n, n);
}
static void dg_sb_radix_s(dg_sb* sb, int64_t v, unsigned base, bool upper) {
    if (v < 0) { dg_sb_byte(sb, '-'); dg_sb_radix_u(sb, (uint64_t)0 - (uint64_t)v, base, upper); }
    else dg_sb_radix_u(sb, (uint64_t)v, base, upper);
}
/* Fixed notation with `prec` digits after the point (precision capped at 400). */
static void dg_sb_fixed(dg_sb* sb, double v, uint32_t prec) {
    if (dg_sb_nonfinite(sb, v)) return;
    int p = prec > 400 ? 400 : (int)prec;
    size_t cap = 320 + (size_t)p; /* %f of DBL_MAX has 309 integer digits */
    char* buf = (char*)dg_alloc(cap);
    int n = snprintf(buf, cap, "%.*f", p, v);
    if (n > 0) dg_sb_lit(sb, buf, n < (int)cap ? n : (int)cap - 1);
    dg_free(buf);
}
/* Append `tmp` to `out` padded to `width` Unicode scalars; align 0 left, 1 right, 2 center
   (extra fill to the right); `zero` pads with '0' after a leading sign. Frees `tmp`. */
static void dg_sb_pad(dg_sb* out, dg_sb* tmp, uint32_t fill, int align, bool zero, int64_t width) {
    const char* s = tmp->mem ? (const char*)(tmp->mem + 2) : "";
    int64_t n = tmp->len, chars = 0;
    for (int64_t i = 0; i < n; i++) if ((((unsigned char)s[i]) & 0xC0) != 0x80) chars++;
    int64_t pad = width > chars ? width - chars : 0;
    if (zero) {
        int64_t sign = (n > 0 && (s[0] == '-' || s[0] == '+')) ? 1 : 0;
        dg_sb_lit(out, s, sign);
        for (int64_t i = 0; i < pad; i++) dg_sb_byte(out, '0');
        dg_sb_lit(out, s + sign, n - sign);
    } else {
        int64_t left = align == 0 ? 0 : (align == 1 ? pad : pad / 2);
        for (int64_t i = 0; i < left; i++) dg_sb_char(out, fill);
        dg_sb_lit(out, s, n);
        for (int64_t i = left; i < pad; i++) dg_sb_char(out, fill);
    }
    dg_free(tmp->mem);
}

/* ---------------------------------------------------------------- io */

static void dg_print_str(dg_str s) {
    if (s.len > 0) fwrite(s.ptr, 1, (size_t)s.len, stdout);
    fputc('\n', stdout);
}
static _Noreturn void dg_panic_str(dg_str s, const char* L) { dg_panic_at(L, s.ptr, s.len); }

/* ---------------------------------------------------------------- C FFI */

static inline void* dg_nonnull(void* p, const char* L) {
    if (!p) dg_panic_cstr_at(L, "con trỏ null");
    return p;
}
/* Temporary NUL-terminated copy of a str for a C `const char*` param; freed after the call. */
static char* dg_cstr(dg_str s) {
    char* p = (char*)dg_alloc((size_t)s.len + 1);
    if (s.len > 0) memcpy(p, s.ptr, (size_t)s.len);
    p[s.len] = 0;
    return p;
}
static dg_str dg_ptr_to_str(const void* p) {
    dg_sb sb = { NULL, 0, 0 };
    if (p) dg_sb_lit(&sb, (const char*)p, (int64_t)strlen((const char*)p));
    return dg_sb_finish(&sb);
}
/* `array[u8, N]` -> str: bytes up to the first NUL; each invalid byte becomes U+FFFD. */
static dg_str dg_array_to_str(const void* data, int64_t n) {
    const unsigned char* p = (const unsigned char*)data;
    int64_t len = 0;
    while (len < n && p[len]) len++;
    dg_sb sb = { NULL, 0, 0 };
    for (int64_t i = 0; i < len;) {
        unsigned b = p[i];
        int64_t k = b < 0x80 ? 1 : (b & 0xE0) == 0xC0 ? 2 : (b & 0xF0) == 0xE0 ? 3 : (b & 0xF8) == 0xF0 ? 4 : 0;
        if (k && i + k <= len && dg_utf8_valid(p + i, k)) { dg_sb_lit(&sb, (const char*)p + i, k); i += k; }
        else { dg_sb_lit(&sb, "\xEF\xBF\xBD", 3); i++; }
    }
    return dg_sb_finish(&sb);
}
/* Hand-written hex (not %p): same output on every libc. */
static void dg_sb_ptr(dg_sb* sb, const void* p) {
    if (!p) { dg_sb_lit(sb, "ptr(null)", 9); return; }
    dg_sb_lit(sb, "ptr(0x", 6);
    dg_sb_radix_u(sb, (uint64_t)(uintptr_t)p, 16, false);
    dg_sb_byte(sb, ')');
}

#ifdef _WIN32
#include <wchar.h>
#ifndef DG_WINDOWS_H /* no <windows.h> (its macros clash with headers such as raylib's): declare the two we need */
__declspec(dllimport) int __stdcall SetConsoleOutputCP(unsigned int);
__declspec(dllimport) int __stdcall SetConsoleCP(unsigned int);
__declspec(dllimport) int __stdcall MultiByteToWideChar(unsigned int, unsigned long, const char*, int, wchar_t*, int);
#endif
#endif

static void dg_set_owned(dg_str* dst, dg_sb* sb) { dg_drop_str(dst); *dst = dg_sb_finish(sb); }

/* std/fs.dg `read_file_raw`: 0 ok, 1 not found, 2 io error. `path` is borrowed. */
static int64_t dg_fs_read_file(dg_str path, dg_str* out, dg_str* err) {
    dg_sb msg = { NULL, 0, 0 };
    char* cpath = (char*)dg_alloc((size_t)path.len + 1);
    if (path.len > 0) memcpy(cpath, path.ptr, (size_t)path.len);
    cpath[path.len] = 0;
    FILE* f = NULL;
    if ((int64_t)strlen(cpath) == path.len) {
#ifdef _WIN32
        int wn = MultiByteToWideChar(65001, 0, cpath, -1, NULL, 0);
        if (wn > 0) {
            wchar_t* w = (wchar_t*)dg_alloc((size_t)wn * sizeof(wchar_t));
            MultiByteToWideChar(65001, 0, cpath, -1, w, wn);
            errno = 0;
            f = _wfopen(w, L"rb");
            dg_free(w);
        }
#else
        errno = 0;
        f = fopen(cpath, "rb");
#endif
    } else {
        errno = EINVAL;
    }
    if (!f) {
        int e = errno;
        dg_free(cpath);
        if (e == ENOENT) {
            dg_sb_str(&msg, path);
            dg_set_owned(err, &msg);
            return 1;
        }
        dg_sb_str(&msg, path);
        dg_sb_lit(&msg, ": ", 2);
        const char* es = strerror(e);
        dg_sb_lit(&msg, es, (int64_t)strlen(es));
        dg_set_owned(err, &msg);
        return 2;
    }
    dg_free(cpath);
    dg_sb data = { NULL, 0, 0 };
    char buf[65536];
    size_t n;
    while ((n = fread(buf, 1, sizeof buf, f)) > 0) dg_sb_lit(&data, buf, (int64_t)n);
    bool bad = ferror(f) != 0;
    fclose(f);
    if (bad || !dg_utf8_valid(data.mem ? (const unsigned char*)(data.mem + 2) : (const unsigned char*)"", data.len)) {
        dg_free(data.mem);
        dg_sb_str(&msg, path);
        if (bad) dg_sb_lit(&msg, ": lỗi đọc file", (int64_t)strlen(": lỗi đọc file"));
        else dg_sb_lit(&msg, ": không phải UTF-8 hợp lệ", (int64_t)strlen(": không phải UTF-8 hợp lệ"));
        dg_set_owned(err, &msg);
        return 2;
    }
    dg_set_owned(out, &data);
    return 0;
}

/* ---------------------------------------------------------------- closures, list slice */

typedef void (*dg_code)(void); /* generic code pointer; cast back to the real signature to call */
/* Closure value: code + borrowed environment (`envn` capture pointers in the creating frame).
   Code signature: R f(void** env, params...). */
typedef struct dg_fn { dg_code code; void** env; int64_t envn; } dg_fn;

/* Escaping closure (`Ty::Clo`): heap block, refcounted (`rc` counts extra owners, atomic), holding its
   captured values by value. `env[i]` points at the i-th captured value inside the same block. */
typedef struct dg_clo {
    int64_t rc;
    dg_code code;
    void (*drop)(struct dg_clo*); /* drops the captured values */
    void** env;
    int64_t envn;
} dg_clo;
static void dg_drop_clo(dg_clo** p) {
    dg_clo* c = *p;
    *p = NULL;
    if (c && DG_ATOMIC_ADD(&c->rc, -1) < 0) { c->drop(c); dg_free(c); }
}
static dg_clo* dg_clone_clo(dg_clo* const* p) {
    if (*p) DG_ATOMIC_ADD(&(*p)->rc, 1);
    return *p;
}
static void dg_fmt_clo(dg_sb* sb, dg_clo* const* v) { (void)v; dg_sb_lit(sb, "fn", 2); }

static void dg_range_check(int64_t a, int64_t b, int64_t n, const char* L) {
    if (a < 0 || a > n) dg_panic_index(a, n, L);
    if (b < a || b > n) dg_panic_index(b, n, L);
}

/* ---------------------------------------------------------------- std.thread (DG_THREADS) */

#ifdef DG_THREADS
#if defined(__wasi__) || defined(__wasm__)
#error "std.thread không có trên wasm32"
#endif
#ifdef _WIN32
typedef SRWLOCK dg_mutex;
typedef CONDITION_VARIABLE dg_cond;
typedef HANDLE dg_os_thread;
static void dg_mutex_init(dg_mutex* m) { InitializeSRWLock(m); }
static void dg_mutex_destroy(dg_mutex* m) { (void)m; }
static void dg_lock(dg_mutex* m) { AcquireSRWLockExclusive(m); }
static void dg_unlock(dg_mutex* m) { ReleaseSRWLockExclusive(m); }
static void dg_cond_init(dg_cond* c) { InitializeConditionVariable(c); }
static void dg_cond_destroy(dg_cond* c) { (void)c; }
static void dg_cond_wait(dg_cond* c, dg_mutex* m) { SleepConditionVariableSRW(c, m, INFINITE, 0); }
static void dg_cond_broadcast(dg_cond* c) { WakeAllConditionVariable(c); }
#else
#include <pthread.h>
typedef pthread_mutex_t dg_mutex;
typedef pthread_cond_t dg_cond;
typedef pthread_t dg_os_thread;
static void dg_mutex_init(dg_mutex* m) { pthread_mutex_init(m, NULL); }
static void dg_mutex_destroy(dg_mutex* m) { pthread_mutex_destroy(m); }
static void dg_lock(dg_mutex* m) { pthread_mutex_lock(m); }
static void dg_unlock(dg_mutex* m) { pthread_mutex_unlock(m); }
static void dg_cond_init(dg_cond* c) { pthread_cond_init(c, NULL); }
static void dg_cond_destroy(dg_cond* c) { pthread_cond_destroy(c); }
static void dg_cond_wait(dg_cond* c, dg_mutex* m) { pthread_cond_wait(c, m); }
static void dg_cond_broadcast(dg_cond* c) { pthread_cond_broadcast(c); }
#endif

/* A thread spawned on a scope; owned by the scope, freed when the scope ends. */
typedef struct dg_thread {
    dg_os_thread os;
    dg_fn f;                         /* env copied to the heap */
    dg_clo* clo;                     /* spawn_clo: keeps the closure (and f.env targets) alive */
    void* res;                        /* result storage, written by `run` */
    void (*run)(struct dg_thread*);  /* per result type: *res = f() */
    void (*drop)(void*);              /* drops *res; NULL for POD results */
    bool joined;
    struct dg_thread* next;
} dg_thread;
typedef struct dg_scope { dg_thread* threads; } dg_scope;

#ifdef _WIN32
static DWORD WINAPI dg_thread_main(LPVOID t) { ((dg_thread*)t)->run((dg_thread*)t); return 0; }
static bool dg_os_start(dg_thread* t) { t->os = CreateThread(NULL, 0, dg_thread_main, t, 0, NULL); return t->os != NULL; }
static void dg_os_join(dg_thread* t) { WaitForSingleObject(t->os, INFINITE); CloseHandle(t->os); }
#else
static void* dg_thread_main(void* t) { ((dg_thread*)t)->run((dg_thread*)t); return NULL; }
static bool dg_os_start(dg_thread* t) {
    pthread_attr_t a;
    pthread_attr_init(&a);
    pthread_attr_setstacksize(&a, (size_t)8 << 20); /* musl's default (128 KiB) is too small */
    bool ok = pthread_create(&t->os, &a, dg_thread_main, t) == 0;
    pthread_attr_destroy(&a);
    return ok;
}
static void dg_os_join(dg_thread* t) { pthread_join(t->os, NULL); }
#endif

static void dg_run_unit(dg_thread* t) { ((void (*)(void**))t->f.code)(t->f.env); }
static dg_thread* dg_scope_spawn(dg_scope* s, dg_fn f, size_t ressz, void (*run)(dg_thread*), void (*drop)(void*)) {
    dg_thread* t = (dg_thread*)dg_alloc(sizeof *t);
    memset(t, 0, sizeof *t);
    t->f = f;
    t->f.env = NULL;
    if (f.envn > 0) {
        t->f.env = (void**)dg_realloc_n(NULL, f.envn, sizeof(void*));
        memcpy(t->f.env, f.env, (size_t)f.envn * sizeof(void*));
    }
    t->res = dg_alloc(ressz);
    memset(t->res, 0, ressz);
    t->run = run;
    t->drop = drop;
    t->next = s->threads;
    s->threads = t;
    if (!dg_os_start(t)) dg_panic_cstr("không tạo được thread");
    return t;
}
static dg_thread* dg_scope_spawn_clo(dg_scope* s, dg_clo* c, size_t ressz, void (*run)(dg_thread*), void (*drop)(void*)) {
    dg_fn f = { c->code, c->env, c->envn };
    dg_thread* t = dg_scope_spawn(s, f, ressz, run, drop);
    t->clo = c; /* only read by the scope owner, after the join */
    return t;
}
static void* dg_thread_join(dg_thread* t) {
    if (!t->joined) { dg_os_join(t); t->joined = true; }
    return t->res;
}
static void dg_scope_end(dg_scope* s) {
    for (dg_thread* t = s->threads; t; t = t->next) dg_thread_join(t);
    while (s->threads) {
        dg_thread* t = s->threads;
        s->threads = t->next;
        if (t->drop) t->drop(t->res);
        dg_free(t->res);
        dg_free(t->f.env);
        if (t->clo) dg_drop_clo(&t->clo);
        dg_free(t);
    }
}
static void dg_fmt_jh(dg_sb* sb, dg_thread* const* v) { (void)v; dg_sb_lit(sb, "thread.JoinHandle", 17); }

/* Unbounded FIFO of `elsz`-byte values (ring buffer); shared by every Sender/Receiver end. */
typedef struct dg_chan {
    dg_mutex m;
    dg_cond c;
    int64_t refs; /* atomic: every Sender and Receiver end */
    int64_t senders; /* live Sender ends; guarded by m */
    char* buf;
    int64_t head, len, cap;
    size_t elsz;
    void (*drop)(void*);
} dg_chan;
static dg_chan* dg_chan_new(size_t elsz, void (*drop)(void*)) {
    dg_chan* c = (dg_chan*)dg_alloc(sizeof *c);
    memset(c, 0, sizeof *c);
    dg_mutex_init(&c->m);
    dg_cond_init(&c->c);
    c->refs = 2; /* the Sender and the Receiver */
    c->senders = 1;
    c->elsz = elsz;
    c->drop = drop;
    return c;
}
static void dg_chan_send(dg_chan* c, const void* v) {
    dg_lock(&c->m);
    if (c->len == c->cap) {
        int64_t nc = c->cap ? c->cap * 2 : 8;
        char* nb = (char*)dg_realloc_n(NULL, nc, c->elsz);
        for (int64_t i = 0; i < c->len; i++)
            memcpy(nb + (size_t)i * c->elsz, c->buf + (size_t)((c->head + i) % c->cap) * c->elsz, c->elsz);
        dg_free(c->buf);
        c->buf = nb; c->head = 0; c->cap = nc;
    }
    memcpy(c->buf + (size_t)((c->head + c->len) % c->cap) * c->elsz, v, c->elsz);
    c->len++;
    dg_cond_broadcast(&c->c);
    dg_unlock(&c->m);
}
static void dg_chan_take(dg_chan* c, void* out) {
    memcpy(out, c->buf + (size_t)c->head * c->elsz, c->elsz);
    c->head = (c->head + 1) % c->cap;
    c->len--;
}
static void dg_chan_recv(dg_chan* c, void* out) {
    dg_lock(&c->m);
    while (c->len == 0) {
        if (c->senders == 0) { dg_unlock(&c->m); dg_panic_cstr("kênh đã đóng: mọi Sender đã bị hủy"); }
        dg_cond_wait(&c->c, &c->m);
    }
    dg_chan_take(c, out);
    dg_unlock(&c->m);
}
static bool dg_chan_try_recv(dg_chan* c, void* out) {
    dg_lock(&c->m);
    bool ok = c->len > 0;
    if (ok) dg_chan_take(c, out);
    dg_unlock(&c->m);
    return ok;
}
static void dg_chan_release(dg_chan* c) {
    if (DG_ATOMIC_ADD(&c->refs, -1) != 0) return;
    if (c->drop)
        for (int64_t i = 0; i < c->len; i++) c->drop(c->buf + (size_t)((c->head + i) % c->cap) * c->elsz);
    dg_free(c->buf);
    dg_cond_destroy(&c->c);
    dg_mutex_destroy(&c->m);
    dg_free(c);
}
static void dg_drop_tx(dg_chan** p) {
    dg_chan* c = *p;
    *p = NULL;
    if (!c) return;
    dg_lock(&c->m);
    if (--c->senders == 0) dg_cond_broadcast(&c->c); /* wake receivers: they panic */
    dg_unlock(&c->m);
    dg_chan_release(c);
}
static void dg_drop_rx(dg_chan** p) {
    dg_chan* c = *p;
    *p = NULL;
    if (c) dg_chan_release(c);
}
static dg_chan* dg_clone_tx(dg_chan* const* p) {
    dg_chan* c = *p;
    if (c) { dg_lock(&c->m); c->senders++; dg_unlock(&c->m); DG_ATOMIC_ADD(&c->refs, 1); }
    return c;
}
static dg_chan* dg_clone_rx(dg_chan* const* p) {
    if (*p) DG_ATOMIC_ADD(&(*p)->refs, 1);
    return *p;
}
static void dg_fmt_tx(dg_sb* sb, dg_chan* const* v) { (void)v; dg_sb_lit(sb, "thread.Sender", 13); }
static void dg_fmt_rx(dg_sb* sb, dg_chan* const* v) { (void)v; dg_sb_lit(sb, "thread.Receiver", 15); }
#endif /* DG_THREADS */

/* ---------------------------------------------------------------- std.random / std.crypto */

#if defined(_WIN32)
/* RtlGenRandom (advapi32, linked by default; no -lbcrypt needed): declared by <ntsecapi.h>. */
#elif defined(__linux__)
#include <sys/random.h>
#elif defined(__APPLE__)
#include <stdlib.h>
#elif defined(__wasi__)
#include <wasi/api.h>
#endif

static void dg_os_random(void* buf, size_t n) {
    unsigned char* p = (unsigned char*)buf;
    bool ok = true;
#if defined(_WIN32)
#ifdef DG_WINDOWS_H
    while (n > 0 && ok) {
        unsigned long k = n > 0x10000000u ? 0x10000000u : (unsigned long)n;
        ok = RtlGenRandom(p, k) != 0;
        p += k; n -= k;
    }
#else
    ok = false; /* unreachable: dg-cgen defines DG_WINDOWS_H whenever std.random is used */
#endif
#elif defined(__linux__)
    while (n > 0 && ok) {
        ssize_t r = getrandom(p, n > 256 ? 256 : n, 0);
        if (r < 0) { if (errno != EINTR) ok = false; continue; }
        p += r; n -= (size_t)r;
    }
#elif defined(__APPLE__)
    arc4random_buf(p, n);
#elif defined(__wasi__)
    while (n > 0 && ok) {
        size_t k = n > 256 ? 256 : n; 
        ok = __wasi_random_get(p, k) == 0;
        p += k; n -= k;
    }
#else
    ok = false;
#endif
    if (!ok) dg_panic_cstr("không lấy được số ngẫu nhiên từ hệ điều hành");
}

/* Uniform u64 in [0, span] (span = max - min of the range) by rejection sampling over `next`. */
#define DG_UNIFORM(next, span, out) do { \
    uint64_t s_ = (span), r_; \
    if (s_ == UINT64_MAX) { r_ = (next); } \
    else { uint64_t m_ = s_ + 1, lim_ = UINT64_MAX - (UINT64_MAX % m_ + 1) % m_; \
        do { r_ = (next); } while (r_ > lim_); r_ %= m_; } \
    (out) = r_; } while (0)

static uint64_t dg_os_u64(void) { uint64_t v; dg_os_random(&v, sizeof v); return v; }

/* std/random.dg `secure_bytes`: fills the (empty) list[u8] `l` with n OS-random bytes (n <= 0: stays empty). */
static void dg_random_fill(void* l, int64_t n) {
    struct { uint8_t* data; int64_t len, cap; }* b = (void*)l; /* layout of every dg list */
    if (n <= 0) return;
    b->data = (uint8_t*)dg_realloc_n(b->data, n, 1);
    b->len = b->cap = n;
    dg_os_random(b->data, (size_t)n);
}

/* std/random.dg `secure_int`: uniform in [lo, hi]. */
static int64_t dg_random_secure_int(int64_t lo, int64_t hi) {
    if (lo > hi) dg_panic_cstr("secure_int: lo > hi");
    uint64_t r;
    DG_UNIFORM(dg_os_u64(), (uint64_t)hi - (uint64_t)lo, r);
    return (int64_t)((uint64_t)lo + r);
}

/* splitmix64 step; `state` is the Rng's whole state. */
static uint64_t dg_splitmix64(int64_t* state) {
    uint64_t z = (*(uint64_t*)state += 0x9E3779B97F4A7C15ull);
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ull;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBull;
    return z ^ (z >> 31);
}
static int64_t dg_rng_int(int64_t* state, int64_t lo, int64_t hi) {
    if (lo > hi) dg_panic_cstr("next_int: lo > hi");
    uint64_t r;
    DG_UNIFORM(dg_splitmix64(state), (uint64_t)hi - (uint64_t)lo, r);
    return (int64_t)((uint64_t)lo + r);
}
static double dg_rng_float(int64_t* state) { return (double)(dg_splitmix64(state) >> 11) * (1.0 / 9007199254740992.0); }

/* std/crypto.dg `constant_time_eq`: no early exit; length difference folded into the result. */
static bool dg_crypto_constant_time_eq(dg_str a, dg_str b) {
    int64_t n = a.len > b.len ? a.len : b.len;
    volatile uint64_t diff = /* volatile: keep the loop branch-free at -O3 */ (uint64_t)(a.len ^ b.len);
    for (int64_t i = 0; i < n; i++) {
        unsigned char x = i < a.len ? (unsigned char)a.ptr[i] : 0;
        unsigned char y = i < b.len ? (unsigned char)b.ptr[i] : 0;
        diff |= (uint64_t)(x ^ y);
    }
    return diff == 0;
}

/* ---- str/list/math builtins (std/prelude.dg `__str_*`, std/math.dg) ---- */
#include <math.h>

/* First byte index >= from where `needle` occurs in `s`, or -1. */
static int64_t dg_sx_find(dg_str s, dg_str needle, int64_t from) {
    if (from < 0) from = 0;
    for (int64_t i = from; i + needle.len <= s.len; i++) {
        if (needle.len == 0 || memcmp(s.ptr + i, needle.ptr, (size_t)needle.len) == 0) return i;
    }
    return -1;
}

/* shortcut: simple one-to-one case mapping of Latin-1, Latin Extended-A, Greek and Cyrillic only
   (no special casing like ß -> SS); same table in rt.js `uc_case`. Extend when a real need appears. */
static uint32_t dg_uc_case(uint32_t c, bool up) {
    if (c < 128) {
        if (up) return (c >= 'a' && c <= 'z') ? c - 32 : c;
        return (c >= 'A' && c <= 'Z') ? c + 32 : c;
    }
    if (up) {
        if ((c >= 0xE0 && c <= 0xFE && c != 0xF7) || (c >= 0x3B1 && c <= 0x3C9 && c != 0x3C2) || (c >= 0x430 && c <= 0x44F)) return c - 32;
        if (c == 0xFF) return 0x178;
        if (c == 0x3C2) return 0x3A3;
        if (c >= 0x450 && c <= 0x45F) return c - 80;
        if ((c >= 0x100 && c <= 0x137 && c != 0x130 && c != 0x131) || (c >= 0x14A && c <= 0x177) || (c >= 0x460 && c <= 0x481) || (c >= 0x48A && c <= 0x4BF)) return c & ~1u;
        if ((c >= 0x139 && c <= 0x148) || (c >= 0x179 && c <= 0x17E)) return (c & 1) ? c : c - 1;
    } else {
        if ((c >= 0xC0 && c <= 0xDE && c != 0xD7) || (c >= 0x391 && c <= 0x3A9 && c != 0x3A2) || (c >= 0x410 && c <= 0x42F)) return c + 32;
        if (c == 0x178) return 0xFF;
        if (c >= 0x400 && c <= 0x40F) return c + 80;
        if ((c >= 0x100 && c <= 0x137 && c != 0x130 && c != 0x131) || (c >= 0x14A && c <= 0x177) || (c >= 0x460 && c <= 0x481) || (c >= 0x48A && c <= 0x4BF)) return c | 1u;
        if ((c >= 0x139 && c <= 0x148) || (c >= 0x179 && c <= 0x17E)) return (c & 1) ? c + 1 : c;
    }
    return c;
}
static void dg_str_case(dg_str s, bool up, dg_str* out) {
    dg_sb sb = { NULL, 0, 0 };
    dg_sb_reserve(&sb, s.len);
    for (int64_t i = 0; i < s.len;) {
        int adv;
        uint32_t c = dg_utf8_decode((const unsigned char*)s.ptr + i, s.len - i, &adv);
        dg_sb_char(&sb, dg_uc_case(c, up));
        i += adv;
    }
    dg_set_owned(out, &sb);
}

/* Decimal float syntax only: [+-] (digits [. digits*] | . digits) [(e|E) [+-] digits]. */
static bool dg_str_parse_float(dg_str s, double* out) {
    int64_t i = 0, n = s.len;
    const char* p = s.ptr;
    if (i < n && (p[i] == '+' || p[i] == '-')) i++;
    int64_t d = 0;
    while (i < n && p[i] >= '0' && p[i] <= '9') { i++; d++; }
    if (i < n && p[i] == '.') { i++; while (i < n && p[i] >= '0' && p[i] <= '9') { i++; d++; } }
    if (d == 0) return false;
    if (i < n && (p[i] == 'e' || p[i] == 'E')) {
        i++;
        if (i < n && (p[i] == '+' || p[i] == '-')) i++;
        int64_t e = 0;
        while (i < n && p[i] >= '0' && p[i] <= '9') { i++; e++; }
        if (e == 0) return false;
    }
    if (i != n) return false;
    char* buf = (char*)dg_alloc((size_t)n + 1);
    memcpy(buf, p, (size_t)n);
    buf[n] = 0;
    *out = strtod(buf, NULL);
    dg_free(buf);
    return true;
}

static double dg_math_sin(double x) { return sin(x); }
static double dg_math_cos(double x) { return cos(x); }
static double dg_math_tan(double x) { return tan(x); }
static double dg_math_atan2(double y, double x) { return atan2(y, x); }
static double dg_math_exp(double x) { return exp(x); }
static double dg_math_ln(double x) { return log(x); }
static double dg_math_log10(double x) { return log10(x); }
static double dg_math_pow(double x, double y) { return pow(x, y); }
static double dg_math_floor(double x) { return floor(x); }
static double dg_math_ceil(double x) { return ceil(x); }
static double dg_math_round(double x) { return round(x); }
/* ---- end str/list/math builtins ---- */

static void dg_rt_init(void) {
#ifdef _WIN32
    SetConsoleOutputCP(65001);
    SetConsoleCP(65001); /* std.io stdin */
#endif
}
static int dg_rt_exit(void) {
    fflush(stdout);
#ifdef DG_ALLOC_CHECK
    if (dg_live_allocs != 0) {
        fprintf(stderr, "dg: %lld live allocations at exit\n", (long long)dg_live_allocs);
        return 102;
    }
#endif
    return 0;
}

/* ================================================================ generated code */

/* ================================================================ std.io/os/fs/path/time */
/* std/{io,os,fs,time}.dg. Return codes of the fs functions: 0 ok, 1 not found, 2 other error (message in `err`).
   Windows: paths/args/env are UTF-8 on the Dungeon side and UTF-16 for the OS. (std.path is pure Dungeon.) */
#ifdef _WIN32
#include <io.h>
#include <direct.h>
#include <sys/types.h>
#include <sys/stat.h>
#ifndef DG_WINDOWS_H
__declspec(dllimport) int __stdcall WideCharToMultiByte(unsigned int, unsigned long, const wchar_t*, int, char*, int, const char*, int*);
typedef union { long long QuadPart; } dg_li;
typedef struct { unsigned long dwLowDateTime, dwHighDateTime; } dg_filetime;
__declspec(dllimport) int __stdcall QueryPerformanceCounter(dg_li*);
__declspec(dllimport) int __stdcall QueryPerformanceFrequency(dg_li*);
__declspec(dllimport) void __stdcall GetSystemTimeAsFileTime(dg_filetime*);
__declspec(dllimport) void __stdcall Sleep(unsigned long);
__declspec(dllimport) wchar_t* __stdcall GetCommandLineW(void);
#else
typedef LARGE_INTEGER dg_li;
typedef FILETIME dg_filetime;
#endif
typedef wchar_t dg_pc;
typedef struct __stat64 dg_stat_t;
#define dg_stat(p, s) _wstat64((p), (s))
#define DG_IS_DIR(m) (((m) & _S_IFMT) == _S_IFDIR)
#define DG_IS_SEP(c) ((c) == L'/' || (c) == L'\\')
#else
#include <dirent.h>
#include <sys/types.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#ifdef __APPLE__
#include <crt_externs.h>
#endif
typedef char dg_pc;
typedef struct stat dg_stat_t;
#define dg_stat(p, s) stat((p), (s))
#define DG_IS_DIR(m) S_ISDIR(m)
#define DG_IS_SEP(c) ((c) == '/')
#endif

static void dg_set_owned_str(dg_str* dst, dg_str v) { dg_drop_str(dst); *dst = v; }
static dg_str dg_str_copy_n(const char* p, int64_t n) {
    dg_sb sb = { NULL, 0, 0 };
    dg_sb_lit(&sb, p, n);
    return dg_sb_finish(&sb);
}
static void dg_lstr_push(dg_list_str* l, dg_str s) {
    if (l->len == l->cap) l->data = (dg_str*)dg_grow(l->data, &l->cap, sizeof(dg_str));
    l->data[l->len++] = s;
}
#ifdef _WIN32
static dg_str dg_str_from_w(const wchar_t* w, int n) { /* UTF-16 -> owned UTF-8 str */
    dg_str r = { NULL, 0, NULL };
    int k = n > 0 ? WideCharToMultiByte(65001, 0, w, n, NULL, 0, NULL, NULL) : 0;
    if (k <= 0) return r;
    dg_sb sb = { NULL, 0, 0 };
    dg_sb_reserve(&sb, k);
    WideCharToMultiByte(65001, 0, w, n, (char*)(sb.mem + 2), k, NULL, NULL);
    sb.len = k;
    return dg_sb_finish(&sb);
}
#endif

/* NUL-terminated native copy of a path / name; NULL when it holds a NUL (or is not UTF-8 on Windows). */
static dg_pc* dg_pc_new(dg_str p) {
    if (p.len > 0 && memchr(p.ptr, 0, (size_t)p.len)) return NULL;
#ifdef _WIN32
    int n = (p.len > 0 && p.len < 0x7fffffff) ? MultiByteToWideChar(65001, 8 /* MB_ERR_INVALID_CHARS */, p.ptr, (int)p.len, NULL, 0) : 0;
    if (n <= 0) return NULL;
    wchar_t* w = (wchar_t*)dg_alloc(((size_t)n + 1) * sizeof(wchar_t));
    MultiByteToWideChar(65001, 8, p.ptr, (int)p.len, w, n);
    w[n] = 0;
    return w;
#else
    char* c = (char*)dg_alloc((size_t)p.len + 1);
    if (p.len > 0) memcpy(c, p.ptr, (size_t)p.len);
    c[p.len] = 0;
    return c;
#endif
}

static const char* dg_errno_vi(int e) {
    switch (e) {
    case EACCES: case EPERM: return "không có quyền truy cập";
    case EEXIST: return "đã tồn tại";
    case ENOTDIR: return "không phải thư mục";
    case EISDIR: return "là một thư mục";
    case ENOTEMPTY: return "thư mục không rỗng";
    case EINVAL: return "đường dẫn không hợp lệ";
    case ENOSPC: return "hết chỗ trống trên đĩa";
    case EROFS: return "hệ thống file chỉ đọc";
    case EBUSY: return "đang được sử dụng";
    case EXDEV: return "không thể di chuyển sang ổ đĩa khác";
    default: return strerror(e);
    }
}
/* Fills `err` ("path" for not-found, "path: lý do" otherwise) and returns the fs code. */
static int64_t dg_fs_fail(dg_str path, int e, dg_str* err) {
    dg_sb m = { NULL, 0, 0 };
    dg_sb_str(&m, path);
    if (e != ENOENT) {
        const char* s = dg_errno_vi(e);
        dg_sb_lit(&m, ": ", 2);
        dg_sb_lit(&m, s, (int64_t)strlen(s));
    }
    dg_set_owned(err, &m);
    return e == ENOENT ? 1 : 2;
}
#define DG_PC_OR_FAIL(pc, path, err) \
    dg_pc* pc = dg_pc_new(path); \
    if (!pc) return dg_fs_fail(path, EINVAL, err)

static int64_t dg_fs_write_text(dg_str path, dg_str text, int64_t append, dg_str* err) {
    DG_PC_OR_FAIL(pc, path, err);
    errno = 0;
#ifdef _WIN32
    FILE* f = _wfopen(pc, append ? L"ab" : L"wb");
#else
    FILE* f = fopen(pc, append ? "ab" : "wb");
#endif
    int e0 = errno;
    dg_free(pc);
    if (!f) return dg_fs_fail(path, e0 ? e0 : EIO, err);
    errno = 0;
    bool bad = text.len > 0 && fwrite(text.ptr, 1, (size_t)text.len, f) != (size_t)text.len;
    if (fclose(f) != 0) bad = true;
    return bad ? dg_fs_fail(path, errno ? errno : EIO, err) : 0;
}
static int64_t dg_fs_exists(dg_str path) {
    dg_pc* pc = dg_pc_new(path);
    if (!pc) return 0;
    dg_stat_t st;
    int64_t r = dg_stat(pc, &st) == 0;
    dg_free(pc);
    return r;
}
static int64_t dg_fs_is_dir(dg_str path) {
    dg_pc* pc = dg_pc_new(path);
    if (!pc) return 0;
    dg_stat_t st;
    int64_t r = dg_stat(pc, &st) == 0 && DG_IS_DIR(st.st_mode);
    dg_free(pc);
    return r;
}
static int dg_name_cmp(const void* a, const void* b) {
    const dg_str* x = (const dg_str*)a;
    const dg_str* y = (const dg_str*)b;
    int64_t n = x->len < y->len ? x->len : y->len;
    int c = n > 0 ? memcmp(x->ptr, y->ptr, (size_t)n) : 0;
    return c ? c : (x->len > y->len) - (x->len < y->len);
}
/* `out` (list[str]) must be empty; names are sorted bytewise (UTF-8 = code point order); no "." / "..". */
static int64_t dg_fs_list_dir(dg_str path, dg_list_str* out, dg_str* err) {
    DG_PC_OR_FAIL(pc, path, err);
    dg_list_str l = { NULL, 0, 0 };
    errno = 0;
#ifdef _WIN32
    size_t n = wcslen(pc);
    wchar_t* pat = (wchar_t*)dg_alloc((n + 3) * sizeof(wchar_t));
    memcpy(pat, pc, n * sizeof(wchar_t));
    size_t k = n;
    if (n > 0 && !DG_IS_SEP(pc[n - 1]) && pc[n - 1] != L':') pat[k++] = L'\\';
    pat[k++] = L'*';
    pat[k] = 0;
    struct _wfinddata64_t fd;
    intptr_t h = _wfindfirst64(pat, &fd);
    int e = errno;
    dg_free(pat);
    if (h == -1) {
        dg_free(pc);
        return dg_fs_fail(path, (e == ENOENT && dg_fs_exists(path)) ? ENOTDIR : (e ? e : EIO), err);
    }
    do {
        if (wcscmp(fd.name, L".") && wcscmp(fd.name, L"..")) dg_lstr_push(&l, dg_str_from_w(fd.name, (int)wcslen(fd.name)));
    } while (_wfindnext64(h, &fd) == 0);
    _findclose(h);
#else
    DIR* d = opendir(pc);
    if (!d) {
        int e = errno;
        dg_free(pc);
        return dg_fs_fail(path, e ? e : EIO, err);
    }
    struct dirent* de;
    while ((de = readdir(d)) != NULL) {
        if (strcmp(de->d_name, ".") && strcmp(de->d_name, ".."))
            dg_lstr_push(&l, dg_str_copy_n(de->d_name, (int64_t)strlen(de->d_name)));
    }
    closedir(d);
#endif
    dg_free(pc);
    if (l.len > 1) qsort(l.data, (size_t)l.len, sizeof(dg_str), dg_name_cmp);
    *out = l;
    return 0;
}
static int64_t dg_fs_create_dir_all(dg_str path, dg_str* err) {
    DG_PC_OR_FAIL(pc, path, err);
    size_t n = 0;
    while (pc[n]) n++;
    for (size_t i = 1; i <= n; i++) {
        bool sep = i < n && DG_IS_SEP(pc[i]);
        if (!(sep || i == n)) continue;
        if (sep && (DG_IS_SEP(pc[i - 1])
#ifdef _WIN32
            || pc[i - 1] == L':'
#endif
            )) continue; /* "a//b", "C:\" */
        dg_pc keep = pc[i];
        pc[i] = 0;
        errno = 0;
#ifdef _WIN32
        int r = _wmkdir(pc);
#else
        int r = mkdir(pc, 0777);
#endif
        int e = errno;
        dg_stat_t st;
        bool isdir = dg_stat(pc, &st) == 0 && DG_IS_DIR(st.st_mode);
        pc[i] = keep;
        if (r != 0 && !isdir && (i == n || e == EEXIST)) {
            dg_free(pc);
            return dg_fs_fail(path, e == EEXIST ? EEXIST : (e ? e : EIO), err);
        }
    }
    dg_free(pc);
    return 0;
}
/* A file or an EMPTY directory (never recursive). */
static int64_t dg_fs_remove(dg_str path, dg_str* err) {
    DG_PC_OR_FAIL(pc, path, err);
    errno = 0;
    int r;
#ifdef _WIN32
    dg_stat_t st;
    r = (dg_stat(pc, &st) == 0 && DG_IS_DIR(st.st_mode)) ? _wrmdir(pc) : _wremove(pc);
#else
    r = remove(pc);
#endif
    int e = errno;
    dg_free(pc);
    return r == 0 ? 0 : dg_fs_fail(path, e ? e : EIO, err);
}
static int64_t dg_fs_rename(dg_str from, dg_str to, dg_str* err) {
    dg_pc* a = dg_pc_new(from);
    dg_pc* b = dg_pc_new(to);
    if (!a || !b) {
        dg_free(a);
        dg_free(b);
        return dg_fs_fail(from, EINVAL, err);
    }
#ifdef _WIN32
    /* shortcut: rename() fails on Windows when the target exists (POSIX replaces it): remove a plain-file target first (not atomic) */
    dg_stat_t st;
    if (dg_stat(b, &st) == 0 && !DG_IS_DIR(st.st_mode)) _wremove(b);
    errno = 0;
    int r = _wrename(a, b);
#else
    errno = 0;
    int r = rename(a, b);
#endif
    int e = errno;
    dg_free(a);
    dg_free(b);
    return r == 0 ? 0 : dg_fs_fail(from, e ? e : EIO, err);
}

/* std/io.dg. read_line: 1 = a line (without "\n" / "\r\n") in `out`, 0 = EOF. */
static int64_t dg_io_read_line(dg_str* out) {
    dg_sb sb = { NULL, 0, 0 };
    int c;
    bool nl = false;
    while ((c = getc(stdin)) != EOF) {
        if (c == '\n') { nl = true; break; }
        dg_sb_byte(&sb, (char)c);
    }
    if (c == EOF && sb.len == 0) { dg_free(sb.mem); return 0; }
    if (nl && sb.len > 0 && ((char*)(sb.mem + 2))[sb.len - 1] == '\r') sb.len--;
    if (sb.len > 0 && !dg_utf8_valid((const unsigned char*)(sb.mem + 2), sb.len)) {
        dg_free(sb.mem);
        dg_panic_cstr("stdin không phải UTF-8 hợp lệ");
    }
    dg_set_owned(out, &sb);
    return 1;
}
static void dg_io_read_all(dg_str* out) {
    dg_sb sb = { NULL, 0, 0 };
    char buf[65536];
    size_t n;
    while ((n = fread(buf, 1, sizeof buf, stdin)) > 0) dg_sb_lit(&sb, buf, (int64_t)n);
    if (sb.len > 0 && !dg_utf8_valid((const unsigned char*)(sb.mem + 2), sb.len)) {
        dg_free(sb.mem);
        dg_panic_cstr("stdin không phải UTF-8 hợp lệ");
    }
    dg_set_owned(out, &sb);
}
static void dg_io_write(dg_str s) { if (s.len > 0) fwrite(s.ptr, 1, (size_t)s.len, stdout); }
static void dg_io_eprint(dg_str s) {
    fflush(stdout);
    if (s.len > 0) fwrite(s.ptr, 1, (size_t)s.len, stderr);
    fputc('\n', stderr);
    fflush(stderr);
}

/* std/os.dg. args: user arguments only (without the program name); `out` (list[str]) must be empty. */
static void dg_os_args(dg_list_str* out) {
#if defined(_WIN32)
    const wchar_t* p = GetCommandLineW();
    size_t cap = p ? wcslen(p) + 1 : 1;
    wchar_t* buf = (wchar_t*)dg_alloc(cap * sizeof(wchar_t));
    bool first = true;
    while (p && *p) {
        while (*p == L' ' || *p == L'\t') p++;
        if (!*p) break;
        size_t n = 0, bs = 0;
        bool inq = false;
        if (first) { /* program name: no escapes */
            inq = *p == L'"';
            if (inq) p++;
            while (*p && (inq ? *p != L'"' : (*p != L' ' && *p != L'\t'))) p++;
            if (inq && *p) p++;
            first = false;
            continue;
        }
        while (*p && (inq || (*p != L' ' && *p != L'\t'))) {
            if (*p == L'\\') { bs++; p++; continue; }
            if (*p == L'"') {
                for (size_t i = 0; i < bs / 2; i++) buf[n++] = L'\\';
                if (bs % 2) buf[n++] = L'"'; else inq = !inq;
                bs = 0;
                p++;
                continue;
            }
            for (size_t i = 0; i < bs; i++) buf[n++] = L'\\';
            bs = 0;
            buf[n++] = *p++;
        }
        for (size_t i = 0; i < bs; i++) buf[n++] = L'\\';
        dg_lstr_push(out, dg_str_from_w(buf, (int)n));
    }
    dg_free(buf);
#elif defined(__linux__)
    FILE* f = fopen("/proc/self/cmdline", "rb"); /* NUL-separated, program name first */
    if (!f) return;
    dg_sb sb = { NULL, 0, 0 };
    char buf[4096];
    size_t n;
    while ((n = fread(buf, 1, sizeof buf, f)) > 0) dg_sb_lit(&sb, buf, (int64_t)n);
    fclose(f);
    const char* m = sb.mem ? (const char*)(sb.mem + 2) : "";
    int64_t i = 0, idx = 0;
    while (i < sb.len) {
        int64_t j = i;
        while (j < sb.len && m[j]) j++;
        if (idx++ > 0) dg_lstr_push(out, dg_str_copy_n(m + i, j - i));
        i = j + 1;
    }
    dg_free(sb.mem);
#elif defined(__APPLE__)
    int argc = *_NSGetArgc();
    char** argv = *_NSGetArgv();
    for (int i = 1; i < argc; i++) dg_lstr_push(out, dg_str_copy_n(argv[i], (int64_t)strlen(argv[i])));
#elif defined(__wasi__)
    __wasi_size_t argc = 0, sz = 0;
    if (__wasi_args_sizes_get(&argc, &sz) != 0 || argc < 2) return;
    uint8_t** argv = (uint8_t**)dg_alloc(argc * sizeof(uint8_t*));
    uint8_t* b = (uint8_t*)dg_alloc(sz ? sz : 1);
    if (__wasi_args_get(argv, b) == 0)
        for (__wasi_size_t i = 1; i < argc; i++)
            dg_lstr_push(out, dg_str_copy_n((const char*)argv[i], (int64_t)strlen((const char*)argv[i])));
    dg_free(argv);
    dg_free(b);
#else
    (void)out;
#endif
}
/* 1 and the value in `out`, or 0 when the variable is not set. */
static int64_t dg_os_env(dg_str name, dg_str* out) {
    dg_pc* pc = dg_pc_new(name);
    if (!pc || !pc[0]) { dg_free(pc); return 0; }
    int64_t r = 0;
#ifdef _WIN32
    const wchar_t* v = _wgetenv(pc);
    if (v) { dg_set_owned_str(out, dg_str_from_w(v, (int)wcslen(v))); r = 1; }
#else
    const char* v = getenv(pc);
    if (v) { dg_set_owned_str(out, dg_str_copy_n(v, (int64_t)strlen(v))); r = 1; }
#endif
    dg_free(pc);
    return r;
}
static void dg_os_exit(int64_t code) {
    fflush(stdout);
    fflush(stderr);
    exit((int)code);
}
static void dg_os_name(dg_str* out) {
#if defined(_WIN32)
    dg_set_owned_str(out, dg_str_copy_n("windows", 7));
#elif defined(__linux__)
    dg_set_owned_str(out, dg_str_copy_n("linux", 5));
#elif defined(__APPLE__)
    dg_set_owned_str(out, dg_str_copy_n("macos", 5));
#elif defined(__wasi__)
    dg_set_owned_str(out, dg_str_copy_n("wasi", 4));
#else
    dg_set_owned_str(out, dg_str_copy_n("unknown", 7));
#endif
}
static void dg_os_arch(dg_str* out) {
#if defined(__x86_64__) || defined(_M_X64)
    dg_set_owned_str(out, dg_str_copy_n("x86_64", 6));
#elif defined(__aarch64__) || defined(_M_ARM64)
    dg_set_owned_str(out, dg_str_copy_n("aarch64", 7));
#elif defined(__riscv) && __riscv_xlen == 64
    dg_set_owned_str(out, dg_str_copy_n("riscv64", 7));
#elif defined(__wasm32__)
    dg_set_owned_str(out, dg_str_copy_n("wasm32", 6));
#else
    dg_set_owned_str(out, dg_str_copy_n("unknown", 7));
#endif
}

/* std/time.dg */
#ifdef __wasi__
static int64_t dg_wasi_ms(__wasi_clockid_t id) {
    __wasi_timestamp_t t = 0;
    if (__wasi_clock_time_get(id, 1000000, &t) != 0) return 0;
    return (int64_t)(t / 1000000ull);
}
#endif
static int64_t dg_time_now_ms(void) { /* monotonic */
#if defined(__wasi__)
    return dg_wasi_ms(__WASI_CLOCKID_MONOTONIC);
#elif defined(_WIN32)
    dg_li fq, ct;
    fq.QuadPart = 1; ct.QuadPart = 0;
    QueryPerformanceFrequency(&fq);
    QueryPerformanceCounter(&ct);
    long long c = ct.QuadPart, f = fq.QuadPart ? fq.QuadPart : 1;
    return (int64_t)((c / f) * 1000 + (c % f) * 1000 / f);
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
#endif
}
static int64_t dg_time_unix_ms(void) {
#if defined(__wasi__)
    return dg_wasi_ms(__WASI_CLOCKID_REALTIME);
#elif defined(_WIN32)
    dg_filetime t; /* FILETIME: 100 ns since 1601 */
    GetSystemTimeAsFileTime(&t);
    unsigned long long ft = ((unsigned long long)t.dwHighDateTime << 32) | t.dwLowDateTime;
    return (int64_t)(ft / 10000ull) - 11644473600000ll;
#else
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
#endif
}
static void dg_time_sleep_ms(int64_t n) {
    if (n <= 0) return;
    fflush(stdout);
#if defined(__wasi__)
    __wasi_subscription_t sub;
    memset(&sub, 0, sizeof sub);
    sub.u.tag = __WASI_EVENTTYPE_CLOCK;
    sub.u.u.clock.id = __WASI_CLOCKID_MONOTONIC;
    sub.u.u.clock.timeout = (__wasi_timestamp_t)n * 1000000ull;
    sub.u.u.clock.precision = 1000000;
    sub.u.u.clock.flags = 0; /* relative */
    __wasi_event_t ev;
    __wasi_size_t nev = 0;
    if (__wasi_poll_oneoff(&sub, &ev, 1, &nev) != 0) return; /* nothing to wait on: give up quietly */
#elif defined(_WIN32)
    while (n > 0) {
        unsigned long k = n > 0x7fffffff ? 0x7fffffff : (unsigned long)n;
        Sleep(k);
        n -= k;
    }
#else
    struct timespec ts = { (time_t)(n / 1000), (long)(n % 1000) * 1000000L };
    while (nanosleep(&ts, &ts) != 0 && errno == EINTR) {}
#endif
}

/* types */
typedef struct dg_t0_Option_int_ dg_t0_Option_int_;
typedef struct dg_t1_Option_float_ dg_t1_Option_float_;
typedef struct dg_l0 dg_l0;
struct dg_l0 { int64_t* data; int64_t len; int64_t cap; };
struct dg_t0_Option_int_ { uint32_t tag; union { struct { int64_t f0; } v0; } u; };
struct dg_t1_Option_float_ { uint32_t tag; union { struct { double f0; } v0; } u; };

/* helper prototypes */
static void dg_drop_t0_Option_int_(dg_t0_Option_int_* v);
static dg_t0_Option_int_ dg_clone_t0_Option_int_(const dg_t0_Option_int_* v);
static void dg_fmt_t0_Option_int_(dg_sb* sb, const dg_t0_Option_int_* v);
static void dg_drop_t1_Option_float_(dg_t1_Option_float_* v);
static dg_t1_Option_float_ dg_clone_t1_Option_float_(const dg_t1_Option_float_* v);
static void dg_fmt_t1_Option_float_(dg_sb* sb, const dg_t1_Option_float_* v);
static void dg_drop_list_str(dg_list_str* v);
static dg_list_str dg_clone_list_str(const dg_list_str* v);
static void dg_fmt_list_str(dg_sb* sb, const dg_list_str* v);
static void dg_drop_list_char(dg_list_char* v);
static dg_list_char dg_clone_list_char(const dg_list_char* v);
static void dg_fmt_list_char(dg_sb* sb, const dg_list_char* v);
static void dg_drop_l0(dg_l0* v);
static dg_l0 dg_clone_l0(const dg_l0* v);
static void dg_fmt_l0(dg_sb* sb, const dg_l0* v);

/* function prototypes */
static dg_t0_Option_int_ dg_f3___str_find(dg_str* l0_s, dg_str* l1_needle);
static dg_str dg_f4___str_replace(dg_str* l0_s, dg_str* l1_old, dg_str* l2_new);
static dg_str dg_f5___str_to_upper(dg_str* l0_s);
static dg_str dg_f6___str_to_lower(dg_str* l0_s);
static dg_str dg_f7___str_repeat(dg_str* l0_s, int64_t l1_n);
static int64_t dg_f8___utf8_len(uint32_t l0_c);
static dg_list_str dg_f9___str_split_whitespace(dg_str* l0_s);
static dg_t1_Option_float_ dg_f10___str_parse_float(dg_str* l0_s);
static int64_t dg_f11___pad_count(dg_str* l0_s, int64_t l1_width);
static dg_str dg_f12___str_pad_left(dg_str* l0_s, int64_t l1_width, uint32_t l2_fill);
static dg_str dg_f13___str_pad_right(dg_str* l0_s, int64_t l1_width, uint32_t l2_fill);
static dg_str dg_f14___list_join(dg_list_str* l0_xs, dg_str* l1_sep);
static int64_t dg_f15_sum(dg_l0* l0_xs);
static void dg_f16_main(void);
static int64_t dg_f17_main_lambda0(void** dg_env, dg_scope* l2_s);
static int64_t dg_f18_main_lambda0_lambda0(void** dg_env);
static int64_t dg_f19_main_lambda0_lambda1(void** dg_env);

/* helpers */
static void dg_run_i64(dg_thread* t) { *(int64_t*)t->res = ((int64_t (*)(void**))t->f.code)(t->f.env); }
static void dg_drop_t0_Option_int_(dg_t0_Option_int_* v) { switch (v->tag) { case 0u: break; case 1u: break; default: break; } memset(v, 0, sizeof *v); }
static dg_t0_Option_int_ dg_clone_t0_Option_int_(const dg_t0_Option_int_* v) { dg_t0_Option_int_ r = *v; switch (v->tag) { case 0u: break; case 1u: break; default: break; } return r; }
static void dg_fmt_t0_Option_int_(dg_sb* sb, const dg_t0_Option_int_* v) { switch (v->tag) { case 0u: dg_sb_lit(sb, "Some", 4);dg_sb_lit(sb, "(", 1);dg_fmt_i64(sb, &(v->u.v0.f0));dg_sb_lit(sb, ")", 1); break; case 1u: dg_sb_lit(sb, "None", 4); break; default: break; } }
static void dg_drop_t1_Option_float_(dg_t1_Option_float_* v) { switch (v->tag) { case 0u: break; case 1u: break; default: break; } memset(v, 0, sizeof *v); }
static dg_t1_Option_float_ dg_clone_t1_Option_float_(const dg_t1_Option_float_* v) { dg_t1_Option_float_ r = *v; switch (v->tag) { case 0u: break; case 1u: break; default: break; } return r; }
static void dg_fmt_t1_Option_float_(dg_sb* sb, const dg_t1_Option_float_* v) { switch (v->tag) { case 0u: dg_sb_lit(sb, "Some", 4);dg_sb_lit(sb, "(", 1);dg_fmt_f64(sb, &(v->u.v0.f0));dg_sb_lit(sb, ")", 1); break; case 1u: dg_sb_lit(sb, "None", 4); break; default: break; } }
static void dg_drop_list_str(dg_list_str* v) { for (int64_t i = 0; i < v->len; i++) dg_drop_str(&(v->data[i])); dg_free(v->data); memset(v, 0, sizeof *v); }
static dg_list_str dg_clone_list_str(const dg_list_str* v) { dg_list_str r = {0}; if (v->len > 0) { r.data = (dg_str*)dg_alloc((size_t)v->len * sizeof(dg_str)); for (int64_t i = 0; i < v->len; i++) r.data[i] = dg_clone_str(&(v->data[i])); r.len = v->len; r.cap = v->len; } return r; }
static void dg_fmt_list_str(dg_sb* sb, const dg_list_str* v) { dg_sb_byte(sb, '['); for (int64_t i = 0; i < v->len; i++) { if (i > 0) dg_sb_lit(sb, ", ", 2); dg_fmt_str(sb, &(v->data[i])); } dg_sb_byte(sb, ']'); }
static inline void dg_push_list_str(dg_list_str* l, dg_str x) { if (l->len == l->cap) l->data = (dg_str*)dg_grow(l->data, &l->cap, sizeof(dg_str)); l->data[l->len++] = x; }
static inline dg_str dg_remove_list_str(dg_list_str* l, int64_t i, const char* L) { dg_idx(i, l->len, L); dg_str r = l->data[i]; memmove(l->data + i, l->data + i + 1, (size_t)(l->len - i - 1) * sizeof(dg_str)); l->len--; return r; }
static inline void dg_insert_list_str(dg_list_str* l, int64_t i, dg_str x, const char* L) { if (i < 0 || i > l->len) dg_panic_index(i, l->len, L); if (l->len == l->cap) l->data = (dg_str*)dg_grow(l->data, &l->cap, sizeof(dg_str)); memmove(l->data + i + 1, l->data + i, (size_t)(l->len - i) * sizeof(dg_str)); l->data[i] = x; l->len++; }
static inline void dg_clear_list_str(dg_list_str* v) { for (int64_t i = 0; i < v->len; i++) dg_drop_str(&(v->data[i])); v->len = 0; }
static void dg_drop_list_char(dg_list_char* v) { dg_free(v->data); memset(v, 0, sizeof *v); }
static dg_list_char dg_clone_list_char(const dg_list_char* v) { dg_list_char r = {0}; if (v->len > 0) { r.data = (uint32_t*)dg_alloc((size_t)v->len * sizeof(uint32_t)); memcpy(r.data, v->data, (size_t)v->len * sizeof(uint32_t)); r.len = v->len; r.cap = v->len; } return r; }
static void dg_fmt_list_char(dg_sb* sb, const dg_list_char* v) { dg_sb_byte(sb, '['); for (int64_t i = 0; i < v->len; i++) { if (i > 0) dg_sb_lit(sb, ", ", 2); dg_fmt_char(sb, &(v->data[i])); } dg_sb_byte(sb, ']'); }
static inline void dg_push_list_char(dg_list_char* l, uint32_t x) { if (l->len == l->cap) l->data = (uint32_t*)dg_grow(l->data, &l->cap, sizeof(uint32_t)); l->data[l->len++] = x; }
static inline uint32_t dg_remove_list_char(dg_list_char* l, int64_t i, const char* L) { dg_idx(i, l->len, L); uint32_t r = l->data[i]; memmove(l->data + i, l->data + i + 1, (size_t)(l->len - i - 1) * sizeof(uint32_t)); l->len--; return r; }
static inline void dg_insert_list_char(dg_list_char* l, int64_t i, uint32_t x, const char* L) { if (i < 0 || i > l->len) dg_panic_index(i, l->len, L); if (l->len == l->cap) l->data = (uint32_t*)dg_grow(l->data, &l->cap, sizeof(uint32_t)); memmove(l->data + i + 1, l->data + i, (size_t)(l->len - i) * sizeof(uint32_t)); l->data[i] = x; l->len++; }
static inline void dg_clear_list_char(dg_list_char* v) { v->len = 0; }
static void dg_drop_l0(dg_l0* v) { dg_free(v->data); memset(v, 0, sizeof *v); }
static dg_l0 dg_clone_l0(const dg_l0* v) { dg_l0 r = {0}; if (v->len > 0) { r.data = (int64_t*)dg_alloc((size_t)v->len * sizeof(int64_t)); memcpy(r.data, v->data, (size_t)v->len * sizeof(int64_t)); r.len = v->len; r.cap = v->len; } return r; }
static void dg_fmt_l0(dg_sb* sb, const dg_l0* v) { dg_sb_byte(sb, '['); for (int64_t i = 0; i < v->len; i++) { if (i > 0) dg_sb_lit(sb, ", ", 2); dg_fmt_i64(sb, &(v->data[i])); } dg_sb_byte(sb, ']'); }
static inline void dg_push_l0(dg_l0* l, int64_t x) { if (l->len == l->cap) l->data = (int64_t*)dg_grow(l->data, &l->cap, sizeof(int64_t)); l->data[l->len++] = x; }
static inline int64_t dg_remove_l0(dg_l0* l, int64_t i, const char* L) { dg_idx(i, l->len, L); int64_t r = l->data[i]; memmove(l->data + i, l->data + i + 1, (size_t)(l->len - i - 1) * sizeof(int64_t)); l->len--; return r; }
static inline void dg_insert_l0(dg_l0* l, int64_t i, int64_t x, const char* L) { if (i < 0 || i > l->len) dg_panic_index(i, l->len, L); if (l->len == l->cap) l->data = (int64_t*)dg_grow(l->data, &l->cap, sizeof(int64_t)); memmove(l->data + i + 1, l->data + i, (size_t)(l->len - i) * sizeof(int64_t)); l->data[i] = x; l->len++; }
static inline void dg_clear_l0(dg_l0* v) { v->len = 0; }

/* functions */
static dg_t0_Option_int_ dg_f3___str_find(dg_str* l0_s, dg_str* l1_needle) {
    int64_t l2_t = 0;
    int64_t l3_i = 0;
    int64_t l4_t = 0;
    bool l5_t = 0;
    dg_t0_Option_int_ l6_t = {0};
    dg_t0_Option_int_ l7_ret = {0};
    int64_t l8_t = 0;
    dg_t0_Option_int_ l9_t = {0};
    dg_t0_Option_int_ l10_ret = {0};
    l2_t = (dg_loc_p = "<std>/prelude.dg:29:13", dg_sx_find((*l0_s), (*l1_needle), ((int64_t)0LL)));
    l3_i = l2_t;
    l4_t = l3_i;
    l5_t = (l4_t < ((int64_t)0LL));
    if (l5_t) {
        l6_t = ((dg_t0_Option_int_){.tag = 1u});
        l7_ret = l6_t;
        return l7_ret;
    }
    l8_t = l3_i;
    l9_t = ((dg_t0_Option_int_){.tag = 0u, .u.v0 = {l8_t}});
    l10_ret = l9_t;
    return l10_ret;
    dg_panic_cstr("unreachable");
}

static dg_str dg_f4___str_replace(dg_str* l0_s, dg_str* l1_old, dg_str* l2_new) {
    int64_t l3_t = 0;
    bool l4_t = 0;
    int64_t l5_t = 0;
    dg_str l6_t = {0};
    dg_str l7_ret = {0};
    dg_str l8_out = {0};
    int64_t l9_pos = 0;
    int64_t l10_t = 0;
    int64_t l11_t = 0;
    int64_t l12_i = 0;
    int64_t l13_t = 0;
    bool l14_t = 0;
    int64_t l15_t = 0;
    int64_t l16_t = 0;
    dg_str l17_t = {0};
    dg_str l18_t = {0};
    dg_str l19_t = {0};
    int64_t l20_t = 0;
    int64_t l21_t = 0;
    int64_t l22_t = 0;
    int64_t l23_t = 0;
    int64_t l24_t = 0;
    dg_str l25_t = {0};
    dg_str l26_t = {0};
    dg_str l27_mv = {0};
    dg_str l28_ret = {0};
    l3_t = ((*l1_old)).len;
    l4_t = (l3_t == ((int64_t)0LL));
    if (l4_t) {
        l5_t = ((*l0_s)).len;
        l6_t = dg_str_slice((*l0_s), ((int64_t)0LL), l5_t, "<std>/prelude.dg:37:16");
        l7_ret = l6_t;
        return l7_ret;
    }
    l8_out = dg_str_lit("", 0);
    l9_pos = ((int64_t)0LL);
    for (;;) {
        l10_t = l9_pos;
        l11_t = (dg_loc_p = "<std>/prelude.dg:41:17", dg_sx_find((*l0_s), (*l1_old), l10_t));
        l12_i = l11_t;
        l13_t = l12_i;
        l14_t = (l13_t < ((int64_t)0LL));
        if (l14_t) {
            break;
        }
        l15_t = l9_pos;
        l16_t = l12_i;
        l17_t = dg_str_slice((*l0_s), l15_t, l16_t, "<std>/prelude.dg:44:16");
        l18_t = dg_str_concat(l8_out, l17_t);
        dg_drop_str(&(l8_out));
        l8_out = l18_t;
        dg_drop_str(&(l17_t));
        l19_t = dg_str_concat(l8_out, (*l2_new));
        dg_drop_str(&(l8_out));
        l8_out = l19_t;
        l20_t = l12_i;
        l21_t = ((*l1_old)).len;
        l22_t = dg_add_i64(l20_t, l21_t, "<std>/prelude.dg:46:15");
        l9_pos = l22_t;
    }
    l23_t = l9_pos;
    l24_t = ((*l0_s)).len;
    l25_t = dg_str_slice((*l0_s), l23_t, l24_t, "<std>/prelude.dg:47:12");
    l26_t = dg_str_concat(l8_out, l25_t);
    dg_drop_str(&(l8_out));
    l8_out = l26_t;
    dg_drop_str(&(l25_t));
    l27_mv = l8_out;
    l8_out = ((dg_str){0});
    l28_ret = l27_mv;
    dg_drop_str(&(l8_out));
    return l28_ret;
    dg_drop_str(&(l8_out));
    dg_panic_cstr("unreachable");
}

static dg_str dg_f5___str_to_upper(dg_str* l0_s) {
    dg_str l1_out = {0};
    dg_str* l2_r = 0;
    dg_str l3_mv = {0};
    dg_str l4_ret = {0};
    l1_out = dg_str_lit("", 0);
    l2_r = (&l1_out);
    (void)((dg_loc_p = "<std>/prelude.dg:53:5", dg_str_case((*l0_s), true, l2_r)));
    l3_mv = l1_out;
    l1_out = ((dg_str){0});
    l4_ret = l3_mv;
    dg_drop_str(&(l1_out));
    return l4_ret;
    dg_drop_str(&(l1_out));
    dg_panic_cstr("unreachable");
}

static dg_str dg_f6___str_to_lower(dg_str* l0_s) {
    dg_str l1_out = {0};
    dg_str* l2_r = 0;
    dg_str l3_mv = {0};
    dg_str l4_ret = {0};
    l1_out = dg_str_lit("", 0);
    l2_r = (&l1_out);
    (void)((dg_loc_p = "<std>/prelude.dg:59:5", dg_str_case((*l0_s), false, l2_r)));
    l3_mv = l1_out;
    l1_out = ((dg_str){0});
    l4_ret = l3_mv;
    dg_drop_str(&(l1_out));
    return l4_ret;
    dg_drop_str(&(l1_out));
    dg_panic_cstr("unreachable");
}

static dg_str dg_f7___str_repeat(dg_str* l0_s, int64_t l1_n) {
    int64_t l2_t = 0;
    bool l3_t = 0;
    dg_str l4_out = {0};
    int64_t l5_t = 0;
    int64_t l6_i = 0;
    int64_t l7_end = 0;
    bool l8_c = 0;
    int64_t l9_i = 0;
    dg_str l10_t = {0};
    dg_str l11_mv = {0};
    dg_str l12_ret = {0};
    l2_t = l1_n;
    l3_t = (l2_t < ((int64_t)0LL));
    if (l3_t) {
        (void)(dg_panic_str(dg_str_lit("repeat: s\341\273\221 l\341\272\247n \303\242m", 22), "<std>/prelude.dg:65:9"));
    }
    l4_out = dg_str_lit("", 0);
    l5_t = l1_n;
    l6_i = ((int64_t)0LL);
    l7_end = l5_t;
    for (;;) {
        l8_c = (l6_i < l7_end);
        if (l8_c) {
        } else {
            break;
        }
        l9_i = l6_i;
        l6_i = dg_add_i64(l6_i, ((int64_t)1LL), "<std>/prelude.dg:67:5");
        l10_t = dg_str_concat(l4_out, (*l0_s));
        dg_drop_str(&(l4_out));
        l4_out = l10_t;
    }
    l11_mv = l4_out;
    l4_out = ((dg_str){0});
    l12_ret = l11_mv;
    dg_drop_str(&(l4_out));
    return l12_ret;
    dg_drop_str(&(l4_out));
    dg_panic_cstr("unreachable");
}

static int64_t dg_f8___utf8_len(uint32_t l0_c) {
    uint32_t l1_t = 0;
    int64_t l2_t = 0;
    int64_t l3_n = 0;
    int64_t l4_t = 0;
    bool l5_t = 0;
    int64_t l6_ret = 0;
    int64_t l7_t = 0;
    bool l8_t = 0;
    int64_t l9_ret = 0;
    int64_t l10_t = 0;
    bool l11_t = 0;
    int64_t l12_ret = 0;
    int64_t l13_ret = 0;
    l1_t = l0_c;
    l2_t = ((int64_t)dg_cast_ui((uint64_t)(l1_t), INT64_MAX, "<std>/prelude.dg:73:13"));
    l3_n = l2_t;
    l4_t = l3_n;
    l5_t = (l4_t < ((int64_t)128LL));
    if (l5_t) {
        l6_ret = ((int64_t)1LL);
        return l6_ret;
    }
    l7_t = l3_n;
    l8_t = (l7_t < ((int64_t)2048LL));
    if (l8_t) {
        l9_ret = ((int64_t)2LL);
        return l9_ret;
    }
    l10_t = l3_n;
    l11_t = (l10_t < ((int64_t)65536LL));
    if (l11_t) {
        l12_ret = ((int64_t)3LL);
        return l12_ret;
    }
    l13_ret = ((int64_t)4LL);
    return l13_ret;
    dg_panic_cstr("unreachable");
}

static dg_list_str dg_f9___str_split_whitespace(dg_str* l0_s) {
    dg_list_str l1_t = {0};
    dg_list_str l2_out = {0};
    int64_t l3_start = 0;
    int64_t l4_pos = 0;
    dg_list_char l5_t = {0};
    dg_list_char* l6_it = 0;
    int64_t l7_i = 0;
    int64_t l8_n = 0;
    bool l9_c = 0;
    uint32_t l10_c = 0;
    uint32_t l11_t = 0;
    bool l12_t = 0;
    int64_t l13_t = 0;
    bool l14_t = 0;
    dg_list_str* l15_r = 0;
    int64_t l16_t = 0;
    int64_t l17_t = 0;
    dg_str l18_t = {0};
    int64_t l19_t = 0;
    bool l20_t = 0;
    int64_t l21_t = 0;
    uint32_t l22_t = 0;
    int64_t l23_t = 0;
    int64_t l24_t = 0;
    bool l25_t = 0;
    dg_list_str* l26_r = 0;
    int64_t l27_t = 0;
    int64_t l28_t = 0;
    dg_str l29_t = {0};
    dg_list_str l30_mv = {0};
    dg_list_str l31_ret = {0};
    { dg_list_str dg_tmp1 = {0}; l1_t = dg_tmp1; }
    l2_out = l1_t;
    l3_start = ((int64_t)-1LL);
    l4_pos = ((int64_t)0LL);
    l5_t = dg_str_chars((*l0_s));
    l6_it = (&l5_t);
    l7_i = ((int64_t)0LL);
    for (;;) {
        l8_n = (&(*l6_it))->len;
        l9_c = (l7_i < l8_n);
        if (l9_c) {
        } else {
            break;
        }
        l10_c = l5_t.data[dg_idx(l7_i, l5_t.len, "<std>/prelude.dg:87:5")];
        l7_i = dg_add_i64(l7_i, ((int64_t)1LL), "<std>/prelude.dg:87:5");
        l11_t = l10_c;
        l12_t = dg_char_is_space(l11_t);
        if (l12_t) {
            l13_t = l3_start;
            l14_t = (l13_t >= ((int64_t)0LL));
            if (l14_t) {
                l15_r = (&l2_out);
                l16_t = l3_start;
                l17_t = l4_pos;
                l18_t = dg_str_slice((*l0_s), l16_t, l17_t, "<std>/prelude.dg:90:26");
                (void)(dg_push_list_str((&(*l15_r)), l18_t));
                l3_start = ((int64_t)-1LL);
            }
        } else {
            l19_t = l3_start;
            l20_t = (l19_t < ((int64_t)0LL));
            if (l20_t) {
                l21_t = l4_pos;
                l3_start = l21_t;
            }
        }
        l22_t = l10_c;
        l23_t = (dg_f8___utf8_len(l22_t));
        l4_pos = dg_add_i64(l4_pos, l23_t, "<std>/prelude.dg:94:9");
    }
    dg_drop_list_char(&(l5_t));
    l24_t = l3_start;
    l25_t = (l24_t >= ((int64_t)0LL));
    if (l25_t) {
        l26_r = (&l2_out);
        l27_t = l3_start;
        l28_t = l4_pos;
        l29_t = dg_str_slice((*l0_s), l27_t, l28_t, "<std>/prelude.dg:96:18");
        (void)(dg_push_list_str((&(*l26_r)), l29_t));
    }
    l30_mv = l2_out;
    l2_out = ((dg_list_str){0});
    l31_ret = l30_mv;
    dg_drop_list_str(&(l2_out));
    return l31_ret;
    dg_drop_list_str(&(l2_out));
    dg_panic_cstr("unreachable");
}

static dg_t1_Option_float_ dg_f10___str_parse_float(dg_str* l0_s) {
    double l1_v = 0;
    double* l2_r = 0;
    bool l3_t = 0;
    double l4_t = 0;
    dg_t1_Option_float_ l5_t = {0};
    dg_t1_Option_float_ l6_ret = {0};
    dg_t1_Option_float_ l7_t = {0};
    dg_t1_Option_float_ l8_ret = {0};
    l1_v = (0e0);
    l2_r = (&l1_v);
    l3_t = (dg_loc_p = "<std>/prelude.dg:102:8", dg_str_parse_float((*l0_s), l2_r));
    if (l3_t) {
        l4_t = l1_v;
        l5_t = ((dg_t1_Option_float_){.tag = 0u, .u.v0 = {l4_t}});
        l6_ret = l5_t;
        return l6_ret;
    }
    l7_t = ((dg_t1_Option_float_){.tag = 1u});
    l8_ret = l7_t;
    return l8_ret;
    dg_panic_cstr("unreachable");
}

static int64_t dg_f11___pad_count(dg_str* l0_s, int64_t l1_width) {
    int64_t l2_t = 0;
    dg_list_char l3_t = {0};
    dg_list_char* l4_r = 0;
    int64_t l5_t = 0;
    int64_t l6_t = 0;
    int64_t l7_ret = 0;
    l2_t = l1_width;
    l3_t = dg_str_chars((*l0_s));
    l4_r = (&l3_t);
    l5_t = (&(*l4_r))->len;
    l6_t = dg_sub_i64(l2_t, l5_t, "<std>/prelude.dg:108:12");
    l7_ret = l6_t;
    dg_drop_list_char(&(l3_t));
    return l7_ret;
    dg_panic_cstr("unreachable");
}

static dg_str dg_f12___str_pad_left(dg_str* l0_s, int64_t l1_width, uint32_t l2_fill) {
    dg_str l3_out = {0};
    int64_t l4_t = 0;
    int64_t l5_t = 0;
    int64_t l6_i = 0;
    int64_t l7_end = 0;
    bool l8_c = 0;
    int64_t l9_i = 0;
    uint32_t l10_t = 0;
    dg_str l11_t = {0};
    dg_str l12_t = {0};
    dg_str l13_t = {0};
    dg_str l14_ret = {0};
    l3_out = dg_str_lit("", 0);
    l4_t = l1_width;
    l5_t = (dg_f11___pad_count(l0_s, l4_t));
    l6_i = ((int64_t)0LL);
    l7_end = l5_t;
    for (;;) {
        l8_c = (l6_i < l7_end);
        if (l8_c) {
        } else {
            break;
        }
        l9_i = l6_i;
        l6_i = dg_add_i64(l6_i, ((int64_t)1LL), "<std>/prelude.dg:113:5");
        l10_t = l2_fill;
        { dg_sb dg_tmp1 = {0}; dg_sb_char(&dg_tmp1, l10_t); l11_t = dg_sb_finish(&dg_tmp1); }
        l12_t = dg_str_concat(l3_out, l11_t);
        dg_drop_str(&(l3_out));
        l3_out = l12_t;
        dg_drop_str(&(l11_t));
    }
    l13_t = dg_str_concat(l3_out, (*l0_s));
    l14_ret = l13_t;
    dg_drop_str(&(l3_out));
    return l14_ret;
    dg_drop_str(&(l3_out));
    dg_panic_cstr("unreachable");
}

static dg_str dg_f13___str_pad_right(dg_str* l0_s, int64_t l1_width, uint32_t l2_fill) {
    int64_t l3_t = 0;
    dg_str l4_t = {0};
    dg_str l5_out = {0};
    int64_t l6_t = 0;
    int64_t l7_t = 0;
    int64_t l8_i = 0;
    int64_t l9_end = 0;
    bool l10_c = 0;
    int64_t l11_i = 0;
    uint32_t l12_t = 0;
    dg_str l13_t = {0};
    dg_str l14_t = {0};
    dg_str l15_mv = {0};
    dg_str l16_ret = {0};
    l3_t = ((*l0_s)).len;
    l4_t = dg_str_slice((*l0_s), ((int64_t)0LL), l3_t, "<std>/prelude.dg:119:15");
    l5_out = l4_t;
    l6_t = l1_width;
    l7_t = (dg_f11___pad_count(l0_s, l6_t));
    l8_i = ((int64_t)0LL);
    l9_end = l7_t;
    for (;;) {
        l10_c = (l8_i < l9_end);
        if (l10_c) {
        } else {
            break;
        }
        l11_i = l8_i;
        l8_i = dg_add_i64(l8_i, ((int64_t)1LL), "<std>/prelude.dg:120:5");
        l12_t = l2_fill;
        { dg_sb dg_tmp1 = {0}; dg_sb_char(&dg_tmp1, l12_t); l13_t = dg_sb_finish(&dg_tmp1); }
        l14_t = dg_str_concat(l5_out, l13_t);
        dg_drop_str(&(l5_out));
        l5_out = l14_t;
        dg_drop_str(&(l13_t));
    }
    l15_mv = l5_out;
    l5_out = ((dg_str){0});
    l16_ret = l15_mv;
    dg_drop_str(&(l5_out));
    return l16_ret;
    dg_drop_str(&(l5_out));
    dg_panic_cstr("unreachable");
}

static dg_str dg_f14___list_join(dg_list_str* l0_xs, dg_str* l1_sep) {
    dg_str l2_out = {0};
    bool l3_first = 0;
    dg_list_str* l4_it = 0;
    int64_t l5_i = 0;
    int64_t l6_n = 0;
    bool l7_c = 0;
    dg_str* l8_x = 0;
    bool l9_t = 0;
    bool l10_t = 0;
    dg_str l11_t = {0};
    dg_str l12_t = {0};
    dg_str l13_mv = {0};
    dg_str l14_ret = {0};
    l2_out = dg_str_lit("", 0);
    l3_first = true;
    l4_it = (&(*l0_xs));
    l5_i = ((int64_t)0LL);
    for (;;) {
        l6_n = (&(*l4_it))->len;
        l7_c = (l5_i < l6_n);
        if (l7_c) {
        } else {
            break;
        }
        l8_x = (&(*l0_xs).data[dg_idx(l5_i, (*l0_xs).len, "<std>/prelude.dg:128:5")]);
        l5_i = dg_add_i64(l5_i, ((int64_t)1LL), "<std>/prelude.dg:128:5");
        l9_t = l3_first;
        l10_t = (!l9_t);
        if (l10_t) {
            l11_t = dg_str_concat(l2_out, (*l1_sep));
            dg_drop_str(&(l2_out));
            l2_out = l11_t;
        }
        l3_first = false;
        l12_t = dg_str_concat(l2_out, (*l8_x));
        dg_drop_str(&(l2_out));
        l2_out = l12_t;
    }
    l13_mv = l2_out;
    l2_out = ((dg_str){0});
    l14_ret = l13_mv;
    dg_drop_str(&(l2_out));
    return l14_ret;
    dg_drop_str(&(l2_out));
    dg_panic_cstr("unreachable");
}

static int64_t dg_f15_sum(dg_l0* l0_xs) {
    int64_t l1_total = 0;
    dg_l0* l2_it = 0;
    int64_t l3_i = 0;
    int64_t l4_n = 0;
    bool l5_c = 0;
    int64_t l6_x = 0;
    int64_t l7_t = 0;
    int64_t l8_t = 0;
    int64_t l9_ret = 0;
    l1_total = ((int64_t)0LL);
    l2_it = (&(*l0_xs));
    l3_i = ((int64_t)0LL);
    for (;;) {
        l4_n = (&(*l2_it))->len;
        l5_c = (l3_i < l4_n);
        if (l5_c) {
        } else {
            break;
        }
        l6_x = (*l0_xs).data[dg_idx(l3_i, (*l0_xs).len, "tests/run/51_thread_scope.dg:5:5")];
        l3_i = dg_add_i64(l3_i, ((int64_t)1LL), "tests/run/51_thread_scope.dg:5:5");
        l7_t = l6_x;
        l1_total = dg_add_i64(l1_total, l7_t, "tests/run/51_thread_scope.dg:6:9");
    }
    l8_t = l1_total;
    l9_ret = l8_t;
    return l9_ret;
    dg_panic_cstr("unreachable");
}

static void dg_f16_main(void) {
    void* dg_tmp10[2];
    dg_l0 l0_t = {0};
    dg_l0 l1_xs = {0};
    dg_l0* l2_r = 0;
    dg_l0 l3_t = {0};
    dg_l0 l4_left = {0};
    dg_l0* l5_r = 0;
    dg_l0 l6_t = {0};
    dg_l0 l7_right = {0};
    dg_l0* l8_r = 0;
    dg_l0* l9_r = 0;
    dg_fn l10_f = {0};
    int64_t l11_t = 0;
    int64_t l12_total = 0;
    int64_t l13_t = 0;
    dg_str l14_t = {0};
    { dg_l0 dg_tmp1 = {0}; dg_push_l0(&dg_tmp1, ((int64_t)1LL)); dg_push_l0(&dg_tmp1, ((int64_t)2LL)); dg_push_l0(&dg_tmp1, ((int64_t)3LL)); dg_push_l0(&dg_tmp1, ((int64_t)4LL)); dg_push_l0(&dg_tmp1, ((int64_t)5LL)); dg_push_l0(&dg_tmp1, ((int64_t)6LL)); l0_t = dg_tmp1; }
    l1_xs = l0_t;
    l2_r = (&l1_xs);
    { dg_l0* dg_tmp2 = (&(*l2_r)); int64_t dg_tmp3 = ((int64_t)0LL), dg_tmp4 = ((int64_t)3LL); dg_range_check(dg_tmp3, dg_tmp4, dg_tmp2->len, "tests/run/51_thread_scope.dg:11:16"); dg_l0 dg_tmp5 = { dg_tmp4 > dg_tmp3 ? dg_tmp2->data + dg_tmp3 : NULL, dg_tmp4 - dg_tmp3, dg_tmp4 - dg_tmp3 }; l3_t = dg_clone_l0(&(dg_tmp5)); }
    l4_left = l3_t;
    l5_r = (&l1_xs);
    { dg_l0* dg_tmp6 = (&(*l5_r)); int64_t dg_tmp7 = ((int64_t)3LL), dg_tmp8 = ((int64_t)6LL); dg_range_check(dg_tmp7, dg_tmp8, dg_tmp6->len, "tests/run/51_thread_scope.dg:12:17"); dg_l0 dg_tmp9 = { dg_tmp8 > dg_tmp7 ? dg_tmp6->data + dg_tmp7 : NULL, dg_tmp8 - dg_tmp7, dg_tmp8 - dg_tmp7 }; l6_t = dg_clone_l0(&(dg_tmp9)); }
    l7_right = l6_t;
    l8_r = (&l4_left);
    l9_r = (&l7_right);
    { dg_tmp10[0] = (void*)(l8_r); dg_tmp10[1] = (void*)(l9_r); l10_f = ((dg_fn){(dg_code)dg_f17_main_lambda0, dg_tmp10, 2}); }
    { dg_scope dg_tmp11 = {0}; int64_t dg_tmp12 = ((int64_t (*)(void**, dg_scope*))(l10_f).code)((l10_f).env, &dg_tmp11); dg_scope_end(&dg_tmp11); l11_t = dg_tmp12; }
    l12_total = l11_t;
    l13_t = l12_total;
    { dg_sb dg_tmp13 = {0}; dg_fmt_i64(&dg_tmp13, &(l13_t)); l14_t = dg_sb_finish(&dg_tmp13); }
    (void)(dg_print_str(l14_t));
    dg_drop_str(&(l14_t));
    dg_drop_l0(&(l7_right));
    dg_drop_l0(&(l4_left));
    dg_drop_l0(&(l1_xs));
}

static int64_t dg_f17_main_lambda0(void** dg_env, dg_scope* l2_s) {
    void* dg_tmp1[1];
    void* dg_tmp2[1];
    dg_l0* l0_left = 0;
    dg_l0* l1_right = 0;
    dg_scope* l3_t = 0;
    dg_fn l4_f = {0};
    dg_thread* l5_t = 0;
    dg_thread* l6_a = 0;
    dg_scope* l7_t = 0;
    dg_fn l8_f = {0};
    dg_thread* l9_t = 0;
    dg_thread* l10_b = 0;
    dg_thread** l11_r = 0;
    int64_t l12_t = 0;
    dg_thread** l13_r = 0;
    int64_t l14_t = 0;
    int64_t l15_t = 0;
    int64_t l16_ret = 0;
    l0_left = (dg_l0*)dg_env[0];
    l1_right = (dg_l0*)dg_env[1];
    l3_t = l2_s;
    { dg_tmp1[0] = (void*)(l0_left); l4_f = ((dg_fn){(dg_code)dg_f18_main_lambda0_lambda0, dg_tmp1, 1}); }
    l5_t = (dg_loc_p = "tests/run/51_thread_scope.dg:14:17", dg_scope_spawn(l3_t, l4_f, sizeof(int64_t), dg_run_i64, NULL));
    l6_a = l5_t;
    l7_t = l2_s;
    { dg_tmp2[0] = (void*)(l1_right); l8_f = ((dg_fn){(dg_code)dg_f19_main_lambda0_lambda1, dg_tmp2, 1}); }
    l9_t = (dg_loc_p = "tests/run/51_thread_scope.dg:15:17", dg_scope_spawn(l7_t, l8_f, sizeof(int64_t), dg_run_i64, NULL));
    l10_b = l9_t;
    l11_r = (&l6_a);
    l12_t = (*(int64_t*)dg_thread_join((*l11_r)));
    l13_r = (&l10_b);
    l14_t = (*(int64_t*)dg_thread_join((*l13_r)));
    l15_t = dg_add_i64(l12_t, l14_t, "tests/run/51_thread_scope.dg:16:16");
    l16_ret = l15_t;
    return l16_ret;
    dg_panic_cstr("unreachable");
}

static int64_t dg_f18_main_lambda0_lambda0(void** dg_env) {
    dg_l0* l0_left = 0;
    int64_t l1_t = 0;
    int64_t l2_ret = 0;
    l0_left = (dg_l0*)dg_env[0];
    l1_t = (dg_f15_sum(l0_left));
    l2_ret = l1_t;
    return l2_ret;
    dg_panic_cstr("unreachable");
}

static int64_t dg_f19_main_lambda0_lambda1(void** dg_env) {
    dg_l0* l0_right = 0;
    int64_t l1_t = 0;
    int64_t l2_ret = 0;
    l0_right = (dg_l0*)dg_env[0];
    l1_t = (dg_f15_sum(l0_right));
    l2_ret = l1_t;
    return l2_ret;
    dg_panic_cstr("unreachable");
}


int main(void) {
    dg_rt_init();
    dg_f16_main();
    return dg_rt_exit();
}
