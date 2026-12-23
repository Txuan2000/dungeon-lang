#define DNG_WINDOWS_H 1
#define DNG_THREADS 1
#define DNG_NET 1
#define DNG_BT 1
/* Dungeon C runtime (embedded by dng-cgen). All symbols are prefixed `dng_`. */
#if defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE 1 /* pthread_getattr_np (stack overflow guard); implies _DEFAULT_SOURCE */
#endif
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
#include <time.h>
#if defined(_WIN32) && defined(DNG_WINDOWS_H) /* set by dng-cgen when threads / OS random are used */
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <ntsecapi.h> /* RtlGenRandom */
#ifdef DNG_NET
#include <winsock2.h>
#include <ws2tcpip.h>
#endif
#endif

/* ---------------------------------------------------------------- panic */

#if defined(__GNUC__) || defined(__clang__)
#define DNG_COLD __attribute__((cold, noinline))
#else
#define DNG_COLD
#endif

/* Atomics: GCC/clang builtins on plain integers (refcounts, leak counter, panic flag). */
#define DNG_ATOMIC_ADD(p, d) __atomic_add_fetch((p), (d), __ATOMIC_ACQ_REL)

#ifdef __wasm__
#define DNG_NO_CB_CATCH /* wasi has no setjmp/longjmp: a panic in a C callback exits at once */
#else
#include <setjmp.h>
#ifdef DNG_CUSTOM_SJLJ
/* Cranelift code (`dng-clif`) has no Windows unwind tables, and the CRT's `longjmp` unwinds frame by
   frame (STATUS_BAD_FUNCTION_TABLE): use the helper unit's plain register save/restore instead. */
int dng_sj_set(void* b) __attribute__((returns_twice));
_Noreturn void dng_sj_long(void* b);
#undef setjmp
#undef longjmp
#define setjmp(b) dng_sj_set((void*)(b))
#define longjmp(b, v) dng_sj_long((void*)(b))
#endif
#endif
/* C callbacks (CFnPtr wrappers): a panic inside a callback that C called from within a `c_abi` call
   must not unwind through C frames. The wrapper's jump buffer is `dng_cb_jmp`; the panic path stores the
   message here and longjmps to the wrapper, which returns zero to C. `dng_cabi_out`, run when the c_abi
   call returns to Dungeon, re-raises it.
   Cleanup frames: a function reachable from a callback / Python export registers its owned locals in a
   per-thread stack of `dng_frame`s (`DNG_FR_ENTER` .. `DNG_FR_LEAVE`). Before the panic path longjmps it
   drops every frame above the wrapper's base (`dng_fr_unwind`), so the aborted call leaks nothing. */
#ifndef DNG_NO_CB_CATCH
static _Thread_local jmp_buf* dng_cb_jmp;
typedef struct dng_frame { struct dng_frame* prev; void (*drop)(void**); void** slots; } dng_frame;
static _Thread_local dng_frame* dng_fr_top;
static _Thread_local dng_frame* dng_cb_base;
#define DNG_FR_ENTER(dropfn, ...) void* dng_sl[] = { __VA_ARGS__ }; dng_frame dng_fr = { dng_fr_top, dropfn, dng_sl }; dng_fr_top = &dng_fr;
#define DNG_FR_LEAVE() (dng_fr_top = dng_fr.prev)
static DNG_COLD void dng_fr_unwind(dng_frame* base) {
    while (dng_fr_top && dng_fr_top != base) {
        dng_frame* f = dng_fr_top;
        dng_fr_top = f->prev;
        f->drop(f->slots);
    }
}
#else
#define DNG_FR_ENTER(...)
#define DNG_FR_LEAVE() ((void)0)
#endif
static _Thread_local int dng_cabi_depth; /* c_abi calls in flight on this thread */
static _Thread_local int dng_cb_pend;
static _Thread_local int64_t dng_cb_len;
static _Thread_local char dng_cb_msg[1024];
#ifdef DNG_PYEXT
/* @export_python: while a wrapper's jump buffer is set on this thread, a panic longjmps back to it. */
static _Thread_local jmp_buf* dng_py_jmp;
static _Thread_local dng_frame* dng_py_base;
static _Thread_local char dng_py_msg[256];
#endif

/* Source locations are static "file:line:col" C strings passed (as the last argument, `L`) only to the code that
   can panic, so the happy path stores nothing. `dng_loc_p` is the exception: set just before the few non-inlined
   runtime calls (extern_c fns, channel recv, spawn) whose deep panics have no `L`; read by `dng_panic_bytes`. */
static _Thread_local const char* dng_loc_p;
static _Thread_local const char* dng_cb_loc;

#ifdef DNG_BT
#define DNG_BT_N 64
#define DNG_BT_MAXLINES 20
typedef struct { const char* fn; const char* site; } dng_bt_ent;
static _Thread_local dng_bt_ent dng_bt_stk[DNG_BT_N];
static _Thread_local int64_t dng_bt_n;
static _Thread_local const char* dng_bt_site_v;
static _Thread_local char dng_cb_bt[4096]; /* backtrace of a panic caught in a C callback, printed when it is re-raised */
static _Thread_local int dng_bt_reraise;
static inline void dng_bt_push(const char* fn) {
    dng_bt_ent* e = &dng_bt_stk[dng_bt_n & (DNG_BT_N - 1)];
    e->fn = fn;
    e->site = dng_bt_site_v;
    dng_bt_site_v = NULL;
    dng_bt_n++;
}
#define DNG_BT_ENTER(fn) dng_bt_push(fn)
#define DNG_BT_LEAVE() (dng_bt_n--)
#define DNG_BT_SITE(L) dng_bt_site_v = (L),
#define DNG_BT_SAVE() int64_t dng_bt_sv = dng_bt_n
#define DNG_BT_RESTORE() (dng_bt_n = dng_bt_sv)
static void dng_bt_cat(char* b, size_t cap, size_t* n, const char* s, size_t len) {
    if (*n + len >= cap) len = cap - 1 - *n;
    memcpy(b + *n, s, len);
    *n += len;
}
static void dng_bt_cats(char* b, size_t cap, size_t* n, const char* s) { dng_bt_cat(b, cap, n, s, strlen(s)); }
/* ` (file:line)`: the location without its column; nothing if there is none. */
static void dng_bt_cat_loc(char* b, size_t cap, size_t* n, const char* loc) {
    if (!loc || !*loc) return;
    size_t len = strlen(loc), k = len;
    while (k > 0 && loc[k - 1] != ':') k--;
    if (k > 1) len = k - 1;
    dng_bt_cats(b, cap, n, " (");
    dng_bt_cat(b, cap, n, loc, len);
    dng_bt_cats(b, cap, n, ")");
}
/* Innermost first: `  trong f (loc)` for the panicking function, `  gọi từ g (site)` for each caller. */
static bool dng_bt_same(const char* a, const char* b) { return a == b || (a && b && strcmp(a, b) == 0); }
#define DNG_BT_E(i) dng_bt_stk[(i) & (DNG_BT_N - 1)]
/* At most DNG_BT_MAXLINES lines; a run of identical frames (recursion) is one line plus a repeat count. Only the last
   DNG_BT_N frames are kept, the rest are counted in `… N khung nữa`. */
static void dng_bt_fmt(char* b, size_t cap, const char* L) {
    size_t n = 0;
    int64_t d = dng_bt_n, lo = d > DNG_BT_N ? d - DNG_BT_N : 0, j = d - 1, used = 0, lines = 0;
    char t[64];
    while (j >= lo && lines < DNG_BT_MAXLINES) {
        const char* loc = j == d - 1 ? L : DNG_BT_E(j + 1).site;
        int64_t k = j;
        if (j != d - 1)
            while (k - 1 >= lo && dng_bt_same(DNG_BT_E(k - 1).fn, DNG_BT_E(j).fn) && dng_bt_same(DNG_BT_E(k).site, loc)) k--;
        dng_bt_cats(b, cap, &n, j == d - 1 ? "  trong " : "  gọi từ ");
        dng_bt_cats(b, cap, &n, DNG_BT_E(j).fn);
        dng_bt_cat_loc(b, cap, &n, loc);
        dng_bt_cats(b, cap, &n, "\n");
        lines++;
        if (j > k) {
            int m = snprintf(t, sizeof t, "  … lặp lại thêm %lld lần\n", (long long)(j - k));
            dng_bt_cat(b, cap, &n, t, (size_t)m);
            lines++;
        }
        used += j - k + 1;
        j = k - 1;
    }
    if (d > used) {
        int m = snprintf(t, sizeof t, "  … %lld khung nữa\n", (long long)(d - used));
        dng_bt_cat(b, cap, &n, t, (size_t)m);
    }
    b[n] = 0;
}
#else
#define DNG_BT_ENTER(fn) ((void)0)
#define DNG_BT_LEAVE() ((void)0)
#define DNG_BT_SITE(L)
#define DNG_BT_SAVE()
#define DNG_BT_RESTORE() ((void)0)
#endif

#ifdef DNG_THREADS
static void dng_task_cancel_on_panic(void);
#endif
static _Noreturn DNG_COLD void dng_panic_at(const char* L, const char* msg, int64_t len) {
#ifndef DNG_NO_CB_CATCH
    if (dng_cb_jmp) {
        dng_cb_loc = L;
#ifdef DNG_BT
        if (dng_bt_reraise) dng_bt_reraise = 0; else dng_bt_fmt(dng_cb_bt, sizeof dng_cb_bt, L);
#endif
        size_t k = len > 0 ? (size_t)len : 0;
        if (k > sizeof dng_cb_msg) { k = sizeof dng_cb_msg; while (k > 0 && ((unsigned char)msg[k] & 0xC0) == 0x80) k--; }
        if (k) memcpy(dng_cb_msg, msg, k);
        dng_cb_len = (int64_t)k;
        dng_cb_pend = 1;
        dng_fr_unwind(dng_cb_base); /* after the copy above: msg may live in a dropped value */
        longjmp(*dng_cb_jmp, 1);
    }
#endif
#ifdef DNG_PYEXT
    if (dng_py_jmp) {
        size_t k = len > 0 ? (size_t)len : 0, cap = sizeof dng_py_msg - 8;
        if (k > cap) { k = cap; while (k > 0 && ((unsigned char)msg[k] & 0xC0) == 0x80) k--; } /* cut on a UTF-8 boundary */
        memcpy(dng_py_msg, "panic: ", 7);
        if (k) memcpy(dng_py_msg + 7, msg, k);
        dng_py_msg[7 + k] = 0;
        fflush(stdout);
        dng_fr_unwind(dng_py_base);
        longjmp(*dng_py_jmp, 1);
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
#ifdef DNG_BT
    {
        char bt[4096];
        if (dng_bt_reraise) fputs(dng_cb_bt, stderr);
        else { dng_bt_fmt(bt, sizeof bt, L); fputs(bt, stderr); }
    }
#endif
    fflush(stderr);
#ifdef DNG_THREADS
    dng_task_cancel_on_panic(); /* async: drop the frames of the group's other children before exiting */
#endif
    exit(101);
}
static _Noreturn DNG_COLD void dng_panic_bytes(const char* msg, int64_t len) { dng_panic_at(dng_loc_p, msg, len); }
static inline void dng_cabi_in(void) { dng_cabi_depth++; }
static DNG_COLD void dng_cb_reraise(void) {
    char buf[sizeof dng_cb_msg];
    int64_t n = dng_cb_len;
    memcpy(buf, dng_cb_msg, (size_t)n);
    dng_cb_pend = 0;
#ifdef DNG_BT
    dng_bt_reraise = 1;
#endif
    dng_panic_at(dng_cb_loc, buf, n);
}
static inline void dng_cabi_out(void) {
    dng_cabi_depth--;
    if (dng_cb_pend) dng_cb_reraise();
}
static _Noreturn DNG_COLD void dng_panic_cstr(const char* msg) { dng_panic_bytes(msg, (int64_t)strlen(msg)); }
static _Noreturn DNG_COLD void dng_panic_cstr_at(const char* L, const char* msg) { dng_panic_at(L, msg, (int64_t)strlen(msg)); }

/* ---- stack overflow: `panic: tràn ngăn xếp (đệ quy quá sâu)` on stderr, exit 101 (no unwinding, no frames dropped).
   Windows: vectored exception handler + SetThreadStackGuarantee (the handler needs stack to run).
   POSIX (not wasi): SIGSEGV/SIGBUS on a per-thread sigaltstack; only faults near the thread's stack limit count. */
#define DNG_SO_MSG "panic: tr\xC3\xA0n ng\xC4\x83n x\xE1\xBA\xBFp (\xC4\x91\xE1\xBB\x87 quy qu\xC3\xA1 s\xC3\xA2u)\n"
#if defined(_WIN32)
#ifndef DNG_WINDOWS_H /* no <windows.h>: declare what we call (types compatible with the real prototypes) */
__declspec(dllimport) void* __stdcall AddVectoredExceptionHandler(unsigned long, void*);
__declspec(dllimport) int __stdcall SetThreadStackGuarantee(unsigned long*);
__declspec(dllimport) void* __stdcall GetStdHandle(unsigned long);
__declspec(dllimport) int __stdcall WriteFile(void*, const void*, unsigned long, unsigned long*, void*);
__declspec(dllimport) void __stdcall ExitProcess(unsigned int);
#endif
/* EXCEPTION_POINTERS starts with a pointer to EXCEPTION_RECORD, whose first field is the DWORD code */
static long __stdcall dng_so_handler(void* info) {
    if (**(unsigned long**)info != 0xC00000FDUL) return 0; /* EXCEPTION_CONTINUE_SEARCH */
    static volatile long once = 0;
    if (__atomic_exchange_n(&once, 1, __ATOMIC_ACQ_REL)) for (;;) {} /* another thread is already exiting */
    fflush(stdout);
    unsigned long n;
    WriteFile(GetStdHandle((unsigned long)-12), DNG_SO_MSG, (unsigned long)(sizeof DNG_SO_MSG - 1), &n, NULL);
    ExitProcess(101);
    return 0;
}
static void dng_stack_guard_thread(void) { unsigned long g = 65536; SetThreadStackGuarantee(&g); }
static void dng_stack_guard_init(void) {
#ifdef DNG_WINDOWS_H
    AddVectoredExceptionHandler(1, (PVECTORED_EXCEPTION_HANDLER)dng_so_handler);
#else
    AddVectoredExceptionHandler(1, (void*)dng_so_handler);
#endif
    dng_stack_guard_thread();
}
#elif !defined(__wasi__) && !defined(__wasm__)
#include <signal.h>
#include <pthread.h>
#include <unistd.h>
static __thread char* dng_so_lo; /* lowest address of this thread's stack */
static void dng_so_handler(int sig, siginfo_t* si, void* uc) {
    (void)uc;
    char* a = (char*)si->si_addr;
    if (dng_so_lo && a >= dng_so_lo - ((size_t)1 << 20) && a < dng_so_lo + ((size_t)128 << 10)) {
        fflush(stdout);
        ssize_t r = write(2, DNG_SO_MSG, sizeof DNG_SO_MSG - 1);
        (void)r;
        _exit(101);
    }
    signal(sig, SIG_DFL); /* a real wild access: return and fault again with the default action */
}
static void dng_stack_guard_thread(void) {
    size_t sz = (size_t)64 << 10;
    stack_t ss;
    ss.ss_sp = malloc(sz);
    ss.ss_size = sz;
    ss.ss_flags = 0;
    if (ss.ss_sp) sigaltstack(&ss, NULL);
#if defined(__linux__)
    pthread_attr_t at;
    void* lo = NULL;
    size_t len = 0;
    if (pthread_getattr_np(pthread_self(), &at) == 0) { pthread_attr_getstack(&at, &lo, &len); pthread_attr_destroy(&at); }
    dng_so_lo = (char*)lo;
#elif defined(__APPLE__)
    pthread_t me = pthread_self();
    dng_so_lo = (char*)pthread_get_stackaddr_np(me) - pthread_get_stacksize_np(me); /* addr is the top */
#endif
}
static void dng_stack_guard_init(void) {
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = dng_so_handler;
    sa.sa_flags = SA_SIGINFO | SA_ONSTACK;
    sigemptyset(&sa.sa_mask);
    sigaction(SIGSEGV, &sa, NULL);
    sigaction(SIGBUS, &sa, NULL);
    dng_stack_guard_thread();
}
#else
static void dng_stack_guard_thread(void) {}
static void dng_stack_guard_init(void) {}
#endif
static _Noreturn DNG_COLD void dng_panic_overflow(const char* L) { dng_panic_cstr_at(L, "tràn số nguyên"); }
static _Noreturn DNG_COLD void dng_panic_div0(const char* L) { dng_panic_cstr_at(L, "chia cho 0"); }
static _Noreturn DNG_COLD void dng_panic_cast(const char* L) { dng_panic_cstr_at(L, "chuyển kiểu không vừa"); }
static _Noreturn DNG_COLD void dng_panic_oom(void) { dng_panic_cstr_at(NULL, "hết bộ nhớ"); }

/* ---------------------------------------------------------------- memory */

#ifdef DNG_ALLOC_CHECK
/* Test-only: count live allocations; main() reports leaks / double frees. */
static int64_t dng_live_allocs = 0;
#define DNG_COUNT(d) ((void)DNG_ATOMIC_ADD(&dng_live_allocs, (d)))
#else
#define DNG_COUNT(d) ((void)0)
#endif

static void* dng_alloc(size_t n) {
    void* p = malloc(n ? n : 1);
    if (!p) dng_panic_oom();
    DNG_COUNT(1);
    return p;
}
static void* dng_realloc(void* p, size_t n) {
    void* q = realloc(p, n ? n : 1);
    if (!q) dng_panic_oom();
    if (!p) DNG_COUNT(1);
    return q;
}
static void dng_free(void* p) {
    if (p) { DNG_COUNT(-1); free(p); }
}
/* Grow a list buffer so that one more element fits. */
static void* dng_grow(void* data, int64_t* cap, size_t elsz) {
    int64_t nc = *cap ? *cap * 2 : 4;
    if (nc < *cap || (uint64_t)nc > (uint64_t)PTRDIFF_MAX / (elsz ? elsz : 1)) dng_panic_oom();
    *cap = nc;
    return dng_realloc(data, (size_t)nc * elsz);
}

/* ---------------------------------------------------------------- str */

typedef struct dng_str { const char* ptr; int64_t len; int64_t* rc; } dng_str;
typedef struct dng_list_str { dng_str* data; int64_t len; int64_t cap; } dng_list_str;
typedef struct dng_list_char { uint32_t* data; int64_t len; int64_t cap; } dng_list_char;

static inline void dng_drop_str(dng_str* s) {
    if (s->rc && DNG_ATOMIC_ADD(s->rc, -1) == 0) dng_free(s->rc);
    s->ptr = NULL; s->len = 0; s->rc = NULL;
}
static inline dng_str dng_clone_str(const dng_str* s) {
    if (s->rc) DNG_ATOMIC_ADD(s->rc, 1);
    return *s;
}
static inline dng_str dng_str_share(dng_str s, int64_t a, int64_t b) {
    if (s.rc) DNG_ATOMIC_ADD(s.rc, 1);
    dng_str r = { s.ptr ? s.ptr + a : s.ptr, b - a, s.rc };
    return r;
}

/* String builder: buffer = [int64_t rc][int64_t cap][bytes...], so finishing never copies and a
   uniquely owned heap str can be appended to in place (see dng_str_concat). */
typedef struct dng_sb { int64_t* mem; int64_t len; int64_t cap; } dng_sb;

static void dng_sb_reserve(dng_sb* sb, int64_t extra) {
    if (sb->len + extra <= sb->cap) return;
    int64_t nc = sb->cap ? sb->cap : 16;
    while (nc < sb->len + extra) { nc *= 2; if (nc <= 0) dng_panic_oom(); }
    sb->mem = (int64_t*)dng_realloc(sb->mem, 2 * sizeof(int64_t) + (size_t)nc);
    sb->cap = nc;
}
static inline void dng_sb_lit(dng_sb* sb, const char* p, int64_t n) {
    if (n <= 0) return;
    dng_sb_reserve(sb, n);
    memcpy((char*)(sb->mem + 2) + sb->len, p, (size_t)n);
    sb->len += n;
}
static inline void dng_sb_byte(dng_sb* sb, char c) { dng_sb_lit(sb, &c, 1); }
static inline void dng_sb_str(dng_sb* sb, dng_str s) { dng_sb_lit(sb, s.ptr, s.len); }
static dng_str dng_sb_finish(dng_sb* sb) {
    dng_str r = { NULL, 0, NULL };
    if (sb->len == 0) { dng_free(sb->mem); return r; }
    sb->mem[0] = 1; sb->mem[1] = sb->cap;
    r.ptr = (const char*)(sb->mem + 2); r.len = sb->len; r.rc = sb->mem;
    return r;
}

/* ---------------------------------------------------------------- utf-8 */

static int dng_utf8_encode(uint32_t c, char* out) {
    if (c < 0x80) { out[0] = (char)c; return 1; }
    if (c < 0x800) { out[0] = (char)(0xC0 | (c >> 6)); out[1] = (char)(0x80 | (c & 0x3F)); return 2; }
    if (c < 0x10000) {
        out[0] = (char)(0xE0 | (c >> 12)); out[1] = (char)(0x80 | ((c >> 6) & 0x3F));
        out[2] = (char)(0x80 | (c & 0x3F)); return 3;
    }
    out[0] = (char)(0xF0 | (c >> 18)); out[1] = (char)(0x80 | ((c >> 12) & 0x3F));
    out[2] = (char)(0x80 | ((c >> 6) & 0x3F)); out[3] = (char)(0x80 | (c & 0x3F)); return 4;
}
/* Decode the scalar at p (valid UTF-8 assumed: every dng_str is valid). */
static uint32_t dng_utf8_decode(const unsigned char* p, int64_t n, int* adv) {
    uint32_t b = p[0];
    if (b < 0x80 || n < 2) { *adv = 1; return b; }
    if (b < 0xE0) { *adv = 2; return ((b & 0x1F) << 6) | (p[1] & 0x3F); }
    if (b < 0xF0 || n < 4) { *adv = 3; return ((b & 0x0F) << 12) | ((p[1] & 0x3Fu) << 6) | (p[2] & 0x3F); }
    *adv = 4;
    return ((b & 0x07) << 18) | ((p[1] & 0x3Fu) << 12) | ((p[2] & 0x3Fu) << 6) | (p[3] & 0x3F);
}
/* Full validation (used for data entering from outside, e.g. files). */
static bool dng_utf8_valid(const unsigned char* p, int64_t n) {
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
static inline bool dng_is_boundary(dng_str s, int64_t i) {
    return i == 0 || i == s.len || (i > 0 && i < s.len && (((unsigned char)s.ptr[i]) & 0xC0) != 0x80);
}

/* ---------------------------------------------------------------- fmt */

static void dng_sb_u64(dng_sb* sb, uint64_t v) {
    char buf[24]; int n = 0;
    do { buf[sizeof buf - 1 - n++] = (char)('0' + v % 10); v /= 10; } while (v);
    dng_sb_lit(sb, buf + sizeof buf - n, n);
}
static void dng_sb_i64(dng_sb* sb, int64_t v) {
    if (v < 0) { dng_sb_byte(sb, '-'); dng_sb_u64(sb, (uint64_t)0 - (uint64_t)v); }
    else dng_sb_u64(sb, (uint64_t)v);
}
static inline void dng_sb_char(dng_sb* sb, uint32_t c) {
    char b[4]; dng_sb_lit(sb, b, dng_utf8_encode(c, b));
}
/* Normalize printf %g output: exponent with at least 2 digits, no extra zeros (msvcrt prints 3). */
static void dng_sb_float_text(dng_sb* sb, const char* s) {
    const char* e = strchr(s, 'e');
    bool plain = true;
    for (const char* q = s; *q; q++) if (!(*q == '-' || (*q >= '0' && *q <= '9'))) plain = false;
    if (!e) {
        dng_sb_lit(sb, s, (int64_t)strlen(s));
        if (plain) dng_sb_lit(sb, ".0", 2);
        return;
    }
    dng_sb_lit(sb, s, (int64_t)(e - s) + 2); /* mantissa + "e" + sign */
    const char* d = e + 2;
    while (*d == '0' && strlen(d) > 2) d++;
    dng_sb_lit(sb, d, (int64_t)strlen(d));
}
/* NaN/inf spelled the same on every libc (glibc/musl print "-nan", the Windows CRT "-nan(ind)"). */
static bool dng_sb_nonfinite(dng_sb* sb, double v) {
    if (v != v) { dng_sb_lit(sb, "nan", 3); return true; }
    if (v - v != 0.0) {
        if (v < 0) dng_sb_lit(sb, "-inf", 4); else dng_sb_lit(sb, "inf", 3);
        return true;
    }
    return false;
}
static void dng_fmt_f64(dng_sb* sb, const double* v) {
    if (dng_sb_nonfinite(sb, *v)) return;
    char buf[40];
    for (int p = 15; p <= 17; p++) {
        snprintf(buf, sizeof buf, "%.*g", p, *v);
        if (strtod(buf, NULL) == *v) break;
    }
    dng_sb_float_text(sb, buf);
}
static void dng_fmt_f32(dng_sb* sb, const float* v) {
    if (dng_sb_nonfinite(sb, (double)*v)) return;
    char buf[40];
    for (int p = 6; p <= 9; p++) {
        snprintf(buf, sizeof buf, "%.*g", p, (double)*v);
        if (strtof(buf, NULL) == *v) break;
    }
    dng_sb_float_text(sb, buf);
}
static void dng_fmt_i8(dng_sb* sb, const int8_t* v) { dng_sb_i64(sb, *v); }
static void dng_fmt_i16(dng_sb* sb, const int16_t* v) { dng_sb_i64(sb, *v); }
static void dng_fmt_i32(dng_sb* sb, const int32_t* v) { dng_sb_i64(sb, *v); }
static void dng_fmt_i64(dng_sb* sb, const int64_t* v) { dng_sb_i64(sb, *v); }
static void dng_fmt_u8(dng_sb* sb, const uint8_t* v) { dng_sb_u64(sb, *v); }
static void dng_fmt_u16(dng_sb* sb, const uint16_t* v) { dng_sb_u64(sb, *v); }
static void dng_fmt_u32(dng_sb* sb, const uint32_t* v) { dng_sb_u64(sb, *v); }
static void dng_fmt_u64(dng_sb* sb, const uint64_t* v) { dng_sb_u64(sb, *v); }
static void dng_fmt_bool(dng_sb* sb, const bool* v) {
    if (*v) dng_sb_lit(sb, "true", 4); else dng_sb_lit(sb, "false", 5);
}
static void dng_sb_escaped(dng_sb* sb, uint32_t c, uint32_t quote) {
    if (c == quote || c == '\\') { dng_sb_byte(sb, '\\'); dng_sb_char(sb, c); }
    else if (c == '\n') dng_sb_lit(sb, "\\n", 2);
    else if (c == '\t') dng_sb_lit(sb, "\\t", 2);
    else if (c == '\r') dng_sb_lit(sb, "\\r", 2);
    else if (c == 0) dng_sb_lit(sb, "\\0", 2);
    else dng_sb_char(sb, c);
}
/* Nested (inside composites) display: quoted. */
static void dng_fmt_char(dng_sb* sb, const uint32_t* v) {
    dng_sb_byte(sb, '\''); dng_sb_escaped(sb, *v, '\''); dng_sb_byte(sb, '\'');
}
static void dng_fmt_str(dng_sb* sb, const dng_str* v) {
    dng_sb_byte(sb, '"');
    int64_t i = 0;
    while (i < v->len) {
        int adv;
        uint32_t c = dng_utf8_decode((const unsigned char*)v->ptr + i, v->len - i, &adv);
        dng_sb_escaped(sb, c, '"');
        i += adv;
    }
    dng_sb_byte(sb, '"');
}

/* ---------------------------------------------------------------- checks */

static _Noreturn DNG_COLD void dng_panic_index(int64_t i, int64_t n, const char* L) {
    dng_sb sb = { NULL, 0, 0 };
    dng_sb_lit(&sb, "chỉ số ngoài phạm vi: ", (int64_t)strlen("chỉ số ngoài phạm vi: "));
    dng_sb_i64(&sb, i);
    dng_sb_lit(&sb, " (độ dài ", (int64_t)strlen(" (độ dài "));
    dng_sb_i64(&sb, n);
    dng_sb_byte(&sb, ')');
    dng_panic_at(L, (const char*)(sb.mem + 2), sb.len);
}
static inline int64_t dng_idx(int64_t i, int64_t n, const char* L) {
    if (i < 0 || i >= n) dng_panic_index(i, n, L);
    return i;
}
static _Noreturn DNG_COLD void dng_panic_boundary(int64_t i, const char* L) {
    dng_sb sb = { NULL, 0, 0 };
    dng_sb_lit(&sb, "chỉ số không nằm ở ranh giới ký tự: ", (int64_t)strlen("chỉ số không nằm ở ranh giới ký tự: "));
    dng_sb_i64(&sb, i);
    dng_panic_at(L, (const char*)(sb.mem + 2), sb.len);
}

/* Integer ops per type: K = suffix, T = type, UT = unsigned type for shifts, S = signed?, MIN, BITS. */
/* sign test picked by the preprocessor: an unsigned `a < 0` trips gcc -Wtype-limits (-Wextra -Werror) */
#define DNG_ISNEG_0(a) 0
#define DNG_ISNEG_1(a) ((a) < 0)
#define DNG_ISNEG(S, a) DNG_ISNEG_##S(a)
#define DNG_INT_OPS(K, T, UT, S, MIN, BITS) \
static inline T dng_add_##K(T a, T b, const char* L) { T r; if (__builtin_add_overflow(a, b, &r)) dng_panic_overflow(L); return r; } \
static inline T dng_sub_##K(T a, T b, const char* L) { T r; if (__builtin_sub_overflow(a, b, &r)) dng_panic_overflow(L); return r; } \
static inline T dng_mul_##K(T a, T b, const char* L) { T r; if (__builtin_mul_overflow(a, b, &r)) dng_panic_overflow(L); return r; } \
static inline T dng_wadd_##K(T a, T b) { T r; (void)__builtin_add_overflow(a, b, &r); return r; } \
static inline T dng_wsub_##K(T a, T b) { T r; (void)__builtin_sub_overflow(a, b, &r); return r; } \
static inline T dng_wmul_##K(T a, T b) { T r; (void)__builtin_mul_overflow(a, b, &r); return r; } \
static inline T dng_div_##K(T a, T b, const char* L) { \
    if (b == 0) dng_panic_div0(L); \
    if (S && a == (T)(MIN) && b == (T)-1) dng_panic_overflow(L); \
    return (T)(a / b); } \
static inline T dng_mod_##K(T a, T b, const char* L) { \
    if (b == 0) dng_panic_div0(L); \
    if (S && a == (T)(MIN) && b == (T)-1) dng_panic_overflow(L); \
    return (T)(a % b); } \
static inline T dng_neg_##K(T a, const char* L) { T r; if (__builtin_sub_overflow((T)0, a, &r)) dng_panic_overflow(L); return r; } \
static inline T dng_abs_##K(T a, const char* L) { return DNG_ISNEG(S, a) ? dng_neg_##K(a, L) : a; } \
static inline T dng_shl_##K(T a, T b, const char* L) { \
    /* negative (signed) or >= BITS as one unsigned compare; huge u64 counts land here too */ \
    if ((uint64_t)(int64_t)b >= (uint64_t)(BITS)) dng_panic_overflow(L); \
    return (T)((UT)a << (int)b); } \
static inline T dng_shr_##K(T a, T b, const char* L) { \
    if ((uint64_t)(int64_t)b >= (uint64_t)(BITS)) dng_panic_overflow(L); \
    return (T)(a >> (int)b); }

DNG_INT_OPS(i8, int8_t, uint32_t, 1, INT8_MIN, 8)
DNG_INT_OPS(i16, int16_t, uint32_t, 1, INT16_MIN, 16)
DNG_INT_OPS(i32, int32_t, uint32_t, 1, INT32_MIN, 32)
DNG_INT_OPS(i64, int64_t, uint64_t, 1, INT64_MIN, 64)
DNG_INT_OPS(u8, uint8_t, uint32_t, 0, 0, 8)
DNG_INT_OPS(u16, uint16_t, uint32_t, 0, 0, 16)
DNG_INT_OPS(u32, uint32_t, uint32_t, 0, 0, 32)
DNG_INT_OPS(u64, uint64_t, uint64_t, 0, 0, 64)

/* Checked numeric casts. */
static inline int64_t dng_cast_si(int64_t v, int64_t lo, uint64_t hi, const char* L) {
    if (v < lo || (v > 0 && (uint64_t)v > hi)) dng_panic_cast(L);
    return v;
}
static inline uint64_t dng_cast_ui(uint64_t v, uint64_t hi, const char* L) {
    if (v > hi) dng_panic_cast(L);
    return v;
}
static inline int64_t dng_f2i_s(double v, double lo, double hi, const char* L) {
    if (!(v < hi && (v >= lo || v > lo - 1.0))) dng_panic_cast(L);
    return (int64_t)v;
}
static inline uint64_t dng_f2i_u(double v, double hi, const char* L) {
    if (!(v > -1.0 && v < hi)) dng_panic_cast(L);
    return (uint64_t)v;
}
static inline uint32_t dng_to_char_u(uint64_t v, const char* L) {
    if (v > 0x10FFFF || (v >= 0xD800 && v <= 0xDFFF)) dng_panic_cast(L);
    return (uint32_t)v;
}
static inline uint32_t dng_to_char_s(int64_t v, const char* L) {
    if (v < 0) dng_panic_cast(L);
    return dng_to_char_u((uint64_t)v, L);
}

/* ---------------------------------------------------------------- str ops */

static inline dng_str dng_str_lit(const char* p, int64_t n) { dng_str s = { p, n, NULL }; return s; }
static bool dng_bytes_eq(const char* a, const char* b, int64_t n) { return n == 0 || memcmp(a, b, (size_t)n) == 0; }
static inline bool dng_str_eq(dng_str a, dng_str b) { return a.len == b.len && dng_bytes_eq(a.ptr, b.ptr, a.len); }
static int dng_str_cmp(dng_str a, dng_str b) {
    int64_t n = a.len < b.len ? a.len : b.len;
    int c = n ? memcmp(a.ptr, b.ptr, (size_t)n) : 0;
    if (c) return c < 0 ? -1 : 1;
    return a.len < b.len ? -1 : (a.len > b.len ? 1 : 0);
}
/* `a` is borrowed (the caller drops it afterwards). If it is the sole owner of a heap buffer with spare
   capacity, append in place and return a second reference to the same buffer: `a` keeps its own len, so
   neither it nor any alias observes the bytes past its end. Otherwise copy into a buffer whose capacity
   rounds up to a power of two >= 16, which makes repeated `s += x` amortized O(len(x)). */
static dng_str dng_str_concat(dng_str a, dng_str b) {
    if (a.rc && a.rc != b.rc && a.ptr == (const char*)(a.rc + 2) && __atomic_load_n(a.rc, __ATOMIC_ACQUIRE) == 1
        && a.len + b.len <= a.rc[1]) {
        if (b.len > 0) memcpy((char*)a.ptr + a.len, b.ptr, (size_t)b.len);
        DNG_ATOMIC_ADD(a.rc, 1);
        a.len += b.len;
        return a;
    }
    dng_sb sb = { NULL, 0, 0 };
    dng_sb_reserve(&sb, a.len + b.len);
    dng_sb_str(&sb, a); dng_sb_str(&sb, b);
    return dng_sb_finish(&sb);
}
static uint32_t dng_str_at(dng_str s, int64_t i, const char* L) {
    if (i < 0 || i >= s.len) dng_panic_index(i, s.len, L);
    if (!dng_is_boundary(s, i)) dng_panic_boundary(i, L);
    int adv;
    return dng_utf8_decode((const unsigned char*)s.ptr + i, s.len - i, &adv);
}
static dng_str dng_str_slice(dng_str s, int64_t a, int64_t b, const char* L) {
    if (a < 0 || a > s.len) dng_panic_index(a, s.len, L);
    if (b < a || b > s.len) dng_panic_index(b, s.len, L);
    if (!dng_is_boundary(s, a)) dng_panic_boundary(a, L);
    if (!dng_is_boundary(s, b)) dng_panic_boundary(b, L);
    return dng_str_share(s, a, b);
}
static bool dng_char_is_space(uint32_t c) {
    return (c >= 0x09 && c <= 0x0D) || c == 0x20 || c == 0x85 || c == 0xA0 || c == 0x1680 ||
           (c >= 0x2000 && c <= 0x200A) || c == 0x2028 || c == 0x2029 || c == 0x202F ||
           c == 0x205F || c == 0x3000;
}
static inline bool dng_char_is_digit(uint32_t c) { return c >= '0' && c <= '9'; }
/* shortcut: range table of the main alphabetic blocks, not the full Unicode Alphabetic property;
   upgrade to a generated table if a script outside these blocks matters. */
static bool dng_char_is_alpha(uint32_t c) {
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
static dng_str dng_str_trim(dng_str s) {
    int64_t a = 0, b = s.len;
    while (a < b) {
        int adv;
        uint32_t c = dng_utf8_decode((const unsigned char*)s.ptr + a, b - a, &adv);
        if (!dng_char_is_space(c)) break;
        a += adv;
    }
    while (b > a) {
        int64_t st = b - 1;
        while (st > a && (((unsigned char)s.ptr[st]) & 0xC0) == 0x80) st--;
        int adv;
        uint32_t c = dng_utf8_decode((const unsigned char*)s.ptr + st, b - st, &adv);
        if (!dng_char_is_space(c)) break;
        b = st;
    }
    return dng_str_share(s, a, b);
}
static bool dng_str_parse_int(dng_str s, int64_t* out) {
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
static bool dng_str_find(dng_str s, dng_str needle, int64_t from, int64_t* at) {
    for (int64_t i = from; i + needle.len <= s.len; i++)
        if (dng_bytes_eq(s.ptr + i, needle.ptr, needle.len)) { *at = i; return true; }
    return false;
}
static bool dng_str_contains(dng_str s, dng_str n) { int64_t at; return dng_str_find(s, n, 0, &at); }
static bool dng_str_starts_with(dng_str s, dng_str p) { return p.len <= s.len && dng_bytes_eq(s.ptr, p.ptr, p.len); }
static bool dng_str_ends_with(dng_str s, dng_str p) {
    return p.len <= s.len && dng_bytes_eq(s.ptr + (s.len - p.len), p.ptr, p.len);
}
static void dng_rt_push_str(dng_list_str* l, dng_str v) {
    if (l->len == l->cap) l->data = (dng_str*)dng_grow(l->data, &l->cap, sizeof(dng_str));
    l->data[l->len++] = v;
}
/* Rust `str::split` semantics; empty separator yields [s]. */
static dng_list_str dng_str_split(dng_str s, dng_str sep) {
    dng_list_str l = { NULL, 0, 0 };
    if (sep.len == 0) { dng_rt_push_str(&l, dng_str_share(s, 0, s.len)); return l; }
    int64_t start = 0, at;
    while (dng_str_find(s, sep, start, &at)) {
        dng_rt_push_str(&l, dng_str_share(s, start, at));
        start = at + sep.len;
    }
    dng_rt_push_str(&l, dng_str_share(s, start, s.len));
    return l;
}
/* Rust `str::lines` semantics: split on \n, strip one trailing \r, no trailing empty line. */
static dng_list_str dng_str_lines(dng_str s) {
    dng_list_str l = { NULL, 0, 0 };
    int64_t start = 0;
    while (start < s.len) {
        int64_t e = start;
        while (e < s.len && s.ptr[e] != '\n') e++;
        int64_t ce = (e > start && s.ptr[e - 1] == '\r') ? e - 1 : e;
        dng_rt_push_str(&l, dng_str_share(s, start, ce));
        start = e + 1;
    }
    return l;
}
static dng_list_char dng_str_chars(dng_str s) {
    dng_list_char l = { NULL, 0, 0 };
    int64_t i = 0;
    while (i < s.len) {
        int adv;
        uint32_t c = dng_utf8_decode((const unsigned char*)s.ptr + i, s.len - i, &adv);
        if (l.len == l.cap) l.data = (uint32_t*)dng_grow(l.data, &l.cap, sizeof(uint32_t));
        l.data[l.len++] = c;
        i += adv;
    }
    return l;
}

/* ---------------------------------------------------------------- dict support */

/* now + ms without int64 overflow (ms <= 0 counts as 0): a huge timeout must mean "far away", not a wrapped past deadline. */
static inline int64_t dng_deadline(int64_t now, int64_t ms) {
    if (ms <= 0) return now;
    return ms > INT64_MAX - now ? INT64_MAX : now + ms;
}
static void* dng_realloc_n(void* p, int64_t n, size_t elsz) {
    if (n < 0 || (uint64_t)n > (uint64_t)PTRDIFF_MAX / (elsz ? elsz : 1)) dng_panic_oom();
    return dng_realloc(p, (size_t)n * elsz);
}
/* shortcut: fixed-seed hashes keep output reproducible but are open to HashDoS with adversarial
   keys; add a per-process random seed if untrusted input is hashed at scale. */
static inline uint64_t dng_hash_u64(uint64_t x) { /* splitmix64 finalizer */
    x += UINT64_C(0x9E3779B97F4A7C15);
    x = (x ^ (x >> 30)) * UINT64_C(0xBF58476D1CE4E5B9);
    x = (x ^ (x >> 27)) * UINT64_C(0x94D049BB133111EB);
    return x ^ (x >> 31);
}
static inline uint64_t dng_hash_int(uint64_t x) { return x * UINT64_C(0x9E3779B97F4A7C15); } /* callers use the high bits */
static uint64_t dng_hash_str(dng_str s) { /* FNV-1a, then mixed so low bits are usable */
    uint64_t h = UINT64_C(0xCBF29CE484222325);
    for (int64_t i = 0; i < s.len; i++) { h ^= (unsigned char)s.ptr[i]; h *= UINT64_C(0x100000001B3); }
    return dng_hash_u64(h);
}

/* ---------------------------------------------------------------- format specs */

static void dng_sb_radix_u(dng_sb* sb, uint64_t v, unsigned base, bool upper) {
    const char* dig = upper ? "0123456789ABCDEF" : "0123456789abcdef";
    char buf[64]; int n = 0;
    do { buf[sizeof buf - 1 - n++] = dig[v % base]; v /= base; } while (v);
    dng_sb_lit(sb, buf + sizeof buf - n, n);
}
static void dng_sb_radix_s(dng_sb* sb, int64_t v, unsigned base, bool upper) {
    if (v < 0) { dng_sb_byte(sb, '-'); dng_sb_radix_u(sb, (uint64_t)0 - (uint64_t)v, base, upper); }
    else dng_sb_radix_u(sb, (uint64_t)v, base, upper);
}
/* Fixed notation with `prec` digits after the point (precision capped at 400). */
static void dng_sb_fixed(dng_sb* sb, double v, uint32_t prec) {
    if (dng_sb_nonfinite(sb, v)) return;
    int p = prec > 400 ? 400 : (int)prec;
    size_t cap = 320 + (size_t)p; /* %f of DBL_MAX has 309 integer digits */
    char* buf = (char*)dng_alloc(cap);
    int n = snprintf(buf, cap, "%.*f", p, v);
    if (n > 0) dng_sb_lit(sb, buf, n < (int)cap ? n : (int)cap - 1);
    dng_free(buf);
}
/* Append `tmp` to `out` padded to `width` Unicode scalars; align 0 left, 1 right, 2 center
   (extra fill to the right); `zero` pads with '0' after a leading sign. Frees `tmp`. */
static void dng_sb_pad(dng_sb* out, dng_sb* tmp, uint32_t fill, int align, bool zero, int64_t width) {
    const char* s = tmp->mem ? (const char*)(tmp->mem + 2) : "";
    int64_t n = tmp->len, chars = 0;
    for (int64_t i = 0; i < n; i++) if ((((unsigned char)s[i]) & 0xC0) != 0x80) chars++;
    int64_t pad = width > chars ? width - chars : 0;
    if (zero) {
        int64_t sign = (n > 0 && (s[0] == '-' || s[0] == '+')) ? 1 : 0;
        dng_sb_lit(out, s, sign);
        for (int64_t i = 0; i < pad; i++) dng_sb_byte(out, '0');
        dng_sb_lit(out, s + sign, n - sign);
    } else {
        int64_t left = align == 0 ? 0 : (align == 1 ? pad : pad / 2);
        for (int64_t i = 0; i < left; i++) dng_sb_char(out, fill);
        dng_sb_lit(out, s, n);
        for (int64_t i = left; i < pad; i++) dng_sb_char(out, fill);
    }
    dng_free(tmp->mem);
}

/* ---------------------------------------------------------------- io */

static void dng_print_str(dng_str s) {
    if (s.len > 0) fwrite(s.ptr, 1, (size_t)s.len, stdout);
    fputc('\n', stdout);
}
static _Noreturn void dng_panic_str(dng_str s, const char* L) { dng_panic_at(L, s.ptr, s.len); }

/* ---------------------------------------------------------------- C FFI */

static inline void* dng_nonnull(void* p, const char* L) {
    if (!p) dng_panic_cstr_at(L, "con trỏ null");
    return p;
}
/* Temporary NUL-terminated copy of a str for a C `const char*` param; freed after the call. */
static char* dng_cstr(dng_str s) {
    char* p = (char*)dng_alloc((size_t)s.len + 1);
    if (s.len > 0) memcpy(p, s.ptr, (size_t)s.len);
    p[s.len] = 0;
    return p;
}
static dng_str dng_array_to_str(const void* data, int64_t n);
/* NUL-terminated C string -> str; invalid UTF-8 becomes U+FFFD (a str must be valid: the decoders read ahead by lead byte). */
static dng_str dng_ptr_to_str(const void* p) { return dng_array_to_str(p, p ? (int64_t)strlen((const char*)p) : 0); }
/* `array[u8, N]` -> str: bytes up to the first NUL; each invalid byte becomes U+FFFD. */
static dng_str dng_array_to_str(const void* data, int64_t n) {
    const unsigned char* p = (const unsigned char*)data;
    int64_t len = 0;
    while (len < n && p[len]) len++;
    dng_sb sb = { NULL, 0, 0 };
    for (int64_t i = 0; i < len;) {
        unsigned b = p[i];
        int64_t k = b < 0x80 ? 1 : (b & 0xE0) == 0xC0 ? 2 : (b & 0xF0) == 0xE0 ? 3 : (b & 0xF8) == 0xF0 ? 4 : 0;
        if (k && i + k <= len && dng_utf8_valid(p + i, k)) { dng_sb_lit(&sb, (const char*)p + i, k); i += k; }
        else { dng_sb_lit(&sb, "\xEF\xBF\xBD", 3); i++; }
    }
    return dng_sb_finish(&sb);
}
/* Hand-written hex (not %p): same output on every libc. */
static void dng_sb_ptr(dng_sb* sb, const void* p) {
    if (!p) { dng_sb_lit(sb, "ptr(null)", 9); return; }
    dng_sb_lit(sb, "ptr(0x", 6);
    dng_sb_radix_u(sb, (uint64_t)(uintptr_t)p, 16, false);
    dng_sb_byte(sb, ')');
}

#ifdef _WIN32
#include <wchar.h>
#ifndef DNG_WINDOWS_H /* no <windows.h> (its macros clash with headers such as raylib's): declare the two we need */
__declspec(dllimport) int __stdcall SetConsoleOutputCP(unsigned int);
__declspec(dllimport) int __stdcall SetConsoleCP(unsigned int);
__declspec(dllimport) int __stdcall MultiByteToWideChar(unsigned int, unsigned long, const char*, int, wchar_t*, int);
#endif
#endif

static void dng_set_owned(dng_str* dst, dng_sb* sb) { dng_drop_str(dst); *dst = dng_sb_finish(sb); }

/* std/fs.dng `read_file_raw`: 0 ok, 1 not found, 2 io error. `path` is borrowed. */
static int64_t dng_fs_read_file(dng_str path, dng_str* out, dng_str* err) {
    dng_sb msg = { NULL, 0, 0 };
    char* cpath = (char*)dng_alloc((size_t)path.len + 1);
    if (path.len > 0) memcpy(cpath, path.ptr, (size_t)path.len);
    cpath[path.len] = 0;
    FILE* f = NULL;
    if ((int64_t)strlen(cpath) == path.len) {
#ifdef _WIN32
        int wn = MultiByteToWideChar(65001, 0, cpath, -1, NULL, 0);
        if (wn > 0) {
            wchar_t* w = (wchar_t*)dng_alloc((size_t)wn * sizeof(wchar_t));
            MultiByteToWideChar(65001, 0, cpath, -1, w, wn);
            errno = 0;
            f = _wfopen(w, L"rb");
            dng_free(w);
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
        dng_free(cpath);
        if (e == ENOENT) {
            dng_sb_str(&msg, path);
            dng_set_owned(err, &msg);
            return 1;
        }
        dng_sb_str(&msg, path);
        dng_sb_lit(&msg, ": ", 2);
        const char* es = strerror(e);
        dng_sb_lit(&msg, es, (int64_t)strlen(es));
        dng_set_owned(err, &msg);
        return 2;
    }
    dng_free(cpath);
    dng_sb data = { NULL, 0, 0 };
    char buf[65536];
    size_t n;
    while ((n = fread(buf, 1, sizeof buf, f)) > 0) dng_sb_lit(&data, buf, (int64_t)n);
    bool bad = ferror(f) != 0;
    fclose(f);
    if (bad || !dng_utf8_valid(data.mem ? (const unsigned char*)(data.mem + 2) : (const unsigned char*)"", data.len)) {
        dng_free(data.mem);
        dng_sb_str(&msg, path);
        if (bad) dng_sb_lit(&msg, ": lỗi đọc file", (int64_t)strlen(": lỗi đọc file"));
        else dng_sb_lit(&msg, ": không phải UTF-8 hợp lệ", (int64_t)strlen(": không phải UTF-8 hợp lệ"));
        dng_set_owned(err, &msg);
        return 2;
    }
    dng_set_owned(out, &data);
    return 0;
}

/* ---------------------------------------------------------------- closures, list slice */

typedef void (*dng_code)(void); /* generic code pointer; cast back to the real signature to call */
/* Closure value: code + borrowed environment (`envn` capture pointers in the creating frame).
   Code signature: R f(void** env, params...). */
typedef struct dng_fn { dng_code code; void** env; int64_t envn; } dng_fn;

/* Escaping closure (`Ty::Clo`): heap block, refcounted (`rc` counts extra owners, atomic), holding its
   captured values by value. `env[i]` points at the i-th captured value inside the same block. */
typedef struct dng_clo {
    int64_t rc;
    dng_code code;
    void (*drop)(struct dng_clo*); /* drops the captured values */
    void** env;
    int64_t envn;
} dng_clo;
static void dng_drop_clo(dng_clo** p) {
    dng_clo* c = *p;
    *p = NULL;
    if (c && DNG_ATOMIC_ADD(&c->rc, -1) < 0) { c->drop(c); dng_free(c); }
}
static dng_clo* dng_clone_clo(dng_clo* const* p) {
    if (*p) DNG_ATOMIC_ADD(&(*p)->rc, 1);
    return *p;
}
static void dng_fmt_clo(dng_sb* sb, dng_clo* const* v) { (void)v; dng_sb_lit(sb, "fn", 2); }

static void dng_range_check(int64_t a, int64_t b, int64_t n, const char* L) {
    if (a < 0 || a > n) dng_panic_index(a, n, L);
    if (b < a || b > n) dng_panic_index(b, n, L);
}

/* ---------------------------------------------------------------- std.thread (DNG_THREADS) */

#ifdef DNG_THREADS
#if defined(__wasi__) || defined(__wasm__)
#error "std.thread không có trên wasm32"
#endif
#ifdef _WIN32
typedef SRWLOCK dng_mutex;
typedef CONDITION_VARIABLE dng_cond;
typedef HANDLE dng_os_thread;
static void dng_mutex_init(dng_mutex* m) { InitializeSRWLock(m); }
static void dng_mutex_destroy(dng_mutex* m) { (void)m; }
static void dng_lock(dng_mutex* m) { AcquireSRWLockExclusive(m); }
static void dng_unlock(dng_mutex* m) { ReleaseSRWLockExclusive(m); }
static void dng_cond_init(dng_cond* c) { InitializeConditionVariable(c); }
static void dng_cond_destroy(dng_cond* c) { (void)c; }
static void dng_cond_wait(dng_cond* c, dng_mutex* m) { SleepConditionVariableSRW(c, m, INFINITE, 0); }
static void dng_cond_broadcast(dng_cond* c) { WakeAllConditionVariable(c); }
#else
#include <pthread.h>
typedef pthread_mutex_t dng_mutex;
typedef pthread_cond_t dng_cond;
typedef pthread_t dng_os_thread;
static void dng_mutex_init(dng_mutex* m) { pthread_mutex_init(m, NULL); }
static void dng_mutex_destroy(dng_mutex* m) { pthread_mutex_destroy(m); }
static void dng_lock(dng_mutex* m) { pthread_mutex_lock(m); }
static void dng_unlock(dng_mutex* m) { pthread_mutex_unlock(m); }
static void dng_cond_init(dng_cond* c) { pthread_cond_init(c, NULL); }
static void dng_cond_destroy(dng_cond* c) { pthread_cond_destroy(c); }
static void dng_cond_wait(dng_cond* c, dng_mutex* m) { pthread_cond_wait(c, m); }
static void dng_cond_broadcast(dng_cond* c) { pthread_cond_broadcast(c); }
#endif

/* True on every thread started by `dng_scope_spawn`; false on the thread that runs `main` and the async executor. */
static _Thread_local bool dng_in_thread;
/* A thread spawned on a scope; owned by the scope, freed when the scope ends. */
typedef struct dng_thread {
    dng_os_thread os;
    dng_fn f;                         /* env copied to the heap */
    dng_clo* clo;                     /* spawn_clo: keeps the closure (and f.env targets) alive */
    void* res;                        /* result storage, written by `run` */
    void (*run)(struct dng_thread*);  /* per result type: *res = f() */
    void (*drop)(void*);              /* drops *res; NULL for POD results */
    bool joined;
    struct dng_thread* next;
} dng_thread;
typedef struct dng_scope { dng_thread* threads; } dng_scope;

#ifdef _WIN32
static DWORD WINAPI dng_thread_main(LPVOID t) { dng_in_thread = true; dng_stack_guard_thread(); ((dng_thread*)t)->run((dng_thread*)t); return 0; }
static bool dng_os_start(dng_thread* t) { t->os = CreateThread(NULL, 0, dng_thread_main, t, 0, NULL); return t->os != NULL; }
static void dng_os_join(dng_thread* t) { WaitForSingleObject(t->os, INFINITE); CloseHandle(t->os); }
#else
static void* dng_thread_main(void* t) { dng_in_thread = true; dng_stack_guard_thread(); ((dng_thread*)t)->run((dng_thread*)t); return NULL; }
static bool dng_os_start(dng_thread* t) {
    pthread_attr_t a;
    pthread_attr_init(&a);
    pthread_attr_setstacksize(&a, (size_t)8 << 20); /* musl's default (128 KiB) is too small */
    bool ok = pthread_create(&t->os, &a, dng_thread_main, t) == 0;
    pthread_attr_destroy(&a);
    return ok;
}
static void dng_os_join(dng_thread* t) { pthread_join(t->os, NULL); }
#endif

static void dng_run_unit(dng_thread* t) { ((void (*)(void**))t->f.code)(t->f.env); }
static dng_thread* dng_scope_spawn(dng_scope* s, dng_fn f, size_t ressz, void (*run)(dng_thread*), void (*drop)(void*)) {
    dng_thread* t = (dng_thread*)dng_alloc(sizeof *t);
    memset(t, 0, sizeof *t);
    t->f = f;
    t->f.env = NULL;
    if (f.envn > 0) {
        t->f.env = (void**)dng_realloc_n(NULL, f.envn, sizeof(void*));
        memcpy(t->f.env, f.env, (size_t)f.envn * sizeof(void*));
    }
    t->res = dng_alloc(ressz);
    memset(t->res, 0, ressz);
    t->run = run;
    t->drop = drop;
    t->next = s->threads;
    s->threads = t;
    if (!dng_os_start(t)) dng_panic_cstr("không tạo được thread");
    return t;
}
static dng_thread* dng_scope_spawn_clo(dng_scope* s, dng_clo* c, size_t ressz, void (*run)(dng_thread*), void (*drop)(void*)) {
    dng_fn f = { c->code, c->env, c->envn };
    dng_thread* t = dng_scope_spawn(s, f, ressz, run, drop);
    t->clo = c; /* only read by the scope owner, after the join */
    return t;
}
static void* dng_thread_join(dng_thread* t) {
    if (!t->joined) { dng_os_join(t); t->joined = true; }
    return t->res;
}
static void dng_scope_end(dng_scope* s) {
    for (dng_thread* t = s->threads; t; t = t->next) dng_thread_join(t);
    while (s->threads) {
        dng_thread* t = s->threads;
        s->threads = t->next;
        if (t->drop) t->drop(t->res);
        dng_free(t->res);
        dng_free(t->f.env);
        if (t->clo) dng_drop_clo(&t->clo);
        dng_free(t);
    }
}
static void dng_fmt_jh(dng_sb* sb, dng_thread* const* v) { (void)v; dng_sb_lit(sb, "thread.JoinHandle", 17); }

/* Unbounded FIFO of `elsz`-byte values (ring buffer); shared by every Sender/Receiver end. */
static void dng_task_wake(void* t);
static void dng_wake(void* t);
static void dng_group_done(void* g);
typedef struct dng_chan {
    dng_mutex m;
    dng_cond c;
    int64_t refs; /* atomic: every Sender and Receiver end */
    int64_t senders; /* live Sender ends; guarded by m */
    char* buf;
    int64_t head, len, cap;
    void* waiter; /* async: task to wake on send */
    void* group;  /* async: group notified on send */
    void* task;   /* async: the unfinished task that will send the value (cancellation) */
    size_t elsz;
    void (*drop)(void*);
} dng_chan;
static dng_chan* dng_chan_new(size_t elsz, void (*drop)(void*)) {
    dng_chan* c = (dng_chan*)dng_alloc(sizeof *c);
    memset(c, 0, sizeof *c);
    dng_mutex_init(&c->m);
    dng_cond_init(&c->c);
    c->refs = 2; /* the Sender and the Receiver */
    c->senders = 1;
    c->elsz = elsz;
    c->drop = drop;
    return c;
}
static void dng_chan_send(dng_chan* c, const void* v) {
    dng_lock(&c->m);
    if (c->len == c->cap) {
        int64_t nc = c->cap ? c->cap * 2 : 8;
        char* nb = (char*)dng_realloc_n(NULL, nc, c->elsz);
        for (int64_t i = 0; i < c->len; i++)
            memcpy(nb + (size_t)i * c->elsz, c->buf + (size_t)((c->head + i) % c->cap) * c->elsz, c->elsz);
        dng_free(c->buf);
        c->buf = nb; c->head = 0; c->cap = nc;
    }
    memcpy(c->buf + (size_t)((c->head + c->len) % c->cap) * c->elsz, v, c->elsz);
    c->len++;
    void* wk = c->waiter;
    void* grp = c->group;
    c->waiter = c->group = c->task = NULL;
    dng_cond_broadcast(&c->c);
    dng_unlock(&c->m);
    if (wk) dng_wake(wk);
    if (grp) dng_group_done(grp);
}
static void dng_chan_take(dng_chan* c, void* out) {
    memcpy(out, c->buf + (size_t)c->head * c->elsz, c->elsz);
    c->head = (c->head + 1) % c->cap;
    c->len--;
}
static void dng_chan_recv(dng_chan* c, void* out) {
    dng_lock(&c->m);
    while (c->len == 0) {
        if (c->senders == 0) { dng_unlock(&c->m); dng_panic_cstr("kênh đã đóng: mọi Sender đã bị hủy"); }
        dng_cond_wait(&c->c, &c->m);
    }
    dng_chan_take(c, out);
    dng_unlock(&c->m);
}
static bool dng_chan_try_recv(dng_chan* c, void* out) {
    dng_lock(&c->m);
    bool ok = c->len > 0;
    if (ok) dng_chan_take(c, out);
    dng_unlock(&c->m);
    return ok;
}
static void dng_chan_release(dng_chan* c) {
    if (DNG_ATOMIC_ADD(&c->refs, -1) != 0) return;
    if (c->drop)
        for (int64_t i = 0; i < c->len; i++) c->drop(c->buf + (size_t)((c->head + i) % c->cap) * c->elsz);
    dng_free(c->buf);
    dng_cond_destroy(&c->c);
    dng_mutex_destroy(&c->m);
    dng_free(c);
}
static void dng_drop_tx(dng_chan** p) {
    dng_chan* c = *p;
    *p = NULL;
    if (!c) return;
    dng_lock(&c->m);
    void* wk = NULL;
    if (--c->senders == 0) { /* wake receivers: they panic */
        dng_cond_broadcast(&c->c);
        wk = c->waiter; /* an async waiter retries and reports the closed channel (dng_task_wait) */
        c->waiter = NULL;
    }
    dng_unlock(&c->m);
    if (wk) dng_wake(wk);
    dng_chan_release(c);
}
static void dng_drop_rx(dng_chan** p) {
    dng_chan* c = *p;
    *p = NULL;
    if (c) dng_chan_release(c);
}
static dng_chan* dng_clone_tx(dng_chan* const* p) {
    dng_chan* c = *p;
    if (c) { dng_lock(&c->m); c->senders++; dng_unlock(&c->m); DNG_ATOMIC_ADD(&c->refs, 1); }
    return c;
}
static dng_chan* dng_clone_rx(dng_chan* const* p) {
    if (*p) DNG_ATOMIC_ADD(&(*p)->refs, 1);
    return *p;
}
static void dng_fmt_tx(dng_sb* sb, dng_chan* const* v) { (void)v; dng_sb_lit(sb, "thread.Sender", 13); }
static void dng_fmt_rx(dng_sb* sb, dng_chan* const* v) { (void)v; dng_sb_lit(sb, "thread.Receiver", 15); }

/* ---------------------------------------------------------------- std.task (async/await, 5.5) */
/* A single-threaded executor. A future is a `dng_chan` with one value; a task is a heap closure
   (`dng_clo`) whose poll returns true when finished. `dng_chan_send` wakes the task registered by
   `dng_task_wait` (and notifies the group registered by `dng_group_add`). Timers live in a binary
   heap ordered by (deadline, creation order). `dng_io_wait` is the one place the loop blocks: the
   socket readiness of `std.net` plugs in there (poll / an IOCP with the timeout of the earliest timer). */

/* Cancellation (see `dng_task_cancel_on_panic`): a task knows the group it is a child of (`grp`, in that
   group's `children` list), the groups it owns while awaiting `task.group` (`groups`, innermost first)
   and, during its eager first poll, the task that called it (`parent`). */
typedef struct dng_task {
    dng_clo* clo;
    bool (*poll)(dng_clo*); /* per backend calling convention */
    struct dng_task* next;  /* ready queue link */
    struct dng_task* rnext; /* remote wake list link (see dng_wake) */
    bool queued;
    bool eager;             /* running its first poll, inside the caller's call stack */
    bool cancelled;         /* resumed only to unwind: `dng_task_cancelled()` */
    uint8_t mark;           /* panic path: 1 = on the chain of the panicking task, 2 = cancelled, 3 = chain, handled */
    struct dng_group* grp;
    struct dng_task *gprev, *gnext, *parent;
    struct dng_group* groups;
    dng_chan* waiting;      /* future this task is suspended on */
} dng_task;
typedef struct dng_group {
    int64_t pending;
    dng_task* waiter;
    dng_task* owner;
    struct dng_group* up;
    dng_task* children;
} dng_group;
typedef struct { int64_t at, seq; dng_chan* c; } dng_timer;

static dng_task* dng_cur_task;
static dng_task *dng_rq_head, *dng_rq_tail;
static dng_timer* dng_timers;
static int64_t dng_ntimers, dng_captimers, dng_timer_seq;
static int64_t dng_loop_now = -1; /* ms; refreshed once per event-loop turn: timers made in one turn share a base */

static int64_t dng_now_ms(void) {
#ifdef _WIN32
    LARGE_INTEGER f, n;
    QueryPerformanceFrequency(&f);
    QueryPerformanceCounter(&n);
    return (int64_t)(n.QuadPart * 1000 / f.QuadPart);
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
#endif
}
static void dng_io_wait(int64_t ms) {
    if (ms <= 0) return;
#ifdef _WIN32
    Sleep((DWORD)(ms > 0x7fffffff ? 0x7fffffff : ms));
#else
    struct timespec ts = { (time_t)(ms / 1000), (long)(ms % 1000) * 1000000L };
    nanosleep(&ts, NULL);
#endif
}
static void dng_task_wake(void* p) {
    dng_task* t = (dng_task*)p;
    if (!t || t->queued) return;
    t->queued = true;
    t->next = NULL;
    if (dng_rq_tail) dng_rq_tail->next = t; else dng_rq_head = t;
    dng_rq_tail = t;
}
/* Thread safety of the executor. All executor state (ready queue, timers, groups, `dng_cur_task`, socket
   waiters) belongs to the thread that runs `main`: only it polls tasks. `std.thread` threads can reach it
   in exactly one way: `dng_chan_send` / `dng_drop_tx` on a channel an async task waits on (`await rx.recv()`),
   which would call `dng_task_wake`. From a thread that wake goes to a mutex-protected list instead
   (`dng_wake`); the executor thread moves it into the ready queue in `dng_run_ready`, i.e. before every
   deadlock check. A thread cannot be alive while the loop idles: threads belong to a `thread.scope`, whose
   body is plain code on the executor thread and joins them all before it returns, and the loop only runs from
   `async fn main`'s suspension points. So nothing ever has to interrupt the loop's blocking wait (no
   IOCP post / self-pipe), and "nothing runnable" is never decided while a remote waker could still exist.
   Starting executor work from a thread (an `async fn` call, a sleep) is a runtime panic (`dng_exec_only`). */
static dng_mutex dng_rmx;
static bool dng_rinit;
static dng_task* dng_rhead;
static void dng_exec_only(void) {
    if (dng_in_thread) {
        dng_panic_cstr("không gọi được `async fn` / `task.sleep_ms` từ trong thread: executor chỉ chạy trên thread của `main`");
    }
}
static void dng_wake(void* p) {
    if (!dng_in_thread) { dng_task_wake(p); return; }
    dng_task* t = (dng_task*)p;
    dng_lock(&dng_rmx);
    t->rnext = dng_rhead;
    dng_rhead = t;
    dng_unlock(&dng_rmx);
}
static void dng_remote_drain(void) {
    if (!dng_rinit) return;
    dng_lock(&dng_rmx);
    dng_task* t = dng_rhead;
    dng_rhead = NULL;
    dng_unlock(&dng_rmx);
    dng_task* rev = NULL; /* the list is LIFO: restore arrival order */
    while (t) { dng_task* n = t->rnext; t->rnext = rev; rev = t; t = n; }
    while (rev) { dng_task* n = rev->rnext; rev->rnext = NULL; dng_task_wake(rev); rev = n; }
}
static void dng_group_done(void* p) {
    dng_group* g = (dng_group*)p;
    if (--g->pending == 0 && g->waiter) { dng_task_wake(g->waiter); g->waiter = NULL; }
}
static bool dng_poll_c(dng_clo* c) { return ((bool (*)(void**))c->code)(c->env); }
static void dng_group_unlink(dng_task* t) {
    if (!t->grp) return;
    if (t->gprev) t->gprev->gnext = t->gnext; else t->grp->children = t->gnext;
    if (t->gnext) t->gnext->gprev = t->gprev;
    t->grp = NULL;
}
static bool dng_task_cancelled(void) { return dng_cur_task && dng_cur_task->cancelled; }
static bool dng_task_run(dng_task* t) { /* true: finished (t is freed) */
    dng_task* prev = dng_cur_task;
    dng_cur_task = t;
    t->waiting = NULL;
    bool fin = t->poll(t->clo);
    dng_cur_task = prev;
    if (fin) { dng_group_unlink(t); dng_drop_clo(&t->clo); dng_free(t); } else t->eager = false;
    return fin;
}
/* Takes ownership of the poll closure and polls it once, right now (an async call runs eagerly
   until its first suspension). */
static void dng_task_spawn(dng_clo* c, bool (*poll)(dng_clo*)) {
    dng_exec_only();
    dng_task* t = (dng_task*)dng_alloc(sizeof *t);
    memset(t, 0, sizeof *t);
    t->clo = c;
    t->poll = poll;
    t->parent = dng_cur_task;
    if (c->envn > 0) { /* `asynclower` puts the result Sender first: the future knows its task */
        dng_chan* tx = *(dng_chan**)c->env[0];
        if (tx) tx->task = t;
    }
    if (dng_loop_now < 0) dng_loop_now = dng_now_ms();
    t->eager = true;
    dng_task_run(t); /* frees t when it finishes at once */
}
static void dng_task_wait(dng_chan* c) {
    if (!dng_rinit) { dng_mutex_init(&dng_rmx); dng_rinit = true; } /* before any thread can hold a waiter */
    dng_lock(&c->m);
    if (c->len > 0) dng_task_wake(dng_cur_task);
    else if (c->senders == 0) {
        dng_unlock(&c->m);
        dng_panic_cstr("kênh đã đóng: mọi Sender đã bị hủy");
    } else if (c->waiter && c->waiter != dng_cur_task) {
        dng_unlock(&c->m);
        dng_panic_cstr("hai task cùng đợi một kênh: mỗi kênh chỉ có một task đợi tại một thời điểm");
    } else c->waiter = dng_cur_task;
    dng_cur_task->waiting = c;
    dng_unlock(&c->m);
}
static dng_group* dng_group_new(void) {
    dng_group* g = (dng_group*)dng_alloc(sizeof *g);
    memset(g, 0, sizeof *g);
    g->owner = dng_cur_task;
    if (g->owner) { g->up = g->owner->groups; g->owner->groups = g; }
    return g;
}
static dng_chan* dng_group_add(dng_group* g, dng_chan* c) {
    dng_lock(&c->m);
    if (c->len == 0) {
        c->group = g;
        g->pending++;
        dng_task* t = (dng_task*)c->task;
        if (t && !t->grp) { /* join the group's children list */
            t->grp = g;
            t->gprev = NULL;
            t->gnext = g->children;
            if (g->children) g->children->gprev = t;
            g->children = t;
        }
    }
    dng_unlock(&c->m);
    return c;
}
static bool dng_group_wait(dng_group* g) {
    if (g->pending == 0) return true;
    g->waiter = dng_cur_task;
    return false;
}
static void dng_group_end(dng_group* g) {
    if (g->owner) {
        dng_group** pp = &g->owner->groups;
        while (*pp && *pp != g) pp = &(*pp)->up;
        if (*pp) *pp = g->up;
    }
    dng_free(g);
}
static bool dng_timer_less(const dng_timer* a, const dng_timer* b) { return a->at < b->at || (a->at == b->at && a->seq < b->seq); }
static dng_chan* dng_task_sleep(int64_t ms) {
    dng_exec_only();
    dng_chan* c = dng_chan_new(1, NULL);
    if (dng_ntimers == dng_captimers) {
        dng_captimers = dng_captimers ? dng_captimers * 2 : 64;
        dng_timers = (dng_timer*)realloc(dng_timers, (size_t)dng_captimers * sizeof(dng_timer)); /* not dng_realloc: process-lifetime state */
        if (!dng_timers) dng_panic_oom();
    }
    if (dng_loop_now < 0) dng_loop_now = dng_now_ms();
    dng_timer t = { dng_deadline(dng_loop_now, ms), dng_timer_seq++, c };
    int64_t i = dng_ntimers++;
    while (i > 0 && dng_timer_less(&t, &dng_timers[(i - 1) / 2])) { dng_timers[i] = dng_timers[(i - 1) / 2]; i = (i - 1) / 2; }
    dng_timers[i] = t;
    return c;
}
static dng_timer dng_timer_pop(void) {
    dng_timer top = dng_timers[0], last = dng_timers[--dng_ntimers];
    int64_t i = 0;
    for (;;) {
        int64_t k = 2 * i + 1;
        if (k >= dng_ntimers) break;
        if (k + 1 < dng_ntimers && dng_timer_less(&dng_timers[k + 1], &dng_timers[k])) k++;
        if (!dng_timer_less(&dng_timers[k], &last)) break;
        dng_timers[i] = dng_timers[k];
        i = k;
    }
    if (dng_ntimers > 0) dng_timers[i] = last;
    return top;
}
/* Structured cancellation, run by the panic path (after the message and backtrace are printed) when
   no handler catches the panic. A panic in a child of `task.group` cancels the group: every other
   child is resumed at its suspension point with `dng_task_cancelled()` true; the code the front end
   emits after every `await` then runs the same drops as a `return` and finishes the task, so it runs no
   user code and frees what it owns. Sub-groups of a cancelled child (and a task it awaits directly) are
   cancelled first. Then the panic is re-raised in the group's awaiter, and so on up through enclosing
   groups: the language has no way to catch a panic, so the re-raise ends the process (code 101, the
   message/location/backtrace printed are the child's). The tasks on that chain (the panicking one and
   the awaiters above it) are left as they are. A panic in `main` or a detached task cancels only the
   groups it is itself inside. */
static dng_task* dng_task_up(dng_task* y) { return y->grp ? y->grp->owner : (y->eager ? y->parent : NULL); }
static void dng_task_cancel(dng_task* c) {
    c->mark = 2;
    for (dng_group* g = c->groups; g; g = g->up)
        for (;;) {
            dng_task* d = g->children;
            while (d && d->mark) d = d->gnext;
            if (!d) break;
            dng_task_cancel(d);
        }
    if (c->waiting) { /* a task awaited directly (not through a group) goes with this one */
        dng_chan* w = c->waiting;
        c->waiting = NULL;
        dng_lock(&w->m);
        if (w->waiter == c) w->waiter = NULL;
        dng_unlock(&w->m);
        if (w->task && !((dng_task*)w->task)->mark) dng_task_cancel((dng_task*)w->task);
    }
    c->cancelled = true;
    if (!dng_task_run(c)) dng_group_unlink(c); /* did not finish: stays allocated */
}
static void dng_task_cancel_on_panic(void) {
    dng_task* x = dng_cur_task;
    if (!x || dng_in_thread) return; /* a thread panic just ends the process: `dng_cur_task` is the executor's */
    for (dng_task* y = x; y && !y->mark; y = dng_task_up(y)) y->mark = 1;
    dng_rq_head = dng_rq_tail = NULL; /* nothing but the cancelled tasks runs from here on */
    for (dng_task* y = x; y && y->mark == 1; y = dng_task_up(y)) {
        y->mark = 3;
        for (dng_group* g = y->groups; g; g = g->up)
            for (;;) {
                dng_task* d = g->children;
                while (d && d->mark) d = d->gnext;
                if (!d) break;
                dng_task_cancel(d);
            }
    }
    while (dng_ntimers > 0) { dng_timer t = dng_timer_pop(); dng_drop_tx(&t.c); } /* stale sleepers */
#ifdef DNG_ALLOC_CHECK
    fprintf(stderr, "dng: live allocations after cancel: %lld\n", (long long)dng_live_allocs);
#endif
}
#ifdef DNG_NET
static int64_t dng_nwaiters;
#ifndef _WIN32
typedef struct { int64_t fd; int ev; dng_chan* c; } dng_waiter; /* ev: 0 = readable, 1 = writable */
static dng_waiter* dng_waiters;
static int64_t dng_capwaiters;
#endif
static void dng_net_poll(int64_t wait_ms);
#endif
static void dng_run_ready(void) {
    for (;;) {
        dng_remote_drain(); /* wakes sent by threads while the executor thread was in a thread.scope */
        if (!dng_rq_head) return;
        while (dng_rq_head) {
            dng_task* t = dng_rq_head;
            dng_rq_head = t->next;
            if (!dng_rq_head) dng_rq_tail = NULL;
            t->queued = false;
            dng_task_run(t);
        }
    }
}
static bool dng_chan_has(dng_chan* c) {
    dng_lock(&c->m);
    bool r = c->len > 0;
    dng_unlock(&c->m);
    return r;
}
/* Runs ready tasks and timers until `rx` has its value; panics when nothing is left that could
   produce it. Due timers fire one at a time, in (deadline, creation) order, and the ready queue is
   drained after each (like a JS timer callback followed by its microtasks). While a timer's tasks run,
   the clock timers are based on is that timer's deadline, so the order of events does not depend on
   how late the loop woke up. */
static void dng_run_loop(dng_chan* rx) {
    for (;;) {
        dng_run_ready();
        if (dng_chan_has(rx)) return;
#ifdef DNG_NET
        int64_t nw = dng_nwaiters;
#else
        int64_t nw = 0;
#endif
        if (dng_ntimers == 0 && nw == 0) dng_panic_cstr("bế tắc: không còn task nào chạy được nhưng `main` chưa xong");
        int64_t now = dng_now_ms();
        int64_t wait = dng_ntimers > 0 ? (dng_timers[0].at > now ? dng_timers[0].at - now : 0) : -1;
#ifdef DNG_NET
        if (nw > 0) dng_net_poll(wait); /* sockets: poll with the earliest timer as timeout */
        else
#endif
        if (wait > 0) dng_io_wait(wait);
        now = dng_now_ms();
        dng_loop_now = now;
        while (dng_ntimers > 0 && dng_timers[0].at <= now) {
            dng_timer t = dng_timer_pop();
            dng_loop_now = t.at;
            uint8_t z = 0;
            dng_chan_send(t.c, &z);
            dng_drop_tx(&t.c);
            dng_run_ready();
            if (dng_chan_has(rx)) return;
        }
    }
}
#endif /* DNG_THREADS */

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

static void dng_os_random(void* buf, size_t n) {
    unsigned char* p = (unsigned char*)buf;
    bool ok = true;
#if defined(_WIN32)
#ifdef DNG_WINDOWS_H
    while (n > 0 && ok) {
        unsigned long k = n > 0x10000000u ? 0x10000000u : (unsigned long)n;
        ok = RtlGenRandom(p, k) != 0;
        p += k; n -= k;
    }
#else
    ok = false; /* unreachable: dng-cgen defines DNG_WINDOWS_H whenever std.random is used */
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
    if (!ok) dng_panic_cstr("không lấy được số ngẫu nhiên từ hệ điều hành");
}

/* Uniform u64 in [0, span] (span = max - min of the range) by rejection sampling over `next`. */
#define DNG_UNIFORM(next, span, out) do { \
    uint64_t s_ = (span), r_; \
    if (s_ == UINT64_MAX) { r_ = (next); } \
    else { uint64_t m_ = s_ + 1, lim_ = UINT64_MAX - (UINT64_MAX % m_ + 1) % m_; \
        do { r_ = (next); } while (r_ > lim_); r_ %= m_; } \
    (out) = r_; } while (0)

static uint64_t dng_os_u64(void) { uint64_t v; dng_os_random(&v, sizeof v); return v; }

/* std/random.dng `secure_bytes`: fills the (empty) list[u8] `l` with n OS-random bytes (n <= 0: stays empty). */
static void dng_random_fill(void* l, int64_t n) {
    struct { uint8_t* data; int64_t len, cap; }* b = (void*)l; /* layout of every dng list */
    if (n <= 0) return;
    b->data = (uint8_t*)dng_realloc_n(b->data, n, 1);
    b->len = b->cap = n;
    dng_os_random(b->data, (size_t)n);
}

/* std/random.dng `secure_int`: uniform in [lo, hi]. */
static int64_t dng_random_secure_int(int64_t lo, int64_t hi) {
    if (lo > hi) dng_panic_cstr("secure_int: lo > hi");
    uint64_t r;
    DNG_UNIFORM(dng_os_u64(), (uint64_t)hi - (uint64_t)lo, r);
    return (int64_t)((uint64_t)lo + r);
}

/* splitmix64 step; `state` is the Rng's whole state. */
static uint64_t dng_splitmix64(int64_t* state) {
    uint64_t z = (*(uint64_t*)state += 0x9E3779B97F4A7C15ull);
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ull;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBull;
    return z ^ (z >> 31);
}
static int64_t dng_rng_int(int64_t* state, int64_t lo, int64_t hi) {
    if (lo > hi) dng_panic_cstr("next_int: lo > hi");
    uint64_t r;
    DNG_UNIFORM(dng_splitmix64(state), (uint64_t)hi - (uint64_t)lo, r);
    return (int64_t)((uint64_t)lo + r);
}
static double dng_rng_float(int64_t* state) { return (double)(dng_splitmix64(state) >> 11) * (1.0 / 9007199254740992.0); }

/* std/crypto.dng `constant_time_eq`: no early exit; length difference folded into the result. */
static bool dng_crypto_constant_time_eq(dng_str a, dng_str b) {
    int64_t n = a.len > b.len ? a.len : b.len;
    volatile uint64_t diff = /* volatile: keep the loop branch-free at -O3 */ (uint64_t)(a.len ^ b.len);
    for (int64_t i = 0; i < n; i++) {
        unsigned char x = i < a.len ? (unsigned char)a.ptr[i] : 0;
        unsigned char y = i < b.len ? (unsigned char)b.ptr[i] : 0;
        diff |= (uint64_t)(x ^ y);
    }
    return diff == 0;
}

/* ---- str/list/math builtins (std/prelude.dng `__str_*`, std/math.dng) ---- */
#include <math.h>

/* First byte index >= from where `needle` occurs in `s`, or -1. */
static int64_t dng_sx_find(dng_str s, dng_str needle, int64_t from) {
    if (from < 0) from = 0;
    for (int64_t i = from; i + needle.len <= s.len; i++) {
        if (needle.len == 0 || memcmp(s.ptr + i, needle.ptr, (size_t)needle.len) == 0) return i;
    }
    return -1;
}

/* shortcut: simple one-to-one case mapping of Latin-1, Latin Extended-A, Greek and Cyrillic only
   (no special casing like ß -> SS); same table in rt.js `uc_case`. Extend when a real need appears. */
static uint32_t dng_uc_case(uint32_t c, bool up) {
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
static void dng_str_case(dng_str s, bool up, dng_str* out) {
    dng_sb sb = { NULL, 0, 0 };
    dng_sb_reserve(&sb, s.len);
    for (int64_t i = 0; i < s.len;) {
        int adv;
        uint32_t c = dng_utf8_decode((const unsigned char*)s.ptr + i, s.len - i, &adv);
        dng_sb_char(&sb, dng_uc_case(c, up));
        i += adv;
    }
    dng_set_owned(out, &sb);
}

/* Decimal float syntax only: [+-] (digits [. digits*] | . digits) [(e|E) [+-] digits]. */
static bool dng_str_parse_float(dng_str s, double* out) {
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
    char* buf = (char*)dng_alloc((size_t)n + 1);
    memcpy(buf, p, (size_t)n);
    buf[n] = 0;
    *out = strtod(buf, NULL);
    dng_free(buf);
    return true;
}

static double dng_math_sin(double x) { return sin(x); }
static double dng_math_cos(double x) { return cos(x); }
static double dng_math_tan(double x) { return tan(x); }
static double dng_math_atan2(double y, double x) { return atan2(y, x); }
static double dng_math_exp(double x) { return exp(x); }
static double dng_math_ln(double x) { return log(x); }
static double dng_math_log10(double x) { return log10(x); }
static double dng_math_pow(double x, double y) { return pow(x, y); }
static double dng_math_floor(double x) { return floor(x); }
static double dng_math_ceil(double x) { return ceil(x); }
static double dng_math_round(double x) { return round(x); }
/* ---- end str/list/math builtins ---- */

static void dng_rt_init(void) {
    dng_stack_guard_init();
#ifdef _WIN32
    SetConsoleOutputCP(65001);
    SetConsoleCP(65001); /* std.io stdin */
#endif
}
static int dng_rt_exit(void) {
    fflush(stdout);
#ifdef DNG_ALLOC_CHECK
    if (dng_live_allocs != 0) {
        fprintf(stderr, "dng: %lld live allocations at exit\n", (long long)dng_live_allocs);
        return 102;
    }
#endif
    return 0;
}

/* ================================================================ generated code */

/* ================================================================ std.io/os/fs/path/time */
/* std/{io,os,fs,time}.dng. Return codes of the fs functions: 0 ok, 1 not found, 2 other error (message in `err`).
   Windows: paths/args/env are UTF-8 on the Dungeon side and UTF-16 for the OS. (std.path is pure Dungeon.) */
#ifdef _WIN32
#include <io.h>
#include <direct.h>
#include <sys/types.h>
#include <sys/stat.h>
#ifndef DNG_WINDOWS_H
__declspec(dllimport) int __stdcall WideCharToMultiByte(unsigned int, unsigned long, const wchar_t*, int, char*, int, const char*, int*);
typedef union { long long QuadPart; } dng_li;
typedef struct { unsigned long dwLowDateTime, dwHighDateTime; } dng_filetime;
__declspec(dllimport) int __stdcall QueryPerformanceCounter(dng_li*);
__declspec(dllimport) int __stdcall QueryPerformanceFrequency(dng_li*);
__declspec(dllimport) void __stdcall GetSystemTimeAsFileTime(dng_filetime*);
__declspec(dllimport) void __stdcall Sleep(unsigned long);
__declspec(dllimport) wchar_t* __stdcall GetCommandLineW(void);
#else
typedef LARGE_INTEGER dng_li;
typedef FILETIME dng_filetime;
#endif
typedef wchar_t dng_pc;
typedef struct __stat64 dng_stat_t;
#define dng_stat(p, s) _wstat64((p), (s))
#define DNG_IS_DIR(m) (((m) & _S_IFMT) == _S_IFDIR)
#define DNG_IS_SEP(c) ((c) == L'/' || (c) == L'\\')
#else
#include <dirent.h>
#include <sys/types.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#ifdef __APPLE__
#include <crt_externs.h>
#endif
typedef char dng_pc;
typedef struct stat dng_stat_t;
#define dng_stat(p, s) stat((p), (s))
#define DNG_IS_DIR(m) S_ISDIR(m)
#define DNG_IS_SEP(c) ((c) == '/')
#endif

static void dng_set_owned_str(dng_str* dst, dng_str v) { dng_drop_str(dst); *dst = v; }
static dng_str dng_str_copy_n(const char* p, int64_t n) {
    dng_sb sb = { NULL, 0, 0 };
    dng_sb_lit(&sb, p, n);
    return dng_sb_finish(&sb);
}
static void dng_lstr_push(dng_list_str* l, dng_str s) {
    if (l->len == l->cap) l->data = (dng_str*)dng_grow(l->data, &l->cap, sizeof(dng_str));
    l->data[l->len++] = s;
}
#ifdef _WIN32
static dng_str dng_str_from_w(const wchar_t* w, int n) { /* UTF-16 -> owned UTF-8 str */
    dng_str r = { NULL, 0, NULL };
    int k = n > 0 ? WideCharToMultiByte(65001, 0, w, n, NULL, 0, NULL, NULL) : 0;
    if (k <= 0) return r;
    dng_sb sb = { NULL, 0, 0 };
    dng_sb_reserve(&sb, k);
    WideCharToMultiByte(65001, 0, w, n, (char*)(sb.mem + 2), k, NULL, NULL);
    sb.len = k;
    return dng_sb_finish(&sb);
}
#endif

/* NUL-terminated native copy of a path / name; NULL when it holds a NUL (or is not UTF-8 on Windows). */
static dng_pc* dng_pc_new(dng_str p) {
    if (p.len > 0 && memchr(p.ptr, 0, (size_t)p.len)) return NULL;
#ifdef _WIN32
    int n = (p.len > 0 && p.len < 0x7fffffff) ? MultiByteToWideChar(65001, 8 /* MB_ERR_INVALID_CHARS */, p.ptr, (int)p.len, NULL, 0) : 0;
    if (n <= 0) return NULL;
    wchar_t* w = (wchar_t*)dng_alloc(((size_t)n + 1) * sizeof(wchar_t));
    MultiByteToWideChar(65001, 8, p.ptr, (int)p.len, w, n);
    w[n] = 0;
    return w;
#else
    char* c = (char*)dng_alloc((size_t)p.len + 1);
    if (p.len > 0) memcpy(c, p.ptr, (size_t)p.len);
    c[p.len] = 0;
    return c;
#endif
}

static const char* dng_errno_vi(int e) {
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
static int64_t dng_fs_fail(dng_str path, int e, dng_str* err) {
    dng_sb m = { NULL, 0, 0 };
    dng_sb_str(&m, path);
    if (e != ENOENT) {
        const char* s = dng_errno_vi(e);
        dng_sb_lit(&m, ": ", 2);
        dng_sb_lit(&m, s, (int64_t)strlen(s));
    }
    dng_set_owned(err, &m);
    return e == ENOENT ? 1 : 2;
}
#define DNG_PC_OR_FAIL(pc, path, err) \
    dng_pc* pc = dng_pc_new(path); \
    if (!pc) return dng_fs_fail(path, EINVAL, err)

static int64_t dng_fs_write_text(dng_str path, dng_str text, int64_t append, dng_str* err) {
    DNG_PC_OR_FAIL(pc, path, err);
    errno = 0;
#ifdef _WIN32
    FILE* f = _wfopen(pc, append ? L"ab" : L"wb");
#else
    FILE* f = fopen(pc, append ? "ab" : "wb");
#endif
    int e0 = errno;
    dng_free(pc);
    if (!f) return dng_fs_fail(path, e0 ? e0 : EIO, err);
    errno = 0;
    bool bad = text.len > 0 && fwrite(text.ptr, 1, (size_t)text.len, f) != (size_t)text.len;
    if (fclose(f) != 0) bad = true;
    return bad ? dng_fs_fail(path, errno ? errno : EIO, err) : 0;
}
static int64_t dng_fs_exists(dng_str path) {
    dng_pc* pc = dng_pc_new(path);
    if (!pc) return 0;
    dng_stat_t st;
    int64_t r = dng_stat(pc, &st) == 0;
    dng_free(pc);
    return r;
}
static int64_t dng_fs_is_dir(dng_str path) {
    dng_pc* pc = dng_pc_new(path);
    if (!pc) return 0;
    dng_stat_t st;
    int64_t r = dng_stat(pc, &st) == 0 && DNG_IS_DIR(st.st_mode);
    dng_free(pc);
    return r;
}
static int dng_name_cmp(const void* a, const void* b) {
    const dng_str* x = (const dng_str*)a;
    const dng_str* y = (const dng_str*)b;
    int64_t n = x->len < y->len ? x->len : y->len;
    int c = n > 0 ? memcmp(x->ptr, y->ptr, (size_t)n) : 0;
    return c ? c : (x->len > y->len) - (x->len < y->len);
}
/* `out` (list[str]) must be empty; names are sorted bytewise (UTF-8 = code point order); no "." / "..". */
static int64_t dng_fs_list_dir(dng_str path, dng_list_str* out, dng_str* err) {
    DNG_PC_OR_FAIL(pc, path, err);
    dng_list_str l = { NULL, 0, 0 };
    errno = 0;
#ifdef _WIN32
    size_t n = wcslen(pc);
    wchar_t* pat = (wchar_t*)dng_alloc((n + 3) * sizeof(wchar_t));
    memcpy(pat, pc, n * sizeof(wchar_t));
    size_t k = n;
    if (n > 0 && !DNG_IS_SEP(pc[n - 1]) && pc[n - 1] != L':') pat[k++] = L'\\';
    pat[k++] = L'*';
    pat[k] = 0;
    struct _wfinddata64_t fd;
    intptr_t h = _wfindfirst64(pat, &fd);
    int e = errno;
    dng_free(pat);
    if (h == -1) {
        dng_free(pc);
        return dng_fs_fail(path, (e == ENOENT && dng_fs_exists(path)) ? ENOTDIR : (e ? e : EIO), err);
    }
    do {
        if (wcscmp(fd.name, L".") && wcscmp(fd.name, L"..")) dng_lstr_push(&l, dng_str_from_w(fd.name, (int)wcslen(fd.name)));
    } while (_wfindnext64(h, &fd) == 0);
    _findclose(h);
#else
    DIR* d = opendir(pc);
    if (!d) {
        int e = errno;
        dng_free(pc);
        return dng_fs_fail(path, e ? e : EIO, err);
    }
    struct dirent* de;
    while ((de = readdir(d)) != NULL) {
        if (strcmp(de->d_name, ".") && strcmp(de->d_name, ".."))
            dng_lstr_push(&l, dng_str_copy_n(de->d_name, (int64_t)strlen(de->d_name)));
    }
    closedir(d);
#endif
    dng_free(pc);
    if (l.len > 1) qsort(l.data, (size_t)l.len, sizeof(dng_str), dng_name_cmp);
    *out = l;
    return 0;
}
static int64_t dng_fs_create_dir_all(dng_str path, dng_str* err) {
    DNG_PC_OR_FAIL(pc, path, err);
    size_t n = 0;
    while (pc[n]) n++;
    for (size_t i = 1; i <= n; i++) {
        bool sep = i < n && DNG_IS_SEP(pc[i]);
        if (!(sep || i == n)) continue;
        if (sep && (DNG_IS_SEP(pc[i - 1])
#ifdef _WIN32
            || pc[i - 1] == L':'
#endif
            )) continue; /* "a//b", "C:\" */
        dng_pc keep = pc[i];
        pc[i] = 0;
        errno = 0;
#ifdef _WIN32
        int r = _wmkdir(pc);
#else
        int r = mkdir(pc, 0777);
#endif
        int e = errno;
        dng_stat_t st;
        bool isdir = dng_stat(pc, &st) == 0 && DNG_IS_DIR(st.st_mode);
        pc[i] = keep;
        if (r != 0 && !isdir && (i == n || e == EEXIST)) {
            dng_free(pc);
            return dng_fs_fail(path, e == EEXIST ? EEXIST : (e ? e : EIO), err);
        }
    }
    dng_free(pc);
    return 0;
}
/* A file or an EMPTY directory (never recursive). */
static int64_t dng_fs_remove(dng_str path, dng_str* err) {
    DNG_PC_OR_FAIL(pc, path, err);
    errno = 0;
    int r;
#ifdef _WIN32
    dng_stat_t st;
    r = (dng_stat(pc, &st) == 0 && DNG_IS_DIR(st.st_mode)) ? _wrmdir(pc) : _wremove(pc);
#else
    r = remove(pc);
#endif
    int e = errno;
    dng_free(pc);
    return r == 0 ? 0 : dng_fs_fail(path, e ? e : EIO, err);
}
#ifdef _WIN32
__declspec(dllimport) int __stdcall MoveFileExW(const wchar_t*, const wchar_t*, unsigned long);
__declspec(dllimport) unsigned long __stdcall GetLastError(void);
#define DNG_MoveFileExW MoveFileExW
#define DNG_GetLastError GetLastError
#endif
static int64_t dng_fs_rename(dng_str from, dng_str to, dng_str* err) {
    dng_pc* a = dng_pc_new(from);
    dng_pc* b = dng_pc_new(to);
    if (!a || !b) {
        dng_free(a);
        dng_free(b);
        return dng_fs_fail(from, EINVAL, err);
    }
#ifdef _WIN32
    /* atomic replace of an existing target; prototypes declared here because <windows.h> is optional */
    errno = 0;
    int r = DNG_MoveFileExW(a, b, 0x1 /* REPLACE_EXISTING */ | 0x8 /* WRITE_THROUGH */) ? 0 : -1;
    if (r != 0) {
        unsigned long le = DNG_GetLastError();
        errno = (le == 2 || le == 3) ? ENOENT : le == 5 ? EACCES : EIO;
    }
#else
    errno = 0;
    int r = rename(a, b);
#endif
    int e = errno;
    dng_free(a);
    dng_free(b);
    return r == 0 ? 0 : dng_fs_fail(from, e ? e : EIO, err);
}

/* std/io.dng. read_line: 1 = a line (without "\n" / "\r\n") in `out`, 0 = EOF. */
static int64_t dng_io_read_line(dng_str* out) {
    dng_sb sb = { NULL, 0, 0 };
    int c;
    bool nl = false;
    while ((c = getc(stdin)) != EOF) {
        if (c == '\n') { nl = true; break; }
        dng_sb_byte(&sb, (char)c);
    }
    if (c == EOF && sb.len == 0) { dng_free(sb.mem); return 0; }
    if (nl && sb.len > 0 && ((char*)(sb.mem + 2))[sb.len - 1] == '\r') sb.len--;
    if (sb.len > 0 && !dng_utf8_valid((const unsigned char*)(sb.mem + 2), sb.len)) {
        dng_free(sb.mem);
        dng_panic_cstr("stdin không phải UTF-8 hợp lệ");
    }
    dng_set_owned(out, &sb);
    return 1;
}
static void dng_io_read_all(dng_str* out) {
    dng_sb sb = { NULL, 0, 0 };
    char buf[65536];
    size_t n;
    while ((n = fread(buf, 1, sizeof buf, stdin)) > 0) dng_sb_lit(&sb, buf, (int64_t)n);
    if (sb.len > 0 && !dng_utf8_valid((const unsigned char*)(sb.mem + 2), sb.len)) {
        dng_free(sb.mem);
        dng_panic_cstr("stdin không phải UTF-8 hợp lệ");
    }
    dng_set_owned(out, &sb);
}
static void dng_io_write(dng_str s) { if (s.len > 0) fwrite(s.ptr, 1, (size_t)s.len, stdout); }
static void dng_io_eprint(dng_str s) {
    fflush(stdout);
    if (s.len > 0) fwrite(s.ptr, 1, (size_t)s.len, stderr);
    fputc('\n', stderr);
    fflush(stderr);
}

/* std/os.dng. args: user arguments only (without the program name); `out` (list[str]) must be empty. */
static void dng_os_args(dng_list_str* out) {
#if defined(_WIN32)
    const wchar_t* p = GetCommandLineW();
    size_t cap = p ? wcslen(p) + 1 : 1;
    wchar_t* buf = (wchar_t*)dng_alloc(cap * sizeof(wchar_t));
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
        dng_lstr_push(out, dng_str_from_w(buf, (int)n));
    }
    dng_free(buf);
#elif defined(__linux__)
    FILE* f = fopen("/proc/self/cmdline", "rb"); /* NUL-separated, program name first */
    if (!f) return;
    dng_sb sb = { NULL, 0, 0 };
    char buf[4096];
    size_t n;
    while ((n = fread(buf, 1, sizeof buf, f)) > 0) dng_sb_lit(&sb, buf, (int64_t)n);
    fclose(f);
    const char* m = sb.mem ? (const char*)(sb.mem + 2) : "";
    int64_t i = 0, idx = 0;
    while (i < sb.len) {
        int64_t j = i;
        while (j < sb.len && m[j]) j++;
        if (idx++ > 0) dng_lstr_push(out, dng_str_copy_n(m + i, j - i));
        i = j + 1;
    }
    dng_free(sb.mem);
#elif defined(__APPLE__)
    int argc = *_NSGetArgc();
    char** argv = *_NSGetArgv();
    for (int i = 1; i < argc; i++) dng_lstr_push(out, dng_str_copy_n(argv[i], (int64_t)strlen(argv[i])));
#elif defined(__wasi__)
    __wasi_size_t argc = 0, sz = 0;
    if (__wasi_args_sizes_get(&argc, &sz) != 0 || argc < 2) return;
    uint8_t** argv = (uint8_t**)dng_alloc(argc * sizeof(uint8_t*));
    uint8_t* b = (uint8_t*)dng_alloc(sz ? sz : 1);
    if (__wasi_args_get(argv, b) == 0)
        for (__wasi_size_t i = 1; i < argc; i++)
            dng_lstr_push(out, dng_str_copy_n((const char*)argv[i], (int64_t)strlen((const char*)argv[i])));
    dng_free(argv);
    dng_free(b);
#else
    (void)out;
#endif
}
/* 1 and the value in `out`, or 0 when the variable is not set. */
static int64_t dng_os_env(dng_str name, dng_str* out) {
    dng_pc* pc = dng_pc_new(name);
    if (!pc || !pc[0]) { dng_free(pc); return 0; }
    int64_t r = 0;
#ifdef _WIN32
    const wchar_t* v = _wgetenv(pc);
    if (v) { dng_set_owned_str(out, dng_str_from_w(v, (int)wcslen(v))); r = 1; }
#else
    const char* v = getenv(pc);
    if (v) { dng_set_owned_str(out, dng_str_copy_n(v, (int64_t)strlen(v))); r = 1; }
#endif
    dng_free(pc);
    return r;
}
static void dng_os_exit(int64_t code) {
    fflush(stdout);
    fflush(stderr);
    exit((int)code);
}
static void dng_os_name(dng_str* out) {
#if defined(_WIN32)
    dng_set_owned_str(out, dng_str_copy_n("windows", 7));
#elif defined(__linux__)
    dng_set_owned_str(out, dng_str_copy_n("linux", 5));
#elif defined(__APPLE__)
    dng_set_owned_str(out, dng_str_copy_n("macos", 5));
#elif defined(__wasi__)
    dng_set_owned_str(out, dng_str_copy_n("wasi", 4));
#else
    dng_set_owned_str(out, dng_str_copy_n("unknown", 7));
#endif
}
static void dng_os_arch(dng_str* out) {
#if defined(__x86_64__) || defined(_M_X64)
    dng_set_owned_str(out, dng_str_copy_n("x86_64", 6));
#elif defined(__aarch64__) || defined(_M_ARM64)
    dng_set_owned_str(out, dng_str_copy_n("aarch64", 7));
#elif defined(__riscv) && __riscv_xlen == 64
    dng_set_owned_str(out, dng_str_copy_n("riscv64", 7));
#elif defined(__wasm32__)
    dng_set_owned_str(out, dng_str_copy_n("wasm32", 6));
#else
    dng_set_owned_str(out, dng_str_copy_n("unknown", 7));
#endif
}

/* std/time.dng */
#ifdef __wasi__
static int64_t dng_wasi_ms(__wasi_clockid_t id) {
    __wasi_timestamp_t t = 0;
    if (__wasi_clock_time_get(id, 1000000, &t) != 0) return 0;
    return (int64_t)(t / 1000000ull);
}
#endif
static int64_t dng_time_now_ms(void) { /* monotonic */
#if defined(__wasi__)
    return dng_wasi_ms(__WASI_CLOCKID_MONOTONIC);
#elif defined(_WIN32)
    dng_li fq, ct;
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
static int64_t dng_time_unix_ms(void) {
#if defined(__wasi__)
    return dng_wasi_ms(__WASI_CLOCKID_REALTIME);
#elif defined(_WIN32)
    dng_filetime t; /* FILETIME: 100 ns since 1601 */
    GetSystemTimeAsFileTime(&t);
    unsigned long long ft = ((unsigned long long)t.dwHighDateTime << 32) | t.dwLowDateTime;
    return (int64_t)(ft / 10000ull) - 11644473600000ll;
#else
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
#endif
}
static void dng_time_sleep_ms(int64_t n) {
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

/* ================================================================ std.process, os.exe_path */
/* os.exe_path: absolute path of the running executable, "" when the OS cannot tell. */
#ifdef __APPLE__
#include <mach-o/dyld.h>
#endif
#if defined(_WIN32) && !defined(DNG_WINDOWS_H)
__declspec(dllimport) unsigned long __stdcall GetModuleFileNameW(void*, wchar_t*, unsigned long);
#endif
static void dng_os_exe_path(dng_str* out) {
#if defined(_WIN32)
    wchar_t* b = (wchar_t*)dng_alloc(32768 * sizeof(wchar_t));
    unsigned long n = GetModuleFileNameW(NULL, b, 32768);
    if (n > 0 && n < 32768) dng_set_owned_str(out, dng_str_from_w(b, (int)n));
    dng_free(b);
#elif defined(__linux__)
    char b[4096];
    ssize_t n = readlink("/proc/self/exe", b, sizeof b);
    if (n > 0 && (size_t)n < sizeof b) dng_set_owned_str(out, dng_str_copy_n(b, (int64_t)n));
#elif defined(__APPLE__)
    char b[4096];
    uint32_t n = sizeof b;
    if (_NSGetExecutablePath(b, &n) == 0) dng_set_owned_str(out, dng_str_copy_n(b, (int64_t)strlen(b)));
#else
    (void)out;
#endif
}

/* std/process.dng `run_raw`. `args` = every argument followed by a NUL byte (so [] and [""] differ).
   timeout_ms < 0: none. Returns 0 ok (`code`, `out`, `err` set), 1 not found, 2 permission denied,
   3 timed out (child killed), 4 other; 1/2/4 put a message in `msg`. No shell is involved; stdin is empty.
   Captured output that is not UTF-8 gets U+FFFD for each bad sequence (like Node's Buffer.toString). */
static dng_str dng_proc_text(dng_sb* raw) {
    const unsigned char* s = raw->mem ? (const unsigned char*)(raw->mem + 2) : (const unsigned char*)"";
    int64_t n = raw->len;
    if (dng_utf8_valid(s, n)) return dng_sb_finish(raw);
    dng_sb o = { NULL, 0, 0 };
    for (int64_t i = 0; i < n;) {
        unsigned c = s[i];
        if (c < 0x80) { dng_sb_byte(&o, (char)c); i++; continue; }
        int need = 0;
        unsigned lo = 0x80, hi = 0xBF;
        if (c >= 0xC2 && c <= 0xDF) need = 1;
        else if (c >= 0xE0 && c <= 0xEF) { need = 2; if (c == 0xE0) lo = 0xA0; if (c == 0xED) hi = 0x9F; }
        else if (c >= 0xF0 && c <= 0xF4) { need = 3; if (c == 0xF0) lo = 0x90; if (c == 0xF4) hi = 0x8F; }
        int64_t j = i + 1;
        int k = 0;
        while (k < need && j < n && s[j] >= lo && s[j] <= hi) { j++; k++; lo = 0x80; hi = 0xBF; }
        if (need && k == need) dng_sb_lit(&o, (const char*)s + i, j - i);
        else dng_sb_lit(&o, "\xEF\xBF\xBD", 3);
        i = need ? j : i + 1;
    }
    dng_free(raw->mem);
    return dng_sb_finish(&o);
}
static int64_t dng_proc_fail(int64_t rc, dng_str cmd, const char* why, dng_str* msg) {
    dng_sb sb = { NULL, 0, 0 };
    dng_sb_str(&sb, cmd);
    if (why) {
        dng_sb_lit(&sb, ": ", 2);
        dng_sb_lit(&sb, why, (int64_t)strlen(why));
    }
    dng_set_owned(msg, &sb);
    return rc;
}
#if defined(__wasi__)
static int64_t dng_proc_run(dng_str cmd, dng_str args, int64_t timeout_ms, int64_t* code, dng_str* out, dng_str* err, dng_str* msg) {
    (void)args; (void)timeout_ms; (void)code; (void)out; (void)err;
    return dng_proc_fail(4, cmd, "wasi không hỗ trợ chạy tiến trình con", msg);
}
#elif defined(_WIN32)
#ifndef DNG_WINDOWS_H
static int64_t dng_proc_run(dng_str cmd, dng_str args, int64_t timeout_ms, int64_t* code, dng_str* out, dng_str* err, dng_str* msg) {
    (void)args; (void)timeout_ms; (void)code; (void)out; (void)err; /* dng-cgen defines DNG_WINDOWS_H whenever std.process is used */
    return dng_proc_fail(4, cmd, "thiếu windows.h", msg);
}
#else
static bool dng_proc_ends(const wchar_t* s, size_t n, const wchar_t* ext) { /* case-insensitive suffix */
    size_t e = wcslen(ext);
    return n >= e && _wcsicmp(s + n - e, ext) == 0;
}
static bool dng_proc_isfile(const wchar_t* p) {
    unsigned long a = GetFileAttributesW(p);
    return a != 0xFFFFFFFFul && !(a & FILE_ATTRIBUTE_DIRECTORY);
}
/* Appends one argument to the command line with the MSVCRT (CommandLineToArgvW / argv) rules:
   quote when empty or holding a space, tab or `"`; backslashes are literal except before a `"`
   (doubled, plus one more to escape the quote) and at the end of a quoted argument (doubled). */
static void dng_proc_quote(wchar_t** buf, size_t* len, size_t* cap, const wchar_t* a, size_t n) {
    size_t need = n * 2 + 4;
    if (*len + need > *cap) {
        while (*len + need > *cap) *cap = *cap ? *cap * 2 : 256;
        *buf = (wchar_t*)dng_realloc(*buf, *cap * sizeof(wchar_t));
    }
    wchar_t* b = *buf;
    size_t k = *len;
    bool q = n == 0;
    for (size_t i = 0; i < n; i++) if (a[i] == L' ' || a[i] == L'\t' || a[i] == L'"') q = true;
    if (!q) { memcpy(b + k, a, n * sizeof(wchar_t)); k += n; }
    else {
        b[k++] = L'"';
        size_t bs = 0;
        for (size_t i = 0; i < n; i++) {
            if (a[i] == L'\\') { bs++; b[k++] = L'\\'; continue; }
            if (a[i] == L'"') { for (size_t j = 0; j <= bs; j++) b[k++] = L'\\'; bs = 0; b[k++] = L'"'; continue; }
            bs = 0;
            b[k++] = a[i];
        }
        for (size_t j = 0; j < bs; j++) b[k++] = L'\\';
        b[k++] = L'"';
    }
    *len = k;
}
static wchar_t* dng_proc_wide(const char* p, int64_t n, size_t* wn) { /* UTF-8 -> new wchar_t[] (may be empty) */
    int k = n > 0 ? MultiByteToWideChar(65001, 8, p, (int)n, NULL, 0) : 0;
    if (n > 0 && k <= 0) return NULL;
    wchar_t* w = (wchar_t*)dng_alloc(((size_t)k + 1) * sizeof(wchar_t));
    if (k > 0) MultiByteToWideChar(65001, 8, p, (int)n, w, k);
    w[k] = 0;
    *wn = (size_t)k;
    return w;
}
/* `cmd` -> full path of an existing program (no shell, PATH only, never the current directory), or NULL. */
static wchar_t* dng_proc_find(const wchar_t* c, size_t cn) {
    bool ext = dng_proc_ends(c, cn, L".exe") || dng_proc_ends(c, cn, L".com");
    bool path = wcspbrk(c, L"/\\:") != NULL;
    const wchar_t* penv = path ? L"" : _wgetenv(L"PATH");
    const wchar_t* d = penv ? penv : L"";
    for (;;) {
        const wchar_t* e = path ? d : wcschr(d, L';');
        size_t dl = path ? 0 : (e ? (size_t)(e - d) : wcslen(d));
        if (path || dl > 0) {
            size_t tot = dl + cn + 8;
            wchar_t* f = (wchar_t*)dng_alloc(tot * sizeof(wchar_t));
            size_t k = 0;
            if (!path) {
                memcpy(f, d, dl * sizeof(wchar_t));
                k = dl;
                if (f[k - 1] != L'\\' && f[k - 1] != L'/') f[k++] = L'\\';
                if (f[0] == L'"') { dng_free(f); goto next; } /* quoted PATH entries: skipped (rare) */
            }
            memcpy(f + k, c, cn * sizeof(wchar_t));
            k += cn;
            if (!ext) { memcpy(f + k, L".exe", 4 * sizeof(wchar_t)); k += 4; }
            f[k] = 0;
            if (dng_proc_isfile(f)) return f;
            dng_free(f);
        }
    next:
        if (path || !e) return NULL;
        d = e + 1;
    }
}
static int64_t dng_proc_run(dng_str cmd, dng_str args, int64_t timeout_ms, int64_t* code, dng_str* out, dng_str* err, dng_str* msg) {
    size_t cn = 0;
    wchar_t* c = (cmd.len > 0 && !memchr(cmd.ptr, 0, (size_t)cmd.len)) ? dng_proc_wide(cmd.ptr, cmd.len, &cn) : NULL;
    if (!c) return dng_proc_fail(4, cmd, "tên lệnh rỗng hoặc không hợp lệ", msg);
    /* .bat/.cmd would make CreateProcess start cmd.exe (a shell parses the arguments): refused, also
       with trailing dots/spaces that Windows strips from file names. */
    if (dng_proc_ends(c, cn, L".bat") || dng_proc_ends(c, cn, L".cmd") || c[cn - 1] == L'.' || c[cn - 1] == L' ') {
        dng_free(c);
        return dng_proc_fail(4, cmd, "không chạy .bat/.cmd (sẽ qua cmd.exe); gọi trực tiếp chương trình .exe", msg);
    }
    wchar_t* exe = dng_proc_find(c, cn);
    dng_free(c);
    if (!exe) return dng_proc_fail(1, cmd, NULL, msg);
    size_t el = wcslen(exe);
    if (dng_proc_ends(exe, el, L".bat") || dng_proc_ends(exe, el, L".cmd")) {
        dng_free(exe);
        return dng_proc_fail(4, cmd, "không chạy .bat/.cmd (sẽ qua cmd.exe); gọi trực tiếp chương trình .exe", msg);
    }
    wchar_t* line = NULL;
    size_t ll = 0, lc = 0;
    dng_proc_quote(&line, &ll, &lc, exe, el);
    for (int64_t i = 0; i < args.len;) {
        int64_t j = i;
        while (args.ptr[j]) j++;
        size_t wn;
        wchar_t* w = dng_proc_wide(args.ptr + i, j - i, &wn);
        if (!w) { dng_free(line); dng_free(exe); return dng_proc_fail(4, cmd, "tham số không phải UTF-8 hợp lệ", msg); }
        if (ll + 1 >= lc) { lc = lc ? lc * 2 : 256; line = (wchar_t*)dng_realloc(line, lc * sizeof(wchar_t)); }
        line[ll++] = L' ';
        dng_proc_quote(&line, &ll, &lc, w, wn);
        dng_free(w);
        i = j + 1;
    }
    line[ll] = 0; /* dng_proc_quote reserves room for the terminator via the +4 slack */
    SECURITY_ATTRIBUTES sa;
    memset(&sa, 0, sizeof sa);
    sa.nLength = sizeof sa;
    sa.bInheritHandle = TRUE;
    HANDLE in = CreateFileW(L"NUL", GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, &sa, OPEN_EXISTING, 0, NULL);
    HANDLE rd[2] = { NULL, NULL }, wr[2] = { NULL, NULL };
    bool ok = in != INVALID_HANDLE_VALUE && CreatePipe(&rd[0], &wr[0], &sa, 0) && CreatePipe(&rd[1], &wr[1], &sa, 0);
    if (ok) { SetHandleInformation(rd[0], HANDLE_FLAG_INHERIT, 0); SetHandleInformation(rd[1], HANDLE_FLAG_INHERIT, 0); }
    STARTUPINFOW si;
    PROCESS_INFORMATION pi;
    memset(&si, 0, sizeof si);
    memset(&pi, 0, sizeof pi);
    si.cb = sizeof si;
    si.dwFlags = STARTF_USESTDHANDLES;
    si.hStdInput = in;
    si.hStdOutput = wr[0];
    si.hStdError = wr[1];
    /* shortcut: bInheritHandles also passes any other inheritable handle of this process; use
       PROC_THREAD_ATTRIBUTE_HANDLE_LIST if another thread starts children concurrently */
    BOOL created = ok && CreateProcessW(exe, line, NULL, NULL, TRUE, 0, NULL, NULL, &si, &pi);
    unsigned long le = GetLastError();
    HANDLE all[5] = { in, wr[0], wr[1], NULL, NULL };
    for (int i = 0; i < 3; i++) if (all[i] && all[i] != INVALID_HANDLE_VALUE) CloseHandle(all[i]);
    dng_free(line);
    dng_free(exe);
    if (!created) {
        for (int i = 0; i < 2; i++) if (rd[i]) CloseHandle(rd[i]);
        if (!ok) return dng_proc_fail(4, cmd, "không tạo được pipe", msg);
        if (le == ERROR_FILE_NOT_FOUND || le == ERROR_PATH_NOT_FOUND) return dng_proc_fail(1, cmd, NULL, msg);
        if (le == ERROR_ACCESS_DENIED) return dng_proc_fail(2, cmd, "không có quyền thực thi", msg);
        char why[64];
        snprintf(why, sizeof why, "không chạy được (mã lỗi %lu)", le);
        return dng_proc_fail(4, cmd, why, msg);
    }
    CloseHandle(pi.hThread);
    dng_sb bufs[2] = { { NULL, 0, 0 }, { NULL, 0, 0 } };
    int64_t deadline = timeout_ms >= 0 ? dng_deadline(dng_time_now_ms(), timeout_ms) : 0;
    bool timed = false;
    char chunk[65536];
    for (;;) {
        bool exited = WaitForSingleObject(pi.hProcess, 0) == WAIT_OBJECT_0, got = false;
        for (int i = 0; i < 2; i++) {
            if (!rd[i]) continue;
            unsigned long avail = 0, n = 0;
            if (!PeekNamedPipe(rd[i], NULL, 0, NULL, &avail, NULL)) { CloseHandle(rd[i]); rd[i] = NULL; continue; }
            if (avail && ReadFile(rd[i], chunk, avail < sizeof chunk ? avail : (unsigned long)sizeof chunk, &n, NULL) && n) {
                dng_sb_lit(&bufs[i], chunk, (int64_t)n);
                got = true;
            }
        }
        if (!rd[0] && !rd[1]) break;
        if (exited && !got) break;
        if (timeout_ms >= 0 && dng_time_now_ms() >= deadline) { timed = true; break; }
        if (!got) Sleep(1);
    }
    for (int i = 0; i < 2; i++) if (rd[i]) CloseHandle(rd[i]);
    if (!timed) {
        int64_t left = timeout_ms >= 0 ? deadline - dng_time_now_ms() : -1;
        if (timeout_ms >= 0 && left < 0) left = 0;
        if (WaitForSingleObject(pi.hProcess, left < 0 ? INFINITE : (unsigned long)(left > 0xfffffffeLL ? 0xfffffffeLL : left)) != WAIT_OBJECT_0) timed = true;
    }
    if (timed) {
        TerminateProcess(pi.hProcess, 1);
        WaitForSingleObject(pi.hProcess, INFINITE);
    }
    unsigned long ec = 0;
    GetExitCodeProcess(pi.hProcess, &ec);
    CloseHandle(pi.hProcess);
    if (timed) {
        dng_free(bufs[0].mem);
        dng_free(bufs[1].mem);
        return dng_proc_fail(3, cmd, NULL, msg);
    }
    *code = (int64_t)ec;
    dng_set_owned_str(out, dng_proc_text(&bufs[0]));
    dng_set_owned_str(err, dng_proc_text(&bufs[1]));
    return 0;
}
#endif
#else
#include <spawn.h>
#include <poll.h>
#include <fcntl.h>
#include <signal.h>
#include <sys/wait.h>
#ifdef __APPLE__
#define DNG_ENVIRON (*_NSGetEnviron())
#else
extern char** environ;
#define DNG_ENVIRON environ
#endif
static int64_t dng_proc_run(dng_str cmd, dng_str args, int64_t timeout_ms, int64_t* code, dng_str* out, dng_str* err, dng_str* msg) {
    if (cmd.len == 0 || memchr(cmd.ptr, 0, (size_t)cmd.len)) return dng_proc_fail(4, cmd, "tên lệnh rỗng hoặc không hợp lệ", msg);
    char* c = (char*)dng_pc_new(cmd);
    int64_t argc = 0;
    for (int64_t i = 0; i < args.len; i++) if (!args.ptr[i]) argc++;
    char** argv = (char**)dng_alloc((size_t)(argc + 2) * sizeof(char*));
    argv[0] = c;
    for (int64_t i = 0, k = 1; i < args.len; k++) { /* each argument already ends in its own NUL */
        argv[k] = (char*)args.ptr + i;
        i += (int64_t)strlen(args.ptr + i) + 1;
    }
    argv[argc + 1] = NULL;
    int po[2], pe[2];
    if (pipe(po) != 0) { dng_free(c); dng_free(argv); return dng_proc_fail(4, cmd, "không tạo được pipe", msg); }
    if (pipe(pe) != 0) {
        close(po[0]); close(po[1]); dng_free(c); dng_free(argv);
        return dng_proc_fail(4, cmd, "không tạo được pipe", msg);
    }
    int all[4] = { po[0], po[1], pe[0], pe[1] };
    for (int i = 0; i < 4; i++) fcntl(all[i], F_SETFD, FD_CLOEXEC);
    posix_spawn_file_actions_t fa;
    posix_spawn_file_actions_init(&fa);
    posix_spawn_file_actions_addopen(&fa, 0, "/dev/null", O_RDONLY, 0);
    posix_spawn_file_actions_adddup2(&fa, po[1], 1);
    posix_spawn_file_actions_adddup2(&fa, pe[1], 2);
    fflush(stdout);
    pid_t pid = 0;
    int rc = posix_spawnp(&pid, c, &fa, NULL, argv, DNG_ENVIRON);
    posix_spawn_file_actions_destroy(&fa);
    close(po[1]);
    close(pe[1]);
    dng_free(c);
    dng_free(argv);
    if (rc != 0) {
        close(po[0]);
        close(pe[0]);
        if (rc == ENOENT || rc == ENOTDIR) return dng_proc_fail(1, cmd, NULL, msg);
        if (rc == EACCES || rc == EPERM) return dng_proc_fail(2, cmd, "không có quyền thực thi", msg);
        return dng_proc_fail(4, cmd, strerror(rc), msg);
    }
    dng_sb bufs[2] = { { NULL, 0, 0 }, { NULL, 0, 0 } };
    int fds[2] = { po[0], pe[0] };
    int64_t deadline = timeout_ms >= 0 ? dng_deadline(dng_time_now_ms(), timeout_ms) : 0;
    bool timed = false;
    char chunk[65536];
    while (fds[0] >= 0 || fds[1] >= 0) {
        int wait = -1;
        if (timeout_ms >= 0) {
            int64_t left = deadline - dng_time_now_ms();
            if (left <= 0) { timed = true; break; }
            wait = left > 1000000 ? 1000000 : (int)left;
        }
        struct pollfd p[2] = { { fds[0], POLLIN, 0 }, { fds[1], POLLIN, 0 } };
        if (poll(p, 2, wait) < 0) { if (errno == EINTR) continue; break; }
        for (int i = 0; i < 2; i++) {
            if (fds[i] < 0 || !p[i].revents) continue;
            ssize_t n = read(fds[i], chunk, sizeof chunk);
            if (n > 0) dng_sb_lit(&bufs[i], chunk, (int64_t)n);
            else if (n == 0 || (errno != EINTR && errno != EAGAIN)) { close(fds[i]); fds[i] = -1; }
        }
    }
    for (int i = 0; i < 2; i++) if (fds[i] >= 0) close(fds[i]);
    int st = 0;
    if (!timed) { /* both pipes closed: the child may still run (it closed its stdout/stderr) */
        for (;;) {
            pid_t w = waitpid(pid, &st, timeout_ms >= 0 ? WNOHANG : 0);
            if (w == pid) break;
            if (w < 0 && errno != EINTR) break;
            if (w == 0) {
                if (dng_time_now_ms() >= deadline) { timed = true; break; }
                struct timespec ts = { 0, 1000000L };
                nanosleep(&ts, NULL);
            }
        }
    }
    if (timed) {
        kill(pid, SIGKILL);
        while (waitpid(pid, &st, 0) < 0 && errno == EINTR) {}
        dng_free(bufs[0].mem);
        dng_free(bufs[1].mem);
        return dng_proc_fail(3, cmd, NULL, msg);
    }
    *code = WIFEXITED(st) ? WEXITSTATUS(st) : (WIFSIGNALED(st) ? 128 + WTERMSIG(st) : 1);
    dng_set_owned_str(out, dng_proc_text(&bufs[0]));
    dng_set_owned_str(err, dng_proc_text(&bufs[1]));
    return 0;
}
#endif

/* ---------------------------------------------------------------- std.net (TCP, non-blocking, DNG_NET) */
/* Every socket is non-blocking. The Dungeon side (std/net.dng) loops: try the operation, and on
   "not ready" (10) await `dng_net_wait(fd, ev)`, a future the event loop completes when `poll` /
   an AFD poll on an IOCP (Windows) reports the fd ready (see dng_run_loop). Error kinds (return codes): 1 refused, 2 address in use,
   3 closed / reset, 4 timed out, 5 other (message in `msg`), 10 not ready. Sockets are plain OS handles:
   using one after `close` is the caller's bug (a recycled number could then hit another socket). */
#ifdef DNG_NET
#if defined(__wasm__)
static int64_t dng_net_fail_str(dng_str* msg, const char* t) { dng_set_owned_str(msg, dng_str_copy_n(t, (int64_t)strlen(t))); return 5; }
static void dng_net_poll(int64_t wait_ms) { (void)wait_ms; }
static int64_t dng_net_listen(dng_str a, int64_t* fd, dng_str* msg) { (void)a; (void)fd; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static void dng_net_local_addr(int64_t fd, dng_str* out) { (void)fd; (void)out; }
static int64_t dng_net_accept(int64_t fd, int64_t* o, dng_str* msg) { (void)fd; (void)o; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dng_net_connect(dng_str a, int64_t* fd, dng_str* msg) { (void)a; (void)fd; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dng_net_connect_done(int64_t fd, dng_str* msg) { (void)fd; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dng_net_read(int64_t fd, int64_t max, dng_str* o, dng_str* msg) { (void)fd; (void)max; (void)o; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dng_net_write(int64_t fd, dng_str d, int64_t off, int64_t* n, dng_str* msg) { (void)fd; (void)d; (void)off; (void)n; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static void dng_net_close(int64_t fd) { (void)fd; }
static dng_chan* dng_net_wait(int64_t fd, int64_t ev) {
    (void)fd; (void)ev;
    dng_chan* c = dng_chan_new(8, NULL);
    dng_chan* tx = c;
    int64_t z = 0;
    dng_chan_send(c, &z);
    dng_drop_tx(&tx);
    return c;
}
#else
#ifdef _WIN32
typedef SOCKET dng_sock;
#define DNG_BADSOCK INVALID_SOCKET
#define dng_sock_close closesocket
#define DNG_SEND_FLAGS 0
#else
#include <sys/socket.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <netdb.h>
#include <poll.h>
#include <fcntl.h>
#include <unistd.h>
typedef int dng_sock;
#define DNG_BADSOCK (-1)
#define dng_sock_close close
#ifdef MSG_NOSIGNAL
#define DNG_SEND_FLAGS MSG_NOSIGNAL
#else
#define DNG_SEND_FLAGS 0 /* macOS: SO_NOSIGPIPE is set on every socket instead */
#endif
#endif
static bool dng_net_up;
#ifdef _WIN32
/* Readiness on Windows: one-shot AFD polls (IOCTL_AFD_POLL on the socket's base handle, the mechanism of
   libuv / mio / wepoll) whose completions land on one IOCP. A waiter is a heap record; its completion
   packet carries it back, so a loop turn costs O(events), not O(registered sockets). Closing a socket
   completes its polls (LOCAL_CLOSE / cancelled), which wakes the waiting tasks. */
typedef LONG (__stdcall *dng_afd_ioctl_fn)(HANDLE, HANDLE, void*, void*, void*, ULONG, void*, ULONG, void*, ULONG);
typedef struct { HANDLE h; ULONG events; LONG status; } dng_afd_h;
typedef struct { LARGE_INTEGER timeout; ULONG n; ULONG exclusive; dng_afd_h h[1]; } dng_afd_info;
typedef struct { OVERLAPPED ov; dng_afd_info info; dng_afd_info out; struct { LONG_PTR a, b; } iosb; dng_chan* c; } dng_afd_wait;
static HANDLE dng_iocp;
static dng_afd_ioctl_fn dng_afd_ioctl;
#define DNG_AFD_READ (0x1 | 0x8 | 0x10 | 0x20 | 0x80 | 0x100)  /* receive|disconnect|abort|local close|accept|connect fail */
#define DNG_AFD_WRITE (0x4 | 0x8 | 0x10 | 0x20 | 0x100)        /* send|disconnect|abort|local close|connect fail */
#endif
static void dng_net_init(void) {
    if (dng_net_up) return;
    dng_net_up = true;
#ifdef _WIN32
    WSADATA d;
    WSAStartup(MAKEWORD(2, 2), &d);
    dng_iocp = CreateIoCompletionPort(INVALID_HANDLE_VALUE, NULL, 0, 1);
    dng_afd_ioctl = (dng_afd_ioctl_fn)(void*)GetProcAddress(GetModuleHandleA("ntdll.dll"), "NtDeviceIoControlFile");
    if (!dng_iocp || !dng_afd_ioctl) { fputs("std.net: không khởi tạo được IOCP\n", stderr); exit(1); }
#endif
}
#ifdef _WIN32
static HANDLE dng_net_base(dng_sock s) {
    HANDLE b = (HANDLE)s;
    DWORD n = 0;
    WSAIoctl(s, 0x48000022 /* SIO_BASE_HANDLE */, NULL, 0, &b, sizeof b, &n, NULL, NULL);
    return b;
}
#endif
static int dng_net_errno(void) {
#ifdef _WIN32
    return WSAGetLastError();
#else
    return errno;
#endif
}
static bool dng_net_again(int e) {
#ifdef _WIN32
    return e == WSAEWOULDBLOCK || e == WSAEINPROGRESS || e == WSAEINTR;
#else
    return e == EAGAIN || e == EWOULDBLOCK || e == EINPROGRESS || e == EINTR;
#endif
}
static void dng_net_text(dng_str* msg, const char* t) { dng_set_owned_str(msg, dng_str_copy_n(t, (int64_t)strlen(t))); }
/* OS error -> error kind (see above); kind 5 carries the system's text */
static int64_t dng_net_fail(int e, dng_str* msg) {
#ifdef _WIN32
    switch (e) {
    case WSAECONNREFUSED: return 1;
    case WSAEADDRINUSE: return 2;
    case WSAECONNRESET: case WSAECONNABORTED: case WSAENOTSOCK: case WSAENOTCONN: case WSAESHUTDOWN: return 3;
    case WSAETIMEDOUT: return 4;
    }
    char b[64];
    snprintf(b, sizeof b, "mã lỗi hệ thống %d", e);
    dng_net_text(msg, b);
#else
    switch (e) {
    case ECONNREFUSED: return 1;
    case EADDRINUSE: return 2;
    case ECONNRESET: case ECONNABORTED: case EPIPE: case EBADF: case ENOTSOCK: case ENOTCONN: return 3;
    case ETIMEDOUT: return 4;
    }
    dng_net_text(msg, strerror(e));
#endif
    return 5;
}
/* 0, or an error code: a socket not attached to the IOCP would never get its poll completion (a hang) */
static int dng_net_prep(dng_sock s) {
#ifdef _WIN32
    u_long m = 1;
    ioctlsocket(s, FIONBIO, &m);
    if (!CreateIoCompletionPort(dng_net_base(s), dng_iocp, 0, 0)) return (int)GetLastError();
#else
    fcntl(s, F_SETFL, fcntl(s, F_GETFL, 0) | O_NONBLOCK);
    fcntl(s, F_SETFD, FD_CLOEXEC);
#ifdef SO_NOSIGPIPE
    int one = 1;
    setsockopt(s, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof one);
#endif
#endif
    return 0;
}
static void dng_net_nodelay(dng_sock s) {
    int one = 1;
    setsockopt(s, IPPROTO_TCP, TCP_NODELAY, (const char*)&one, sizeof one);
}
/* "host:port" / "[v6]:port" (host may be empty when listening) -> addrinfo list; 0 ok, else error kind */
static int64_t dng_net_resolve(dng_str addr, bool passive, struct addrinfo** res, dng_str* msg) {
    int64_t colon = -1;
    for (int64_t i = 0; i < addr.len; i++) if (addr.ptr[i] == ':') colon = i;
    if (colon < 0 || memchr(addr.ptr, 0, (size_t)addr.len)) { dng_net_text(msg, "địa chỉ phải có dạng host:cổng"); return 5; }
    char* host = (char*)dng_alloc((size_t)addr.len + 1);
    memcpy(host, addr.ptr, (size_t)colon);
    host[colon] = 0;
    char* port = host + colon + 1;
    memcpy(port, addr.ptr + colon + 1, (size_t)(addr.len - colon - 1));
    port[addr.len - colon - 1] = 0;
    char* h = host;
    size_t hl = strlen(h);
    if (hl >= 2 && h[0] == '[' && h[hl - 1] == ']') { h[hl - 1] = 0; h++; }
    struct addrinfo hints;
    memset(&hints, 0, sizeof hints);
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_STREAM;
    if (passive) hints.ai_flags = AI_PASSIVE;
    int rc = getaddrinfo(*h ? h : NULL, port, &hints, res); /* shortcut: names resolve synchronously (blocks); async DNS is future work */
    dng_free(host);
    if (rc != 0) { dng_net_text(msg, "không phân giải được địa chỉ"); return 5; }
    return 0;
}
#ifdef _WIN32
static void dng_net_poll(int64_t wait_ms) {
    OVERLAPPED_ENTRY e[64];
    ULONG got = 0;
    DWORD t = wait_ms < 0 ? INFINITE : (DWORD)(wait_ms > 0x7ffffff0 ? 0x7ffffff0 : wait_ms);
    if (!GetQueuedCompletionStatusEx(dng_iocp, e, 64, &got, t, FALSE)) return; /* timeout: the loop turns again */
    for (ULONG i = 0; i < got; i++) { /* any event (even error/hangup) lets the task retry its call */
        dng_afd_wait* w = (dng_afd_wait*)e[i].lpOverlapped;
        int64_t z = 0;
        dng_chan_send(w->c, &z);
        dng_drop_tx(&w->c);
        free(w);
        dng_nwaiters--;
    }
}
static dng_chan* dng_net_wait(int64_t fd, int64_t ev) {
    dng_chan* c = dng_chan_new(8, NULL);
    dng_chan* tx = c;
    dng_afd_wait* w = fd < 0 ? NULL : (dng_afd_wait*)calloc(1, sizeof *w);
    if (w) {
        w->c = tx;
        w->info.timeout.QuadPart = INT64_MAX;
        w->info.n = 1;
        w->info.h[0].h = dng_net_base((dng_sock)fd);
        w->info.h[0].events = ev ? DNG_AFD_WRITE : DNG_AFD_READ;
        LONG st = dng_afd_ioctl(w->info.h[0].h, NULL, NULL, &w->ov, &w->iosb, 0x00012024 /* IOCTL_AFD_POLL */,
                                &w->info, (ULONG)sizeof w->info, &w->info, (ULONG)sizeof w->info);
        if (st == 0 || st == 0x103 /* PENDING */) { dng_nwaiters++; return c; } /* a packet follows either way */
        free(w); /* the call failed (e.g. a bad handle): wake now, the task's retry reports the error */
    }
    int64_t z = 0;
    dng_chan_send(c, &z);
    dng_drop_tx(&tx);
    return c;
}
#else
static struct pollfd* dng_pfds;
static int64_t dng_cappfds;
static void dng_net_poll(int64_t wait_ms) {
    if (dng_cappfds < dng_nwaiters) {
        dng_cappfds = dng_nwaiters * 2;
        dng_pfds = (struct pollfd*)realloc(dng_pfds, (size_t)dng_cappfds * sizeof(struct pollfd)); /* process-lifetime state */
        if (!dng_pfds) dng_panic_oom();
    }
    for (int64_t i = 0; i < dng_nwaiters; i++) {
        dng_pfds[i].fd = (dng_sock)dng_waiters[i].fd;
        dng_pfds[i].events = dng_waiters[i].ev ? POLLOUT : POLLIN;
        dng_pfds[i].revents = 0;
    }
    int t = wait_ms < 0 ? -1 : (wait_ms > 0x7fffffff ? 0x7fffffff : (int)wait_ms);
    if (poll(dng_pfds, (nfds_t)dng_nwaiters, t) <= 0) return; /* timeout, EINTR or error: the loop turns again */
    int64_t k = 0; /* wake in registration order; any event (even error/hangup) lets the task retry its call */
    for (int64_t i = 0; i < dng_nwaiters; i++) {
        if (dng_pfds[i].revents) {
            int64_t z = 0;
            dng_chan_send(dng_waiters[i].c, &z);
            dng_drop_tx(&dng_waiters[i].c);
        } else dng_waiters[k++] = dng_waiters[i];
    }
    dng_nwaiters = k;
}
static dng_chan* dng_net_wait(int64_t fd, int64_t ev) {
    dng_chan* c = dng_chan_new(8, NULL);
    dng_chan* tx = c;
    if (fd < 0) { int64_t z = 0; dng_chan_send(c, &z); dng_drop_tx(&tx); return c; }
    if (dng_nwaiters == dng_capwaiters) {
        dng_capwaiters = dng_capwaiters ? dng_capwaiters * 2 : 64;
        dng_waiters = (dng_waiter*)realloc(dng_waiters, (size_t)dng_capwaiters * sizeof(dng_waiter)); /* process-lifetime state */
        if (!dng_waiters) dng_panic_oom();
    }
    dng_waiter w = { fd, ev ? 1 : 0, tx };
    dng_waiters[dng_nwaiters++] = w;
    return c;
}
#endif
static int64_t dng_net_listen(dng_str addr, int64_t* fd, dng_str* msg) {
    dng_net_init();
    struct addrinfo* ai = NULL;
    int64_t rc = dng_net_resolve(addr, true, &ai, msg);
    if (rc) return rc;
    dng_sock s = DNG_BADSOCK;
    int err = 0;
    for (struct addrinfo* p = ai; p; p = p->ai_next) {
        s = socket(p->ai_family, p->ai_socktype, p->ai_protocol);
        if (s == DNG_BADSOCK) { err = dng_net_errno(); continue; }
#ifndef _WIN32
        int one = 1;
        setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
#endif
        if (bind(s, p->ai_addr, (int)p->ai_addrlen) == 0 && listen(s, SOMAXCONN) == 0) break;
        err = dng_net_errno();
        dng_sock_close(s);
        s = DNG_BADSOCK;
    }
    freeaddrinfo(ai);
    if (s == DNG_BADSOCK) return dng_net_fail(err, msg);
    int pe = dng_net_prep(s);
    if (pe) { dng_sock_close(s); return dng_net_fail(pe, msg); }
    *fd = (int64_t)s;
    return 0;
}
static void dng_net_local_addr(int64_t fd, dng_str* out) {
    struct sockaddr_storage ss;
    socklen_t n = (socklen_t)sizeof ss;
    if (getsockname((dng_sock)fd, (struct sockaddr*)&ss, &n) != 0) return;
    char h[256], sv[32];
    if (getnameinfo((struct sockaddr*)&ss, n, h, sizeof h, sv, sizeof sv, NI_NUMERICHOST | NI_NUMERICSERV) != 0) return;
    char b[320];
    snprintf(b, sizeof b, ss.ss_family == AF_INET6 ? "[%s]:%s" : "%s:%s", h, sv);
    dng_net_text(out, b);
}
static int64_t dng_net_accept(int64_t fd, int64_t* out, dng_str* msg) {
    dng_sock s = accept((dng_sock)fd, NULL, NULL);
    if (s == DNG_BADSOCK) {
        int e = dng_net_errno();
#ifdef _WIN32
        if (dng_net_again(e) || e == WSAECONNRESET) return 10;
#else
        if (dng_net_again(e) || e == ECONNABORTED) return 10;
#endif
        return dng_net_fail(e, msg);
    }
    int pe = dng_net_prep(s);
    if (pe) { dng_sock_close(s); return dng_net_fail(pe, msg); }
    dng_net_nodelay(s);
    *out = (int64_t)s;
    return 0;
}
static int64_t dng_net_connect(dng_str addr, int64_t* fd, dng_str* msg) {
    dng_net_init();
    struct addrinfo* ai = NULL;
    int64_t rc = dng_net_resolve(addr, false, &ai, msg);
    if (rc) return rc;
    int err = 0;
    int64_t res = -1;
    for (struct addrinfo* p = ai; p; p = p->ai_next) {
        dng_sock s = socket(p->ai_family, p->ai_socktype, p->ai_protocol);
        if (s == DNG_BADSOCK) { err = dng_net_errno(); continue; }
        int pe = dng_net_prep(s);
        if (pe) { err = pe; dng_sock_close(s); continue; }
        dng_net_nodelay(s);
        if (connect(s, p->ai_addr, (int)p->ai_addrlen) == 0) { *fd = (int64_t)s; res = 0; break; }
        err = dng_net_errno();
        if (dng_net_again(err)) { *fd = (int64_t)s; res = 10; break; } /* shortcut: only the first address is tried once the connect is in flight */
        dng_sock_close(s);
    }
    freeaddrinfo(ai);
    return res >= 0 ? res : dng_net_fail(err, msg);
}
static int64_t dng_net_connect_done(int64_t fd, dng_str* msg) {
    int e = 0;
    socklen_t n = (socklen_t)sizeof e;
    if (getsockopt((dng_sock)fd, SOL_SOCKET, SO_ERROR, (char*)&e, &n) != 0) e = dng_net_errno();
    return e == 0 ? 0 : dng_net_fail(e, msg);
}
static int64_t dng_net_read(int64_t fd, int64_t max, dng_str* out, dng_str* msg) {
    char buf[65536];
    if (max < 1) max = 1;
    if (max > (int64_t)sizeof buf) max = (int64_t)sizeof buf;
    int64_t n = (int64_t)recv((dng_sock)fd, buf, (int)max, MSG_PEEK);
    if (n < 0) {
        int e = dng_net_errno();
        return dng_net_again(e) ? 10 : dng_net_fail(e, msg);
    }
    int64_t k = n; /* consume only whole characters: an incomplete UTF-8 tail stays in the socket for the next read */
    for (int64_t j = 1; j <= 3 && j <= n; j++) {
        unsigned char b = (unsigned char)buf[n - j];
        if ((b & 0xC0) == 0x80) continue;
        int need = b >= 0xF0 ? 4 : b >= 0xE0 ? 3 : b >= 0xC0 ? 2 : 1;
        if (need > j && n - j > 0) k = n - j; /* all-incomplete data is consumed (nothing more to wait for here) */
        break;
    }
    if (k > 0 && recv((dng_sock)fd, buf, (int)k, 0) != k) return dng_net_fail(dng_net_errno(), msg);
    n = k;
    dng_sb sb = { NULL, 0, 0 };
    dng_sb_lit(&sb, buf, n);
    dng_set_owned_str(out, dng_proc_text(&sb)); /* bad UTF-8 -> U+FFFD, like std.process output */
    return 0;
}
static int64_t dng_net_write(int64_t fd, dng_str data, int64_t off, int64_t* n, dng_str* msg) {
    int64_t left = data.len - off;
    if (left > 1 << 20) left = 1 << 20;
    int64_t w = (int64_t)send((dng_sock)fd, data.ptr + off, (int)left, DNG_SEND_FLAGS);
    if (w < 0) {
        int e = dng_net_errno();
        return dng_net_again(e) ? 10 : dng_net_fail(e, msg);
    }
    *n = w;
    return 0;
}
static void dng_net_close(int64_t fd) {
    if (fd < 0) return;
#ifndef _WIN32
    int64_t k = 0; /* tasks waiting on this fd wake up and see the error on retry */
    for (int64_t i = 0; i < dng_nwaiters; i++) {
        if (dng_waiters[i].fd == fd) {
            int64_t z = 0;
            dng_chan_send(dng_waiters[i].c, &z);
            dng_drop_tx(&dng_waiters[i].c);
        } else dng_waiters[k++] = dng_waiters[i];
    }
    dng_nwaiters = k;
#endif
    dng_sock_close((dng_sock)fd); /* Windows: pending polls complete on their own (LOCAL_CLOSE) */
}
#endif
#endif

/* types */
typedef struct dng_t0_Option_int_ dng_t0_Option_int_;
typedef struct dng_t1_Option_float_ dng_t1_Option_float_;
typedef struct dng_t2_Result_net_Stream__net_Error_ dng_t2_Result_net_Stream__net_Error_;
typedef struct dng_t3_net_Stream dng_t3_net_Stream;
typedef struct dng_t4_net_Error dng_t4_net_Error;
typedef struct dng_t5_Result_net_Listener__net_Error_ dng_t5_Result_net_Listener__net_Error_;
typedef struct dng_t6_net_Listener dng_t6_net_Listener;
typedef struct dng_t7_Result_str__net_Error_ dng_t7_Result_str__net_Error_;
typedef struct dng_t8_Result_int__net_Error_ dng_t8_Result_int__net_Error_;
typedef struct dng_t9_Option_Adt_2__ dng_t9_Option_Adt_2__;
typedef struct dng_t10__Sender_Str___Receiver_Str__ dng_t10__Sender_Str___Receiver_Str__;
typedef struct dng_t11_Option_Str_ dng_t11_Option_Str_;
typedef struct dng_t12__Sender_Int_U8____Receiver_Int_U8___ dng_t12__Sender_Int_U8____Receiver_Int_U8___;
typedef struct dng_t13__Sender_Adt_2____Receiver_Adt_2___ dng_t13__Sender_Adt_2____Receiver_Adt_2___;
typedef struct dng_t14__Sender_Adt_7____Receiver_Adt_7___ dng_t14__Sender_Adt_7____Receiver_Adt_7___;
typedef struct dng_t15__Sender_Adt_8____Receiver_Adt_8___ dng_t15__Sender_Adt_8____Receiver_Adt_8___;
struct dng_t0_Option_int_ { uint32_t tag; union { struct { int64_t f0; } v0; } u; };
struct dng_t1_Option_float_ { uint32_t tag; union { struct { double f0; } v0; } u; };
struct dng_t3_net_Stream { int64_t f0; };
struct dng_t4_net_Error { uint32_t tag; union { struct { dng_str f0; } v4; } u; };
struct dng_t2_Result_net_Stream__net_Error_ { uint32_t tag; union { struct { dng_t3_net_Stream f0; } v0; struct { dng_t4_net_Error f0; } v1; } u; };
struct dng_t6_net_Listener { int64_t f0; };
struct dng_t5_Result_net_Listener__net_Error_ { uint32_t tag; union { struct { dng_t6_net_Listener f0; } v0; struct { dng_t4_net_Error f0; } v1; } u; };
struct dng_t7_Result_str__net_Error_ { uint32_t tag; union { struct { dng_str f0; } v0; struct { dng_t4_net_Error f0; } v1; } u; };
struct dng_t8_Result_int__net_Error_ { uint32_t tag; union { struct { int64_t f0; } v0; struct { dng_t4_net_Error f0; } v1; } u; };
struct dng_t9_Option_Adt_2__ { uint32_t tag; union { struct { dng_t2_Result_net_Stream__net_Error_ f0; } v0; } u; };
struct dng_t10__Sender_Str___Receiver_Str__ { dng_chan* f0; dng_chan* f1; };
struct dng_t11_Option_Str_ { uint32_t tag; union { struct { dng_str f0; } v0; } u; };
struct dng_t12__Sender_Int_U8____Receiver_Int_U8___ { dng_chan* f0; dng_chan* f1; };
struct dng_t13__Sender_Adt_2____Receiver_Adt_2___ { dng_chan* f0; dng_chan* f1; };
struct dng_t14__Sender_Adt_7____Receiver_Adt_7___ { dng_chan* f0; dng_chan* f1; };
struct dng_t15__Sender_Adt_8____Receiver_Adt_8___ { dng_chan* f0; dng_chan* f1; };

/* helper prototypes */
static void dng_drop_t0_Option_int_(dng_t0_Option_int_* v);
static dng_t0_Option_int_ dng_clone_t0_Option_int_(const dng_t0_Option_int_* v);
static void dng_fmt_t0_Option_int_(dng_sb* sb, const dng_t0_Option_int_* v);
static void dng_drop_t1_Option_float_(dng_t1_Option_float_* v);
static dng_t1_Option_float_ dng_clone_t1_Option_float_(const dng_t1_Option_float_* v);
static void dng_fmt_t1_Option_float_(dng_sb* sb, const dng_t1_Option_float_* v);
static void dng_drop_t2_Result_net_Stream__net_Error_(dng_t2_Result_net_Stream__net_Error_* v);
static dng_t2_Result_net_Stream__net_Error_ dng_clone_t2_Result_net_Stream__net_Error_(const dng_t2_Result_net_Stream__net_Error_* v);
static void dng_fmt_t2_Result_net_Stream__net_Error_(dng_sb* sb, const dng_t2_Result_net_Stream__net_Error_* v);
static void dng_drop_t3_net_Stream(dng_t3_net_Stream* v);
static dng_t3_net_Stream dng_clone_t3_net_Stream(const dng_t3_net_Stream* v);
static void dng_fmt_t3_net_Stream(dng_sb* sb, const dng_t3_net_Stream* v);
static void dng_drop_t4_net_Error(dng_t4_net_Error* v);
static dng_t4_net_Error dng_clone_t4_net_Error(const dng_t4_net_Error* v);
static void dng_fmt_t4_net_Error(dng_sb* sb, const dng_t4_net_Error* v);
static void dng_drop_t5_Result_net_Listener__net_Error_(dng_t5_Result_net_Listener__net_Error_* v);
static dng_t5_Result_net_Listener__net_Error_ dng_clone_t5_Result_net_Listener__net_Error_(const dng_t5_Result_net_Listener__net_Error_* v);
static void dng_fmt_t5_Result_net_Listener__net_Error_(dng_sb* sb, const dng_t5_Result_net_Listener__net_Error_* v);
static void dng_drop_t6_net_Listener(dng_t6_net_Listener* v);
static dng_t6_net_Listener dng_clone_t6_net_Listener(const dng_t6_net_Listener* v);
static void dng_fmt_t6_net_Listener(dng_sb* sb, const dng_t6_net_Listener* v);
static void dng_drop_t7_Result_str__net_Error_(dng_t7_Result_str__net_Error_* v);
static dng_t7_Result_str__net_Error_ dng_clone_t7_Result_str__net_Error_(const dng_t7_Result_str__net_Error_* v);
static void dng_fmt_t7_Result_str__net_Error_(dng_sb* sb, const dng_t7_Result_str__net_Error_* v);
static void dng_drop_t8_Result_int__net_Error_(dng_t8_Result_int__net_Error_* v);
static dng_t8_Result_int__net_Error_ dng_clone_t8_Result_int__net_Error_(const dng_t8_Result_int__net_Error_* v);
static void dng_fmt_t8_Result_int__net_Error_(dng_sb* sb, const dng_t8_Result_int__net_Error_* v);
static void dng_drop_t9_Option_Adt_2__(dng_t9_Option_Adt_2__* v);
static dng_t9_Option_Adt_2__ dng_clone_t9_Option_Adt_2__(const dng_t9_Option_Adt_2__* v);
static void dng_fmt_t9_Option_Adt_2__(dng_sb* sb, const dng_t9_Option_Adt_2__* v);
static void dng_drop_t10__Sender_Str___Receiver_Str__(dng_t10__Sender_Str___Receiver_Str__* v);
static dng_t10__Sender_Str___Receiver_Str__ dng_clone_t10__Sender_Str___Receiver_Str__(const dng_t10__Sender_Str___Receiver_Str__* v);
static void dng_fmt_t10__Sender_Str___Receiver_Str__(dng_sb* sb, const dng_t10__Sender_Str___Receiver_Str__* v);
static void dng_drop_t11_Option_Str_(dng_t11_Option_Str_* v);
static dng_t11_Option_Str_ dng_clone_t11_Option_Str_(const dng_t11_Option_Str_* v);
static void dng_fmt_t11_Option_Str_(dng_sb* sb, const dng_t11_Option_Str_* v);
static void dng_drop_t12__Sender_Int_U8____Receiver_Int_U8___(dng_t12__Sender_Int_U8____Receiver_Int_U8___* v);
static dng_t12__Sender_Int_U8____Receiver_Int_U8___ dng_clone_t12__Sender_Int_U8____Receiver_Int_U8___(const dng_t12__Sender_Int_U8____Receiver_Int_U8___* v);
static void dng_fmt_t12__Sender_Int_U8____Receiver_Int_U8___(dng_sb* sb, const dng_t12__Sender_Int_U8____Receiver_Int_U8___* v);
static void dng_drop_t13__Sender_Adt_2____Receiver_Adt_2___(dng_t13__Sender_Adt_2____Receiver_Adt_2___* v);
static dng_t13__Sender_Adt_2____Receiver_Adt_2___ dng_clone_t13__Sender_Adt_2____Receiver_Adt_2___(const dng_t13__Sender_Adt_2____Receiver_Adt_2___* v);
static void dng_fmt_t13__Sender_Adt_2____Receiver_Adt_2___(dng_sb* sb, const dng_t13__Sender_Adt_2____Receiver_Adt_2___* v);
static void dng_drop_t14__Sender_Adt_7____Receiver_Adt_7___(dng_t14__Sender_Adt_7____Receiver_Adt_7___* v);
static dng_t14__Sender_Adt_7____Receiver_Adt_7___ dng_clone_t14__Sender_Adt_7____Receiver_Adt_7___(const dng_t14__Sender_Adt_7____Receiver_Adt_7___* v);
static void dng_fmt_t14__Sender_Adt_7____Receiver_Adt_7___(dng_sb* sb, const dng_t14__Sender_Adt_7____Receiver_Adt_7___* v);
static void dng_drop_t15__Sender_Adt_8____Receiver_Adt_8___(dng_t15__Sender_Adt_8____Receiver_Adt_8___* v);
static dng_t15__Sender_Adt_8____Receiver_Adt_8___ dng_clone_t15__Sender_Adt_8____Receiver_Adt_8___(const dng_t15__Sender_Adt_8____Receiver_Adt_8___* v);
static void dng_fmt_t15__Sender_Adt_8____Receiver_Adt_8___(dng_sb* sb, const dng_t15__Sender_Adt_8____Receiver_Adt_8___* v);
static void dng_drop_list_str(dng_list_str* v);
static dng_list_str dng_clone_list_str(const dng_list_str* v);
static void dng_fmt_list_str(dng_sb* sb, const dng_list_str* v);
static void dng_drop_list_char(dng_list_char* v);
static dng_list_char dng_clone_list_char(const dng_list_char* v);
static void dng_fmt_list_char(dng_sb* sb, const dng_list_char* v);

/* function prototypes */
static dng_t0_Option_int_ dng_f3___str_find(dng_str* l0_s, dng_str* l1_needle);
static dng_str dng_f4___str_replace(dng_str* l0_s, dng_str* l1_old, dng_str* l2_new);
static dng_str dng_f5___str_to_upper(dng_str* l0_s);
static dng_str dng_f6___str_to_lower(dng_str* l0_s);
static dng_str dng_f7___str_repeat(dng_str* l0_s, int64_t l1_n);
static int64_t dng_f8___utf8_len(uint32_t l0_c);
static dng_list_str dng_f9___str_split_whitespace(dng_str* l0_s);
static dng_t1_Option_float_ dng_f10___str_parse_float(dng_str* l0_s);
static int64_t dng_f11___pad_count(dng_str* l0_s, int64_t l1_width);
static dng_str dng_f12___str_pad_left(dng_str* l0_s, int64_t l1_width, uint32_t l2_fill);
static dng_str dng_f13___str_pad_right(dng_str* l0_s, int64_t l1_width, uint32_t l2_fill);
static dng_str dng_f14___list_join(dng_list_str* l0_xs, dng_str* l1_sep);
static dng_chan* dng_f15_try_connect(dng_str l0_addr);
static dng_chan* dng_f16_main(void);
static dng_t4_net_Error dng_f26_net_to_error(int64_t l0_code, dng_str* l1_msg);
static dng_t5_Result_net_Listener__net_Error_ dng_f27_net_listen(dng_str* l0_addr);
static dng_chan* dng_f28_net_accept_fd(int64_t l0_fd);
static dng_chan* dng_f29_net_connect_addr(dng_str l0_addr);
static dng_chan* dng_f30_net_connect(dng_str* l0_addr);
static dng_chan* dng_f31_net_read_fd(int64_t l0_fd, int64_t l1_max);
static dng_chan* dng_f32_net_write_fd(int64_t l0_fd, dng_str l1_data);
static dng_str dng_f33_net_Error_text(dng_t4_net_Error* l0_self);
static dng_str dng_f34_net_Listener_local_addr(dng_t6_net_Listener* l0_self);
static dng_chan* dng_f35_net_Listener_accept(dng_t6_net_Listener* l0_self);
static void dng_f36_net_Listener_close(dng_t6_net_Listener* l0_self);
static dng_chan* dng_f37_net_Stream_read(dng_t3_net_Stream* l0_self, int64_t l1_max);
static dng_chan* dng_f38_net_Stream_write(dng_t3_net_Stream* l0_self, dng_str* l1_data);
static void dng_f39_net_Stream_close(dng_t3_net_Stream* l0_self);
static bool dng_f40_try_connect(void** dng_env);
static bool dng_f41_main(void** dng_env);
static bool dng_f42_net_accept_fd(void** dng_env);
static bool dng_f43_net_connect_addr(void** dng_env);
static bool dng_f44_net_read_fd(void** dng_env);
static bool dng_f45_net_write_fd(void** dng_env);
static void dng_f46_main(void);

/* helpers */
static void dng_dropv_str(void* p) { dng_drop_str((dng_str*)p); }
static void dng_dropv_t2_Result_net_Stream__net_Error_(void* p) { dng_drop_t2_Result_net_Stream__net_Error_((dng_t2_Result_net_Stream__net_Error_*)p); }
static void dng_dropv_t7_Result_str__net_Error_(void* p) { dng_drop_t7_Result_str__net_Error_((dng_t7_Result_str__net_Error_*)p); }
static void dng_dropv_t8_Result_int__net_Error_(void* p) { dng_drop_t8_Result_int__net_Error_((dng_t8_Result_int__net_Error_*)p); }
struct dng_cenv_40 { dng_clo h; void* p[17]; dng_chan* c0; dng_str c1; dng_str* c2; dng_chan* c3; dng_t2_Result_net_Stream__net_Error_ c4; bool c5; dng_str c6; dng_t3_net_Stream* c7; dng_str c8; dng_t4_net_Error* c9; dng_str c10; dng_str c11; dng_str c12; dng_str c13; int64_t c14; dng_chan* c15; };
static void dng_cdrop_40(dng_clo* c) { struct dng_cenv_40* e = (struct dng_cenv_40*)c; (void)e; dng_drop_tx(&(e->c0));dng_drop_str(&(e->c1));dng_drop_rx(&(e->c3));dng_drop_t2_Result_net_Stream__net_Error_(&(e->c4));dng_drop_str(&(e->c6));dng_drop_str(&(e->c8));dng_drop_str(&(e->c10));dng_drop_str(&(e->c11));dng_drop_str(&(e->c12));dng_drop_str(&(e->c13));dng_drop_rx(&(e->c15)); }
static dng_clo* dng_mkclo_40(dng_chan* c0, dng_str c1, dng_str* c2, dng_chan* c3, dng_t2_Result_net_Stream__net_Error_ c4, bool c5, dng_str c6, dng_t3_net_Stream* c7, dng_str c8, dng_t4_net_Error* c9, dng_str c10, dng_str c11, dng_str c12, dng_str c13, int64_t c14, dng_chan* c15) { struct dng_cenv_40* e = (struct dng_cenv_40*)dng_alloc(sizeof *e); e->h.rc = 0; e->h.code = (dng_code)dng_f40_try_connect; e->h.drop = dng_cdrop_40; e->h.env = e->p; e->h.envn = 16; e->c0 = c0; e->p[0] = &e->c0; e->c1 = c1; e->p[1] = &e->c1; e->c2 = c2; e->p[2] = &e->c2; e->c3 = c3; e->p[3] = &e->c3; e->c4 = c4; e->p[4] = &e->c4; e->c5 = c5; e->p[5] = &e->c5; e->c6 = c6; e->p[6] = &e->c6; e->c7 = c7; e->p[7] = &e->c7; e->c8 = c8; e->p[8] = &e->c8; e->c9 = c9; e->p[9] = &e->c9; e->c10 = c10; e->p[10] = &e->c10; e->c11 = c11; e->p[11] = &e->c11; e->c12 = c12; e->p[12] = &e->c12; e->c13 = c13; e->p[13] = &e->c13; e->c14 = c14; e->p[14] = &e->c14; e->c15 = c15; e->p[15] = &e->c15; return &e->h; }
struct dng_cenv_41 { dng_clo h; void* p[31]; dng_chan* c0; dng_str c1; dng_str* c2; dng_t5_Result_net_Listener__net_Error_ c3; dng_t4_net_Error* c4; dng_str c5; dng_str c6; dng_t6_net_Listener* c7; dng_str c8; dng_str c9; dng_str c10; dng_chan* c11; dng_chan* c12; dng_str c13; dng_chan* c14; dng_chan* c15; dng_chan* c16; dng_str c17; bool c18; dng_chan* c19; dng_str c20; bool c21; dng_str c22; dng_chan* c23; dng_str c24; bool c25; int64_t c26; dng_chan* c27; dng_chan* c28; dng_chan* c29; };
static void dng_cdrop_41(dng_clo* c) { struct dng_cenv_41* e = (struct dng_cenv_41*)c; (void)e; dng_drop_tx(&(e->c0));dng_drop_str(&(e->c1));dng_drop_t5_Result_net_Listener__net_Error_(&(e->c3));dng_drop_str(&(e->c5));dng_drop_str(&(e->c6));dng_drop_str(&(e->c8));dng_drop_str(&(e->c9));dng_drop_str(&(e->c10));dng_drop_rx(&(e->c11));dng_drop_rx(&(e->c12));dng_drop_str(&(e->c13));dng_drop_rx(&(e->c14));dng_drop_rx(&(e->c15));dng_drop_rx(&(e->c16));dng_drop_str(&(e->c17));dng_drop_rx(&(e->c19));dng_drop_str(&(e->c20));dng_drop_str(&(e->c22));dng_drop_rx(&(e->c23));dng_drop_str(&(e->c24));dng_drop_rx(&(e->c27));dng_drop_rx(&(e->c28));dng_drop_rx(&(e->c29)); }
static dng_clo* dng_mkclo_41(dng_chan* c0, dng_str c1, dng_str* c2, dng_t5_Result_net_Listener__net_Error_ c3, dng_t4_net_Error* c4, dng_str c5, dng_str c6, dng_t6_net_Listener* c7, dng_str c8, dng_str c9, dng_str c10, dng_chan* c11, dng_chan* c12, dng_str c13, dng_chan* c14, dng_chan* c15, dng_chan* c16, dng_str c17, bool c18, dng_chan* c19, dng_str c20, bool c21, dng_str c22, dng_chan* c23, dng_str c24, bool c25, int64_t c26, dng_chan* c27, dng_chan* c28, dng_chan* c29) { struct dng_cenv_41* e = (struct dng_cenv_41*)dng_alloc(sizeof *e); e->h.rc = 0; e->h.code = (dng_code)dng_f41_main; e->h.drop = dng_cdrop_41; e->h.env = e->p; e->h.envn = 30; e->c0 = c0; e->p[0] = &e->c0; e->c1 = c1; e->p[1] = &e->c1; e->c2 = c2; e->p[2] = &e->c2; e->c3 = c3; e->p[3] = &e->c3; e->c4 = c4; e->p[4] = &e->c4; e->c5 = c5; e->p[5] = &e->c5; e->c6 = c6; e->p[6] = &e->c6; e->c7 = c7; e->p[7] = &e->c7; e->c8 = c8; e->p[8] = &e->c8; e->c9 = c9; e->p[9] = &e->c9; e->c10 = c10; e->p[10] = &e->c10; e->c11 = c11; e->p[11] = &e->c11; e->c12 = c12; e->p[12] = &e->c12; e->c13 = c13; e->p[13] = &e->c13; e->c14 = c14; e->p[14] = &e->c14; e->c15 = c15; e->p[15] = &e->c15; e->c16 = c16; e->p[16] = &e->c16; e->c17 = c17; e->p[17] = &e->c17; e->c18 = c18; e->p[18] = &e->c18; e->c19 = c19; e->p[19] = &e->c19; e->c20 = c20; e->p[20] = &e->c20; e->c21 = c21; e->p[21] = &e->c21; e->c22 = c22; e->p[22] = &e->c22; e->c23 = c23; e->p[23] = &e->c23; e->c24 = c24; e->p[24] = &e->c24; e->c25 = c25; e->p[25] = &e->c25; e->c26 = c26; e->p[26] = &e->c26; e->c27 = c27; e->p[27] = &e->c27; e->c28 = c28; e->p[28] = &e->c28; e->c29 = c29; e->p[29] = &e->c29; return &e->h; }
struct dng_cenv_42 { dng_clo h; void* p[33]; dng_chan* c0; int64_t c1; int64_t c2; dng_str c3; int64_t c4; int64_t* c5; dng_str* c6; int64_t c7; int64_t c8; int64_t c9; bool c10; int64_t c11; dng_t3_net_Stream c12; dng_t2_Result_net_Stream__net_Error_ c13; dng_t2_Result_net_Stream__net_Error_ c14; int64_t c15; bool c16; int64_t c17; dng_str* c18; dng_t4_net_Error c19; dng_t2_Result_net_Stream__net_Error_ c20; dng_t2_Result_net_Stream__net_Error_ c21; int64_t c22; dng_chan* c23; int64_t c24; bool c25; dng_t2_Result_net_Stream__net_Error_ c26; dng_t4_net_Error c27; dng_t2_Result_net_Stream__net_Error_ c28; dng_t2_Result_net_Stream__net_Error_ c29; int64_t c30; dng_chan* c31; };
static void dng_cdrop_42(dng_clo* c) { struct dng_cenv_42* e = (struct dng_cenv_42*)c; (void)e; dng_drop_tx(&(e->c0));dng_drop_str(&(e->c3));dng_drop_t3_net_Stream(&(e->c12));dng_drop_t2_Result_net_Stream__net_Error_(&(e->c13));dng_drop_t2_Result_net_Stream__net_Error_(&(e->c14));dng_drop_t4_net_Error(&(e->c19));dng_drop_t2_Result_net_Stream__net_Error_(&(e->c20));dng_drop_t2_Result_net_Stream__net_Error_(&(e->c21));dng_drop_rx(&(e->c23));dng_drop_t2_Result_net_Stream__net_Error_(&(e->c26));dng_drop_t4_net_Error(&(e->c27));dng_drop_t2_Result_net_Stream__net_Error_(&(e->c28));dng_drop_t2_Result_net_Stream__net_Error_(&(e->c29));dng_drop_rx(&(e->c31)); }
static dng_clo* dng_mkclo_42(dng_chan* c0, int64_t c1, int64_t c2, dng_str c3, int64_t c4, int64_t* c5, dng_str* c6, int64_t c7, int64_t c8, int64_t c9, bool c10, int64_t c11, dng_t3_net_Stream c12, dng_t2_Result_net_Stream__net_Error_ c13, dng_t2_Result_net_Stream__net_Error_ c14, int64_t c15, bool c16, int64_t c17, dng_str* c18, dng_t4_net_Error c19, dng_t2_Result_net_Stream__net_Error_ c20, dng_t2_Result_net_Stream__net_Error_ c21, int64_t c22, dng_chan* c23, int64_t c24, bool c25, dng_t2_Result_net_Stream__net_Error_ c26, dng_t4_net_Error c27, dng_t2_Result_net_Stream__net_Error_ c28, dng_t2_Result_net_Stream__net_Error_ c29, int64_t c30, dng_chan* c31) { struct dng_cenv_42* e = (struct dng_cenv_42*)dng_alloc(sizeof *e); e->h.rc = 0; e->h.code = (dng_code)dng_f42_net_accept_fd; e->h.drop = dng_cdrop_42; e->h.env = e->p; e->h.envn = 32; e->c0 = c0; e->p[0] = &e->c0; e->c1 = c1; e->p[1] = &e->c1; e->c2 = c2; e->p[2] = &e->c2; e->c3 = c3; e->p[3] = &e->c3; e->c4 = c4; e->p[4] = &e->c4; e->c5 = c5; e->p[5] = &e->c5; e->c6 = c6; e->p[6] = &e->c6; e->c7 = c7; e->p[7] = &e->c7; e->c8 = c8; e->p[8] = &e->c8; e->c9 = c9; e->p[9] = &e->c9; e->c10 = c10; e->p[10] = &e->c10; e->c11 = c11; e->p[11] = &e->c11; e->c12 = c12; e->p[12] = &e->c12; e->c13 = c13; e->p[13] = &e->c13; e->c14 = c14; e->p[14] = &e->c14; e->c15 = c15; e->p[15] = &e->c15; e->c16 = c16; e->p[16] = &e->c16; e->c17 = c17; e->p[17] = &e->c17; e->c18 = c18; e->p[18] = &e->c18; e->c19 = c19; e->p[19] = &e->c19; e->c20 = c20; e->p[20] = &e->c20; e->c21 = c21; e->p[21] = &e->c21; e->c22 = c22; e->p[22] = &e->c22; e->c23 = c23; e->p[23] = &e->c23; e->c24 = c24; e->p[24] = &e->c24; e->c25 = c25; e->p[25] = &e->c25; e->c26 = c26; e->p[26] = &e->c26; e->c27 = c27; e->p[27] = &e->c27; e->c28 = c28; e->p[28] = &e->c28; e->c29 = c29; e->p[29] = &e->c29; e->c30 = c30; e->p[30] = &e->c30; e->c31 = c31; e->p[31] = &e->c31; return &e->h; }
struct dng_cenv_43 { dng_clo h; void* p[35]; dng_chan* c0; dng_str c1; int64_t c2; dng_str c3; int64_t* c4; dng_str* c5; int64_t c6; int64_t c7; int64_t c8; bool c9; int64_t c10; dng_chan* c11; int64_t c12; bool c13; dng_t2_Result_net_Stream__net_Error_ c14; int64_t c15; dng_str* c16; int64_t c17; int64_t c18; bool c19; int64_t c20; bool c21; int64_t c22; int64_t c23; dng_str* c24; dng_t4_net_Error c25; dng_t2_Result_net_Stream__net_Error_ c26; dng_t2_Result_net_Stream__net_Error_ c27; int64_t c28; dng_t3_net_Stream c29; dng_t2_Result_net_Stream__net_Error_ c30; dng_t2_Result_net_Stream__net_Error_ c31; int64_t c32; dng_chan* c33; };
static void dng_cdrop_43(dng_clo* c) { struct dng_cenv_43* e = (struct dng_cenv_43*)c; (void)e; dng_drop_tx(&(e->c0));dng_drop_str(&(e->c1));dng_drop_str(&(e->c3));dng_drop_rx(&(e->c11));dng_drop_t2_Result_net_Stream__net_Error_(&(e->c14));dng_drop_t4_net_Error(&(e->c25));dng_drop_t2_Result_net_Stream__net_Error_(&(e->c26));dng_drop_t2_Result_net_Stream__net_Error_(&(e->c27));dng_drop_t3_net_Stream(&(e->c29));dng_drop_t2_Result_net_Stream__net_Error_(&(e->c30));dng_drop_t2_Result_net_Stream__net_Error_(&(e->c31));dng_drop_rx(&(e->c33)); }
static dng_clo* dng_mkclo_43(dng_chan* c0, dng_str c1, int64_t c2, dng_str c3, int64_t* c4, dng_str* c5, int64_t c6, int64_t c7, int64_t c8, bool c9, int64_t c10, dng_chan* c11, int64_t c12, bool c13, dng_t2_Result_net_Stream__net_Error_ c14, int64_t c15, dng_str* c16, int64_t c17, int64_t c18, bool c19, int64_t c20, bool c21, int64_t c22, int64_t c23, dng_str* c24, dng_t4_net_Error c25, dng_t2_Result_net_Stream__net_Error_ c26, dng_t2_Result_net_Stream__net_Error_ c27, int64_t c28, dng_t3_net_Stream c29, dng_t2_Result_net_Stream__net_Error_ c30, dng_t2_Result_net_Stream__net_Error_ c31, int64_t c32, dng_chan* c33) { struct dng_cenv_43* e = (struct dng_cenv_43*)dng_alloc(sizeof *e); e->h.rc = 0; e->h.code = (dng_code)dng_f43_net_connect_addr; e->h.drop = dng_cdrop_43; e->h.env = e->p; e->h.envn = 34; e->c0 = c0; e->p[0] = &e->c0; e->c1 = c1; e->p[1] = &e->c1; e->c2 = c2; e->p[2] = &e->c2; e->c3 = c3; e->p[3] = &e->c3; e->c4 = c4; e->p[4] = &e->c4; e->c5 = c5; e->p[5] = &e->c5; e->c6 = c6; e->p[6] = &e->c6; e->c7 = c7; e->p[7] = &e->c7; e->c8 = c8; e->p[8] = &e->c8; e->c9 = c9; e->p[9] = &e->c9; e->c10 = c10; e->p[10] = &e->c10; e->c11 = c11; e->p[11] = &e->c11; e->c12 = c12; e->p[12] = &e->c12; e->c13 = c13; e->p[13] = &e->c13; e->c14 = c14; e->p[14] = &e->c14; e->c15 = c15; e->p[15] = &e->c15; e->c16 = c16; e->p[16] = &e->c16; e->c17 = c17; e->p[17] = &e->c17; e->c18 = c18; e->p[18] = &e->c18; e->c19 = c19; e->p[19] = &e->c19; e->c20 = c20; e->p[20] = &e->c20; e->c21 = c21; e->p[21] = &e->c21; e->c22 = c22; e->p[22] = &e->c22; e->c23 = c23; e->p[23] = &e->c23; e->c24 = c24; e->p[24] = &e->c24; e->c25 = c25; e->p[25] = &e->c25; e->c26 = c26; e->p[26] = &e->c26; e->c27 = c27; e->p[27] = &e->c27; e->c28 = c28; e->p[28] = &e->c28; e->c29 = c29; e->p[29] = &e->c29; e->c30 = c30; e->p[30] = &e->c30; e->c31 = c31; e->p[31] = &e->c31; e->c32 = c32; e->p[32] = &e->c32; e->c33 = c33; e->p[33] = &e->c33; return &e->h; }
struct dng_cenv_44 { dng_clo h; void* p[34]; dng_chan* c0; int64_t c1; int64_t c2; dng_str c3; dng_str c4; int64_t c5; int64_t c6; dng_str* c7; dng_str* c8; int64_t c9; int64_t c10; int64_t c11; bool c12; dng_str c13; dng_t7_Result_str__net_Error_ c14; dng_t7_Result_str__net_Error_ c15; int64_t c16; bool c17; int64_t c18; dng_str* c19; dng_t4_net_Error c20; dng_t7_Result_str__net_Error_ c21; dng_t7_Result_str__net_Error_ c22; int64_t c23; dng_chan* c24; int64_t c25; bool c26; dng_t7_Result_str__net_Error_ c27; dng_t4_net_Error c28; dng_t7_Result_str__net_Error_ c29; dng_t7_Result_str__net_Error_ c30; int64_t c31; dng_chan* c32; };
static void dng_cdrop_44(dng_clo* c) { struct dng_cenv_44* e = (struct dng_cenv_44*)c; (void)e; dng_drop_tx(&(e->c0));dng_drop_str(&(e->c3));dng_drop_str(&(e->c4));dng_drop_str(&(e->c13));dng_drop_t7_Result_str__net_Error_(&(e->c14));dng_drop_t7_Result_str__net_Error_(&(e->c15));dng_drop_t4_net_Error(&(e->c20));dng_drop_t7_Result_str__net_Error_(&(e->c21));dng_drop_t7_Result_str__net_Error_(&(e->c22));dng_drop_rx(&(e->c24));dng_drop_t7_Result_str__net_Error_(&(e->c27));dng_drop_t4_net_Error(&(e->c28));dng_drop_t7_Result_str__net_Error_(&(e->c29));dng_drop_t7_Result_str__net_Error_(&(e->c30));dng_drop_rx(&(e->c32)); }
static dng_clo* dng_mkclo_44(dng_chan* c0, int64_t c1, int64_t c2, dng_str c3, dng_str c4, int64_t c5, int64_t c6, dng_str* c7, dng_str* c8, int64_t c9, int64_t c10, int64_t c11, bool c12, dng_str c13, dng_t7_Result_str__net_Error_ c14, dng_t7_Result_str__net_Error_ c15, int64_t c16, bool c17, int64_t c18, dng_str* c19, dng_t4_net_Error c20, dng_t7_Result_str__net_Error_ c21, dng_t7_Result_str__net_Error_ c22, int64_t c23, dng_chan* c24, int64_t c25, bool c26, dng_t7_Result_str__net_Error_ c27, dng_t4_net_Error c28, dng_t7_Result_str__net_Error_ c29, dng_t7_Result_str__net_Error_ c30, int64_t c31, dng_chan* c32) { struct dng_cenv_44* e = (struct dng_cenv_44*)dng_alloc(sizeof *e); e->h.rc = 0; e->h.code = (dng_code)dng_f44_net_read_fd; e->h.drop = dng_cdrop_44; e->h.env = e->p; e->h.envn = 33; e->c0 = c0; e->p[0] = &e->c0; e->c1 = c1; e->p[1] = &e->c1; e->c2 = c2; e->p[2] = &e->c2; e->c3 = c3; e->p[3] = &e->c3; e->c4 = c4; e->p[4] = &e->c4; e->c5 = c5; e->p[5] = &e->c5; e->c6 = c6; e->p[6] = &e->c6; e->c7 = c7; e->p[7] = &e->c7; e->c8 = c8; e->p[8] = &e->c8; e->c9 = c9; e->p[9] = &e->c9; e->c10 = c10; e->p[10] = &e->c10; e->c11 = c11; e->p[11] = &e->c11; e->c12 = c12; e->p[12] = &e->c12; e->c13 = c13; e->p[13] = &e->c13; e->c14 = c14; e->p[14] = &e->c14; e->c15 = c15; e->p[15] = &e->c15; e->c16 = c16; e->p[16] = &e->c16; e->c17 = c17; e->p[17] = &e->c17; e->c18 = c18; e->p[18] = &e->c18; e->c19 = c19; e->p[19] = &e->c19; e->c20 = c20; e->p[20] = &e->c20; e->c21 = c21; e->p[21] = &e->c21; e->c22 = c22; e->p[22] = &e->c22; e->c23 = c23; e->p[23] = &e->c23; e->c24 = c24; e->p[24] = &e->c24; e->c25 = c25; e->p[25] = &e->c25; e->c26 = c26; e->p[26] = &e->c26; e->c27 = c27; e->p[27] = &e->c27; e->c28 = c28; e->p[28] = &e->c28; e->c29 = c29; e->p[29] = &e->c29; e->c30 = c30; e->p[30] = &e->c30; e->c31 = c31; e->p[31] = &e->c31; e->c32 = c32; e->p[32] = &e->c32; return &e->h; }
struct dng_cenv_45 { dng_clo h; void* p[38]; dng_chan* c0; int64_t c1; dng_str c2; int64_t c3; int64_t c4; int64_t c5; int64_t c6; int64_t c7; bool c8; int64_t c9; dng_str c10; int64_t c11; int64_t c12; int64_t* c13; dng_str* c14; int64_t c15; int64_t c16; int64_t c17; bool c18; int64_t c19; int64_t c20; bool c21; int64_t c22; dng_chan* c23; int64_t c24; bool c25; dng_t8_Result_int__net_Error_ c26; int64_t c27; dng_str* c28; dng_t4_net_Error c29; dng_t8_Result_int__net_Error_ c30; dng_t8_Result_int__net_Error_ c31; int64_t c32; dng_t8_Result_int__net_Error_ c33; dng_t8_Result_int__net_Error_ c34; int64_t c35; dng_chan* c36; };
static void dng_cdrop_45(dng_clo* c) { struct dng_cenv_45* e = (struct dng_cenv_45*)c; (void)e; dng_drop_tx(&(e->c0));dng_drop_str(&(e->c2));dng_drop_str(&(e->c10));dng_drop_rx(&(e->c23));dng_drop_t8_Result_int__net_Error_(&(e->c26));dng_drop_t4_net_Error(&(e->c29));dng_drop_t8_Result_int__net_Error_(&(e->c30));dng_drop_t8_Result_int__net_Error_(&(e->c31));dng_drop_t8_Result_int__net_Error_(&(e->c33));dng_drop_t8_Result_int__net_Error_(&(e->c34));dng_drop_rx(&(e->c36)); }
static dng_clo* dng_mkclo_45(dng_chan* c0, int64_t c1, dng_str c2, int64_t c3, int64_t c4, int64_t c5, int64_t c6, int64_t c7, bool c8, int64_t c9, dng_str c10, int64_t c11, int64_t c12, int64_t* c13, dng_str* c14, int64_t c15, int64_t c16, int64_t c17, bool c18, int64_t c19, int64_t c20, bool c21, int64_t c22, dng_chan* c23, int64_t c24, bool c25, dng_t8_Result_int__net_Error_ c26, int64_t c27, dng_str* c28, dng_t4_net_Error c29, dng_t8_Result_int__net_Error_ c30, dng_t8_Result_int__net_Error_ c31, int64_t c32, dng_t8_Result_int__net_Error_ c33, dng_t8_Result_int__net_Error_ c34, int64_t c35, dng_chan* c36) { struct dng_cenv_45* e = (struct dng_cenv_45*)dng_alloc(sizeof *e); e->h.rc = 0; e->h.code = (dng_code)dng_f45_net_write_fd; e->h.drop = dng_cdrop_45; e->h.env = e->p; e->h.envn = 37; e->c0 = c0; e->p[0] = &e->c0; e->c1 = c1; e->p[1] = &e->c1; e->c2 = c2; e->p[2] = &e->c2; e->c3 = c3; e->p[3] = &e->c3; e->c4 = c4; e->p[4] = &e->c4; e->c5 = c5; e->p[5] = &e->c5; e->c6 = c6; e->p[6] = &e->c6; e->c7 = c7; e->p[7] = &e->c7; e->c8 = c8; e->p[8] = &e->c8; e->c9 = c9; e->p[9] = &e->c9; e->c10 = c10; e->p[10] = &e->c10; e->c11 = c11; e->p[11] = &e->c11; e->c12 = c12; e->p[12] = &e->c12; e->c13 = c13; e->p[13] = &e->c13; e->c14 = c14; e->p[14] = &e->c14; e->c15 = c15; e->p[15] = &e->c15; e->c16 = c16; e->p[16] = &e->c16; e->c17 = c17; e->p[17] = &e->c17; e->c18 = c18; e->p[18] = &e->c18; e->c19 = c19; e->p[19] = &e->c19; e->c20 = c20; e->p[20] = &e->c20; e->c21 = c21; e->p[21] = &e->c21; e->c22 = c22; e->p[22] = &e->c22; e->c23 = c23; e->p[23] = &e->c23; e->c24 = c24; e->p[24] = &e->c24; e->c25 = c25; e->p[25] = &e->c25; e->c26 = c26; e->p[26] = &e->c26; e->c27 = c27; e->p[27] = &e->c27; e->c28 = c28; e->p[28] = &e->c28; e->c29 = c29; e->p[29] = &e->c29; e->c30 = c30; e->p[30] = &e->c30; e->c31 = c31; e->p[31] = &e->c31; e->c32 = c32; e->p[32] = &e->c32; e->c33 = c33; e->p[33] = &e->c33; e->c34 = c34; e->p[34] = &e->c34; e->c35 = c35; e->p[35] = &e->c35; e->c36 = c36; e->p[36] = &e->c36; return &e->h; }
static void dng_drop_t0_Option_int_(dng_t0_Option_int_* v) { switch (v->tag) { case 0u: break; case 1u: break; default: break; } memset(v, 0, sizeof *v); }
static dng_t0_Option_int_ dng_clone_t0_Option_int_(const dng_t0_Option_int_* v) { dng_t0_Option_int_ r = *v; switch (v->tag) { case 0u: break; case 1u: break; default: break; } return r; }
static void dng_fmt_t0_Option_int_(dng_sb* sb, const dng_t0_Option_int_* v) { switch (v->tag) { case 0u: dng_sb_lit(sb, "Some", 4);dng_sb_lit(sb, "(", 1);dng_fmt_i64(sb, &(v->u.v0.f0));dng_sb_lit(sb, ")", 1); break; case 1u: dng_sb_lit(sb, "None", 4); break; default: break; } }
static void dng_drop_t1_Option_float_(dng_t1_Option_float_* v) { switch (v->tag) { case 0u: break; case 1u: break; default: break; } memset(v, 0, sizeof *v); }
static dng_t1_Option_float_ dng_clone_t1_Option_float_(const dng_t1_Option_float_* v) { dng_t1_Option_float_ r = *v; switch (v->tag) { case 0u: break; case 1u: break; default: break; } return r; }
static void dng_fmt_t1_Option_float_(dng_sb* sb, const dng_t1_Option_float_* v) { switch (v->tag) { case 0u: dng_sb_lit(sb, "Some", 4);dng_sb_lit(sb, "(", 1);dng_fmt_f64(sb, &(v->u.v0.f0));dng_sb_lit(sb, ")", 1); break; case 1u: dng_sb_lit(sb, "None", 4); break; default: break; } }
static void dng_drop_t2_Result_net_Stream__net_Error_(dng_t2_Result_net_Stream__net_Error_* v) { switch (v->tag) { case 0u:dng_drop_t3_net_Stream(&(v->u.v0.f0)); break; case 1u:dng_drop_t4_net_Error(&(v->u.v1.f0)); break; default: break; } memset(v, 0, sizeof *v); }
static dng_t2_Result_net_Stream__net_Error_ dng_clone_t2_Result_net_Stream__net_Error_(const dng_t2_Result_net_Stream__net_Error_* v) { dng_t2_Result_net_Stream__net_Error_ r = *v; switch (v->tag) { case 0u: r.u.v0.f0 = dng_clone_t3_net_Stream(&(v->u.v0.f0)); break; case 1u: r.u.v1.f0 = dng_clone_t4_net_Error(&(v->u.v1.f0)); break; default: break; } return r; }
static void dng_fmt_t2_Result_net_Stream__net_Error_(dng_sb* sb, const dng_t2_Result_net_Stream__net_Error_* v) { switch (v->tag) { case 0u: dng_sb_lit(sb, "Ok", 2);dng_sb_lit(sb, "(", 1);dng_fmt_t3_net_Stream(sb, &(v->u.v0.f0));dng_sb_lit(sb, ")", 1); break; case 1u: dng_sb_lit(sb, "Err", 3);dng_sb_lit(sb, "(", 1);dng_fmt_t4_net_Error(sb, &(v->u.v1.f0));dng_sb_lit(sb, ")", 1); break; default: break; } }
static void dng_drop_t3_net_Stream(dng_t3_net_Stream* v) {  memset(v, 0, sizeof *v); }
static dng_t3_net_Stream dng_clone_t3_net_Stream(const dng_t3_net_Stream* v) { dng_t3_net_Stream r = *v; return r; }
static void dng_fmt_t3_net_Stream(dng_sb* sb, const dng_t3_net_Stream* v) { dng_sb_lit(sb, "net.Stream(", 11);dng_sb_lit(sb, "fd=", 3);dng_fmt_i64(sb, &(v->f0));dng_sb_lit(sb, ")", 1); }
static void dng_drop_t4_net_Error(dng_t4_net_Error* v) { switch (v->tag) { case 0u: break; case 1u: break; case 2u: break; case 3u: break; case 4u:dng_drop_str(&(v->u.v4.f0)); break; default: break; } memset(v, 0, sizeof *v); }
static dng_t4_net_Error dng_clone_t4_net_Error(const dng_t4_net_Error* v) { dng_t4_net_Error r = *v; switch (v->tag) { case 0u: break; case 1u: break; case 2u: break; case 3u: break; case 4u: r.u.v4.f0 = dng_clone_str(&(v->u.v4.f0)); break; default: break; } return r; }
static void dng_fmt_t4_net_Error(dng_sb* sb, const dng_t4_net_Error* v) { switch (v->tag) { case 0u: dng_sb_lit(sb, "ConnectionRefused", 17); break; case 1u: dng_sb_lit(sb, "AddrInUse", 9); break; case 2u: dng_sb_lit(sb, "Closed", 6); break; case 3u: dng_sb_lit(sb, "TimedOut", 8); break; case 4u: dng_sb_lit(sb, "Other", 5);dng_sb_lit(sb, "(", 1);dng_fmt_str(sb, &(v->u.v4.f0));dng_sb_lit(sb, ")", 1); break; default: break; } }
static void dng_drop_t5_Result_net_Listener__net_Error_(dng_t5_Result_net_Listener__net_Error_* v) { switch (v->tag) { case 0u:dng_drop_t6_net_Listener(&(v->u.v0.f0)); break; case 1u:dng_drop_t4_net_Error(&(v->u.v1.f0)); break; default: break; } memset(v, 0, sizeof *v); }
static dng_t5_Result_net_Listener__net_Error_ dng_clone_t5_Result_net_Listener__net_Error_(const dng_t5_Result_net_Listener__net_Error_* v) { dng_t5_Result_net_Listener__net_Error_ r = *v; switch (v->tag) { case 0u: r.u.v0.f0 = dng_clone_t6_net_Listener(&(v->u.v0.f0)); break; case 1u: r.u.v1.f0 = dng_clone_t4_net_Error(&(v->u.v1.f0)); break; default: break; } return r; }
static void dng_fmt_t5_Result_net_Listener__net_Error_(dng_sb* sb, const dng_t5_Result_net_Listener__net_Error_* v) { switch (v->tag) { case 0u: dng_sb_lit(sb, "Ok", 2);dng_sb_lit(sb, "(", 1);dng_fmt_t6_net_Listener(sb, &(v->u.v0.f0));dng_sb_lit(sb, ")", 1); break; case 1u: dng_sb_lit(sb, "Err", 3);dng_sb_lit(sb, "(", 1);dng_fmt_t4_net_Error(sb, &(v->u.v1.f0));dng_sb_lit(sb, ")", 1); break; default: break; } }
static void dng_drop_t6_net_Listener(dng_t6_net_Listener* v) {  memset(v, 0, sizeof *v); }
static dng_t6_net_Listener dng_clone_t6_net_Listener(const dng_t6_net_Listener* v) { dng_t6_net_Listener r = *v; return r; }
static void dng_fmt_t6_net_Listener(dng_sb* sb, const dng_t6_net_Listener* v) { dng_sb_lit(sb, "net.Listener(", 13);dng_sb_lit(sb, "fd=", 3);dng_fmt_i64(sb, &(v->f0));dng_sb_lit(sb, ")", 1); }
static void dng_drop_t7_Result_str__net_Error_(dng_t7_Result_str__net_Error_* v) { switch (v->tag) { case 0u:dng_drop_str(&(v->u.v0.f0)); break; case 1u:dng_drop_t4_net_Error(&(v->u.v1.f0)); break; default: break; } memset(v, 0, sizeof *v); }
static dng_t7_Result_str__net_Error_ dng_clone_t7_Result_str__net_Error_(const dng_t7_Result_str__net_Error_* v) { dng_t7_Result_str__net_Error_ r = *v; switch (v->tag) { case 0u: r.u.v0.f0 = dng_clone_str(&(v->u.v0.f0)); break; case 1u: r.u.v1.f0 = dng_clone_t4_net_Error(&(v->u.v1.f0)); break; default: break; } return r; }
static void dng_fmt_t7_Result_str__net_Error_(dng_sb* sb, const dng_t7_Result_str__net_Error_* v) { switch (v->tag) { case 0u: dng_sb_lit(sb, "Ok", 2);dng_sb_lit(sb, "(", 1);dng_fmt_str(sb, &(v->u.v0.f0));dng_sb_lit(sb, ")", 1); break; case 1u: dng_sb_lit(sb, "Err", 3);dng_sb_lit(sb, "(", 1);dng_fmt_t4_net_Error(sb, &(v->u.v1.f0));dng_sb_lit(sb, ")", 1); break; default: break; } }
static void dng_drop_t8_Result_int__net_Error_(dng_t8_Result_int__net_Error_* v) { switch (v->tag) { case 0u: break; case 1u:dng_drop_t4_net_Error(&(v->u.v1.f0)); break; default: break; } memset(v, 0, sizeof *v); }
static dng_t8_Result_int__net_Error_ dng_clone_t8_Result_int__net_Error_(const dng_t8_Result_int__net_Error_* v) { dng_t8_Result_int__net_Error_ r = *v; switch (v->tag) { case 0u: break; case 1u: r.u.v1.f0 = dng_clone_t4_net_Error(&(v->u.v1.f0)); break; default: break; } return r; }
static void dng_fmt_t8_Result_int__net_Error_(dng_sb* sb, const dng_t8_Result_int__net_Error_* v) { switch (v->tag) { case 0u: dng_sb_lit(sb, "Ok", 2);dng_sb_lit(sb, "(", 1);dng_fmt_i64(sb, &(v->u.v0.f0));dng_sb_lit(sb, ")", 1); break; case 1u: dng_sb_lit(sb, "Err", 3);dng_sb_lit(sb, "(", 1);dng_fmt_t4_net_Error(sb, &(v->u.v1.f0));dng_sb_lit(sb, ")", 1); break; default: break; } }
static void dng_drop_t9_Option_Adt_2__(dng_t9_Option_Adt_2__* v) { switch (v->tag) { case 0u:dng_drop_t2_Result_net_Stream__net_Error_(&(v->u.v0.f0)); break; case 1u: break; default: break; } memset(v, 0, sizeof *v); }
static dng_t9_Option_Adt_2__ dng_clone_t9_Option_Adt_2__(const dng_t9_Option_Adt_2__* v) { dng_t9_Option_Adt_2__ r = *v; switch (v->tag) { case 0u: r.u.v0.f0 = dng_clone_t2_Result_net_Stream__net_Error_(&(v->u.v0.f0)); break; case 1u: break; default: break; } return r; }
static void dng_fmt_t9_Option_Adt_2__(dng_sb* sb, const dng_t9_Option_Adt_2__* v) { switch (v->tag) { case 0u: dng_sb_lit(sb, "Some", 4);dng_sb_lit(sb, "(", 1);dng_fmt_t2_Result_net_Stream__net_Error_(sb, &(v->u.v0.f0));dng_sb_lit(sb, ")", 1); break; case 1u: dng_sb_lit(sb, "None", 4); break; default: break; } }
static void dng_drop_t10__Sender_Str___Receiver_Str__(dng_t10__Sender_Str___Receiver_Str__* v) { dng_drop_tx(&(v->f0));dng_drop_rx(&(v->f1)); memset(v, 0, sizeof *v); }
static dng_t10__Sender_Str___Receiver_Str__ dng_clone_t10__Sender_Str___Receiver_Str__(const dng_t10__Sender_Str___Receiver_Str__* v) { dng_t10__Sender_Str___Receiver_Str__ r = *v; r.f0 = dng_clone_tx(&(v->f0)); r.f1 = dng_clone_rx(&(v->f1)); return r; }
static void dng_fmt_t10__Sender_Str___Receiver_Str__(dng_sb* sb, const dng_t10__Sender_Str___Receiver_Str__* v) { dng_sb_lit(sb, "(", 1);dng_fmt_tx(sb, &(v->f0));dng_sb_lit(sb, ", ", 2);dng_fmt_rx(sb, &(v->f1));dng_sb_lit(sb, ")", 1); }
static void dng_drop_t11_Option_Str_(dng_t11_Option_Str_* v) { switch (v->tag) { case 0u:dng_drop_str(&(v->u.v0.f0)); break; case 1u: break; default: break; } memset(v, 0, sizeof *v); }
static dng_t11_Option_Str_ dng_clone_t11_Option_Str_(const dng_t11_Option_Str_* v) { dng_t11_Option_Str_ r = *v; switch (v->tag) { case 0u: r.u.v0.f0 = dng_clone_str(&(v->u.v0.f0)); break; case 1u: break; default: break; } return r; }
static void dng_fmt_t11_Option_Str_(dng_sb* sb, const dng_t11_Option_Str_* v) { switch (v->tag) { case 0u: dng_sb_lit(sb, "Some", 4);dng_sb_lit(sb, "(", 1);dng_fmt_str(sb, &(v->u.v0.f0));dng_sb_lit(sb, ")", 1); break; case 1u: dng_sb_lit(sb, "None", 4); break; default: break; } }
static void dng_drop_t12__Sender_Int_U8____Receiver_Int_U8___(dng_t12__Sender_Int_U8____Receiver_Int_U8___* v) { dng_drop_tx(&(v->f0));dng_drop_rx(&(v->f1)); memset(v, 0, sizeof *v); }
static dng_t12__Sender_Int_U8____Receiver_Int_U8___ dng_clone_t12__Sender_Int_U8____Receiver_Int_U8___(const dng_t12__Sender_Int_U8____Receiver_Int_U8___* v) { dng_t12__Sender_Int_U8____Receiver_Int_U8___ r = *v; r.f0 = dng_clone_tx(&(v->f0)); r.f1 = dng_clone_rx(&(v->f1)); return r; }
static void dng_fmt_t12__Sender_Int_U8____Receiver_Int_U8___(dng_sb* sb, const dng_t12__Sender_Int_U8____Receiver_Int_U8___* v) { dng_sb_lit(sb, "(", 1);dng_fmt_tx(sb, &(v->f0));dng_sb_lit(sb, ", ", 2);dng_fmt_rx(sb, &(v->f1));dng_sb_lit(sb, ")", 1); }
static void dng_drop_t13__Sender_Adt_2____Receiver_Adt_2___(dng_t13__Sender_Adt_2____Receiver_Adt_2___* v) { dng_drop_tx(&(v->f0));dng_drop_rx(&(v->f1)); memset(v, 0, sizeof *v); }
static dng_t13__Sender_Adt_2____Receiver_Adt_2___ dng_clone_t13__Sender_Adt_2____Receiver_Adt_2___(const dng_t13__Sender_Adt_2____Receiver_Adt_2___* v) { dng_t13__Sender_Adt_2____Receiver_Adt_2___ r = *v; r.f0 = dng_clone_tx(&(v->f0)); r.f1 = dng_clone_rx(&(v->f1)); return r; }
static void dng_fmt_t13__Sender_Adt_2____Receiver_Adt_2___(dng_sb* sb, const dng_t13__Sender_Adt_2____Receiver_Adt_2___* v) { dng_sb_lit(sb, "(", 1);dng_fmt_tx(sb, &(v->f0));dng_sb_lit(sb, ", ", 2);dng_fmt_rx(sb, &(v->f1));dng_sb_lit(sb, ")", 1); }
static void dng_drop_t14__Sender_Adt_7____Receiver_Adt_7___(dng_t14__Sender_Adt_7____Receiver_Adt_7___* v) { dng_drop_tx(&(v->f0));dng_drop_rx(&(v->f1)); memset(v, 0, sizeof *v); }
static dng_t14__Sender_Adt_7____Receiver_Adt_7___ dng_clone_t14__Sender_Adt_7____Receiver_Adt_7___(const dng_t14__Sender_Adt_7____Receiver_Adt_7___* v) { dng_t14__Sender_Adt_7____Receiver_Adt_7___ r = *v; r.f0 = dng_clone_tx(&(v->f0)); r.f1 = dng_clone_rx(&(v->f1)); return r; }
static void dng_fmt_t14__Sender_Adt_7____Receiver_Adt_7___(dng_sb* sb, const dng_t14__Sender_Adt_7____Receiver_Adt_7___* v) { dng_sb_lit(sb, "(", 1);dng_fmt_tx(sb, &(v->f0));dng_sb_lit(sb, ", ", 2);dng_fmt_rx(sb, &(v->f1));dng_sb_lit(sb, ")", 1); }
static void dng_drop_t15__Sender_Adt_8____Receiver_Adt_8___(dng_t15__Sender_Adt_8____Receiver_Adt_8___* v) { dng_drop_tx(&(v->f0));dng_drop_rx(&(v->f1)); memset(v, 0, sizeof *v); }
static dng_t15__Sender_Adt_8____Receiver_Adt_8___ dng_clone_t15__Sender_Adt_8____Receiver_Adt_8___(const dng_t15__Sender_Adt_8____Receiver_Adt_8___* v) { dng_t15__Sender_Adt_8____Receiver_Adt_8___ r = *v; r.f0 = dng_clone_tx(&(v->f0)); r.f1 = dng_clone_rx(&(v->f1)); return r; }
static void dng_fmt_t15__Sender_Adt_8____Receiver_Adt_8___(dng_sb* sb, const dng_t15__Sender_Adt_8____Receiver_Adt_8___* v) { dng_sb_lit(sb, "(", 1);dng_fmt_tx(sb, &(v->f0));dng_sb_lit(sb, ", ", 2);dng_fmt_rx(sb, &(v->f1));dng_sb_lit(sb, ")", 1); }
static void dng_drop_list_str(dng_list_str* v) { for (int64_t i = 0; i < v->len; i++) dng_drop_str(&(v->data[i])); dng_free(v->data); memset(v, 0, sizeof *v); }
static dng_list_str dng_clone_list_str(const dng_list_str* v) { dng_list_str r = {0}; if (v->len > 0) { r.data = (dng_str*)dng_alloc((size_t)v->len * sizeof(dng_str)); for (int64_t i = 0; i < v->len; i++) r.data[i] = dng_clone_str(&(v->data[i])); r.len = v->len; r.cap = v->len; } return r; }
static void dng_fmt_list_str(dng_sb* sb, const dng_list_str* v) { dng_sb_byte(sb, '['); for (int64_t i = 0; i < v->len; i++) { if (i > 0) dng_sb_lit(sb, ", ", 2); dng_fmt_str(sb, &(v->data[i])); } dng_sb_byte(sb, ']'); }
static inline void dng_push_list_str(dng_list_str* l, dng_str x) { if (l->len == l->cap) l->data = (dng_str*)dng_grow(l->data, &l->cap, sizeof(dng_str)); l->data[l->len++] = x; }
static inline dng_str dng_remove_list_str(dng_list_str* l, int64_t i, const char* L) { dng_idx(i, l->len, L); dng_str r = l->data[i]; memmove(l->data + i, l->data + i + 1, (size_t)(l->len - i - 1) * sizeof(dng_str)); l->len--; return r; }
static inline void dng_insert_list_str(dng_list_str* l, int64_t i, dng_str x, const char* L) { if (i < 0 || i > l->len) dng_panic_index(i, l->len, L); if (l->len == l->cap) l->data = (dng_str*)dng_grow(l->data, &l->cap, sizeof(dng_str)); memmove(l->data + i + 1, l->data + i, (size_t)(l->len - i) * sizeof(dng_str)); l->data[i] = x; l->len++; }
static inline void dng_clear_list_str(dng_list_str* v) { for (int64_t i = 0; i < v->len; i++) dng_drop_str(&(v->data[i])); v->len = 0; }
static void dng_drop_list_char(dng_list_char* v) { dng_free(v->data); memset(v, 0, sizeof *v); }
static dng_list_char dng_clone_list_char(const dng_list_char* v) { dng_list_char r = {0}; if (v->len > 0) { r.data = (uint32_t*)dng_alloc((size_t)v->len * sizeof(uint32_t)); memcpy(r.data, v->data, (size_t)v->len * sizeof(uint32_t)); r.len = v->len; r.cap = v->len; } return r; }
static void dng_fmt_list_char(dng_sb* sb, const dng_list_char* v) { dng_sb_byte(sb, '['); for (int64_t i = 0; i < v->len; i++) { if (i > 0) dng_sb_lit(sb, ", ", 2); dng_fmt_char(sb, &(v->data[i])); } dng_sb_byte(sb, ']'); }
static inline void dng_push_list_char(dng_list_char* l, uint32_t x) { if (l->len == l->cap) l->data = (uint32_t*)dng_grow(l->data, &l->cap, sizeof(uint32_t)); l->data[l->len++] = x; }
static inline uint32_t dng_remove_list_char(dng_list_char* l, int64_t i, const char* L) { dng_idx(i, l->len, L); uint32_t r = l->data[i]; memmove(l->data + i, l->data + i + 1, (size_t)(l->len - i - 1) * sizeof(uint32_t)); l->len--; return r; }
static inline void dng_insert_list_char(dng_list_char* l, int64_t i, uint32_t x, const char* L) { if (i < 0 || i > l->len) dng_panic_index(i, l->len, L); if (l->len == l->cap) l->data = (uint32_t*)dng_grow(l->data, &l->cap, sizeof(uint32_t)); memmove(l->data + i + 1, l->data + i, (size_t)(l->len - i) * sizeof(uint32_t)); l->data[i] = x; l->len++; }
static inline void dng_clear_list_char(dng_list_char* v) { v->len = 0; }

/* functions */
static dng_t0_Option_int_ dng_f3___str_find(dng_str* l0_s, dng_str* l1_needle) {
    int64_t l2_t = 0;
    int64_t l3_i = 0;
    int64_t l4_t = 0;
    bool l5_t = 0;
    dng_t0_Option_int_ l6_t = {0};
    dng_t0_Option_int_ l7_ret = {0};
    int64_t l8_t = 0;
    dng_t0_Option_int_ l9_t = {0};
    dng_t0_Option_int_ l10_ret = {0};
    DNG_BT_ENTER("__str_find");
    l2_t = (dng_loc_p = "<std>/prelude.dng:29:13", dng_sx_find((*l0_s), (*l1_needle), ((int64_t)0LL)));
    l3_i = l2_t;
    l4_t = l3_i;
    l5_t = (l4_t < ((int64_t)0LL));
    if (l5_t) {
        l6_t = ((dng_t0_Option_int_){.tag = 1u});
        l7_ret = l6_t;
        { dng_t0_Option_int_ dng_rv = l7_ret; DNG_BT_LEAVE(); return dng_rv; }
    }
    l8_t = l3_i;
    l9_t = ((dng_t0_Option_int_){.tag = 0u, .u.v0 = {l8_t}});
    l10_ret = l9_t;
    { dng_t0_Option_int_ dng_rv = l10_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_panic_cstr("unreachable");
}

static dng_str dng_f4___str_replace(dng_str* l0_s, dng_str* l1_old, dng_str* l2_new) {
    int64_t l3_t = 0;
    bool l4_t = 0;
    int64_t l5_t = 0;
    dng_str l6_t = {0};
    dng_str l7_ret = {0};
    dng_str l8_out = {0};
    int64_t l9_pos = 0;
    int64_t l10_t = 0;
    int64_t l11_t = 0;
    int64_t l12_i = 0;
    int64_t l13_t = 0;
    bool l14_t = 0;
    int64_t l15_t = 0;
    int64_t l16_t = 0;
    dng_str l17_t = {0};
    dng_str l18_t = {0};
    dng_str l19_t = {0};
    int64_t l20_t = 0;
    int64_t l21_t = 0;
    int64_t l22_t = 0;
    int64_t l23_t = 0;
    int64_t l24_t = 0;
    dng_str l25_t = {0};
    dng_str l26_t = {0};
    dng_str l27_mv = {0};
    dng_str l28_ret = {0};
    DNG_BT_ENTER("__str_replace");
    l3_t = ((*l1_old)).len;
    l4_t = (l3_t == ((int64_t)0LL));
    if (l4_t) {
        l5_t = ((*l0_s)).len;
        l6_t = dng_str_slice((*l0_s), ((int64_t)0LL), l5_t, "<std>/prelude.dng:37:16");
        l7_ret = l6_t;
        { dng_str dng_rv = l7_ret; DNG_BT_LEAVE(); return dng_rv; }
    }
    l8_out = dng_str_lit("", 0);
    l9_pos = ((int64_t)0LL);
    for (;;) {
        l10_t = l9_pos;
        l11_t = (dng_loc_p = "<std>/prelude.dng:41:17", dng_sx_find((*l0_s), (*l1_old), l10_t));
        l12_i = l11_t;
        l13_t = l12_i;
        l14_t = (l13_t < ((int64_t)0LL));
        if (l14_t) {
            break;
        }
        l15_t = l9_pos;
        l16_t = l12_i;
        l17_t = dng_str_slice((*l0_s), l15_t, l16_t, "<std>/prelude.dng:44:16");
        l18_t = dng_str_concat(l8_out, l17_t);
        dng_drop_str(&(l8_out));
        l8_out = l18_t;
        dng_drop_str(&(l17_t));
        l19_t = dng_str_concat(l8_out, (*l2_new));
        dng_drop_str(&(l8_out));
        l8_out = l19_t;
        l20_t = l12_i;
        l21_t = ((*l1_old)).len;
        l22_t = dng_add_i64(l20_t, l21_t, "<std>/prelude.dng:46:15");
        l9_pos = l22_t;
    }
    l23_t = l9_pos;
    l24_t = ((*l0_s)).len;
    l25_t = dng_str_slice((*l0_s), l23_t, l24_t, "<std>/prelude.dng:47:12");
    l26_t = dng_str_concat(l8_out, l25_t);
    dng_drop_str(&(l8_out));
    l8_out = l26_t;
    dng_drop_str(&(l25_t));
    l27_mv = l8_out;
    l8_out = ((dng_str){0});
    l28_ret = l27_mv;
    dng_drop_str(&(l8_out));
    { dng_str dng_rv = l28_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_drop_str(&(l8_out));
    dng_panic_cstr("unreachable");
}

static dng_str dng_f5___str_to_upper(dng_str* l0_s) {
    dng_str l1_out = {0};
    dng_str* l2_r = 0;
    dng_str l3_mv = {0};
    dng_str l4_ret = {0};
    DNG_BT_ENTER("__str_to_upper");
    l1_out = dng_str_lit("", 0);
    l2_r = (&l1_out);
    (void)((dng_loc_p = "<std>/prelude.dng:53:5", dng_str_case((*l0_s), true, l2_r)));
    l3_mv = l1_out;
    l1_out = ((dng_str){0});
    l4_ret = l3_mv;
    dng_drop_str(&(l1_out));
    { dng_str dng_rv = l4_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_drop_str(&(l1_out));
    dng_panic_cstr("unreachable");
}

static dng_str dng_f6___str_to_lower(dng_str* l0_s) {
    dng_str l1_out = {0};
    dng_str* l2_r = 0;
    dng_str l3_mv = {0};
    dng_str l4_ret = {0};
    DNG_BT_ENTER("__str_to_lower");
    l1_out = dng_str_lit("", 0);
    l2_r = (&l1_out);
    (void)((dng_loc_p = "<std>/prelude.dng:59:5", dng_str_case((*l0_s), false, l2_r)));
    l3_mv = l1_out;
    l1_out = ((dng_str){0});
    l4_ret = l3_mv;
    dng_drop_str(&(l1_out));
    { dng_str dng_rv = l4_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_drop_str(&(l1_out));
    dng_panic_cstr("unreachable");
}

static dng_str dng_f7___str_repeat(dng_str* l0_s, int64_t l1_n) {
    int64_t l2_t = 0;
    bool l3_t = 0;
    dng_str l4_out = {0};
    int64_t l5_t = 0;
    int64_t l6_i = 0;
    int64_t l7_end = 0;
    bool l8_c = 0;
    int64_t l9_i = 0;
    dng_str l10_t = {0};
    dng_str l11_mv = {0};
    dng_str l12_ret = {0};
    DNG_BT_ENTER("__str_repeat");
    l2_t = l1_n;
    l3_t = (l2_t < ((int64_t)0LL));
    if (l3_t) {
        (void)(dng_panic_str(dng_str_lit("repeat: s\341\273\221 l\341\272\247n \303\242m", 22), "<std>/prelude.dng:65:9"));
    }
    l4_out = dng_str_lit("", 0);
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
        l6_i = dng_add_i64(l6_i, ((int64_t)1LL), "<std>/prelude.dng:67:5");
        l10_t = dng_str_concat(l4_out, (*l0_s));
        dng_drop_str(&(l4_out));
        l4_out = l10_t;
    }
    l11_mv = l4_out;
    l4_out = ((dng_str){0});
    l12_ret = l11_mv;
    dng_drop_str(&(l4_out));
    { dng_str dng_rv = l12_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_drop_str(&(l4_out));
    dng_panic_cstr("unreachable");
}

static int64_t dng_f8___utf8_len(uint32_t l0_c) {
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
    DNG_BT_ENTER("__utf8_len");
    l1_t = l0_c;
    l2_t = ((int64_t)dng_cast_ui((uint64_t)(l1_t), INT64_MAX, "<std>/prelude.dng:73:13"));
    l3_n = l2_t;
    l4_t = l3_n;
    l5_t = (l4_t < ((int64_t)128LL));
    if (l5_t) {
        l6_ret = ((int64_t)1LL);
        { int64_t dng_rv = l6_ret; DNG_BT_LEAVE(); return dng_rv; }
    }
    l7_t = l3_n;
    l8_t = (l7_t < ((int64_t)2048LL));
    if (l8_t) {
        l9_ret = ((int64_t)2LL);
        { int64_t dng_rv = l9_ret; DNG_BT_LEAVE(); return dng_rv; }
    }
    l10_t = l3_n;
    l11_t = (l10_t < ((int64_t)65536LL));
    if (l11_t) {
        l12_ret = ((int64_t)3LL);
        { int64_t dng_rv = l12_ret; DNG_BT_LEAVE(); return dng_rv; }
    }
    l13_ret = ((int64_t)4LL);
    { int64_t dng_rv = l13_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_panic_cstr("unreachable");
}

static dng_list_str dng_f9___str_split_whitespace(dng_str* l0_s) {
    dng_list_str l1_t = {0};
    dng_list_str l2_out = {0};
    int64_t l3_start = 0;
    int64_t l4_pos = 0;
    dng_list_char l5_t = {0};
    dng_list_char* l6_it = 0;
    int64_t l7_i = 0;
    int64_t l8_n = 0;
    bool l9_c = 0;
    uint32_t l10_c = 0;
    uint32_t l11_t = 0;
    bool l12_t = 0;
    int64_t l13_t = 0;
    bool l14_t = 0;
    dng_list_str* l15_r = 0;
    int64_t l16_t = 0;
    int64_t l17_t = 0;
    dng_str l18_t = {0};
    int64_t l19_t = 0;
    bool l20_t = 0;
    int64_t l21_t = 0;
    uint32_t l22_t = 0;
    int64_t l23_t = 0;
    int64_t l24_t = 0;
    bool l25_t = 0;
    dng_list_str* l26_r = 0;
    int64_t l27_t = 0;
    int64_t l28_t = 0;
    dng_str l29_t = {0};
    dng_list_str l30_mv = {0};
    dng_list_str l31_ret = {0};
    DNG_BT_ENTER("__str_split_whitespace");
    { dng_list_str dng_tmp1 = {0}; l1_t = dng_tmp1; }
    l2_out = l1_t;
    l3_start = ((int64_t)-1LL);
    l4_pos = ((int64_t)0LL);
    l5_t = dng_str_chars((*l0_s));
    l6_it = (&l5_t);
    l7_i = ((int64_t)0LL);
    for (;;) {
        l8_n = (&(*l6_it))->len;
        l9_c = (l7_i < l8_n);
        if (l9_c) {
        } else {
            break;
        }
        l10_c = l5_t.data[dng_idx(l7_i, l5_t.len, "<std>/prelude.dng:87:5")];
        l7_i = dng_add_i64(l7_i, ((int64_t)1LL), "<std>/prelude.dng:87:5");
        l11_t = l10_c;
        l12_t = dng_char_is_space(l11_t);
        if (l12_t) {
            l13_t = l3_start;
            l14_t = (l13_t >= ((int64_t)0LL));
            if (l14_t) {
                l15_r = (&l2_out);
                l16_t = l3_start;
                l17_t = l4_pos;
                l18_t = dng_str_slice((*l0_s), l16_t, l17_t, "<std>/prelude.dng:90:26");
                (void)(dng_push_list_str((&(*l15_r)), l18_t));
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
        l23_t = (DNG_BT_SITE("<std>/prelude.dng:94:16") dng_f8___utf8_len(l22_t));
        l4_pos = dng_add_i64(l4_pos, l23_t, "<std>/prelude.dng:94:9");
    }
    dng_drop_list_char(&(l5_t));
    l24_t = l3_start;
    l25_t = (l24_t >= ((int64_t)0LL));
    if (l25_t) {
        l26_r = (&l2_out);
        l27_t = l3_start;
        l28_t = l4_pos;
        l29_t = dng_str_slice((*l0_s), l27_t, l28_t, "<std>/prelude.dng:96:18");
        (void)(dng_push_list_str((&(*l26_r)), l29_t));
    }
    l30_mv = l2_out;
    l2_out = ((dng_list_str){0});
    l31_ret = l30_mv;
    dng_drop_list_str(&(l2_out));
    { dng_list_str dng_rv = l31_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_drop_list_str(&(l2_out));
    dng_panic_cstr("unreachable");
}

static dng_t1_Option_float_ dng_f10___str_parse_float(dng_str* l0_s) {
    double l1_v = 0;
    double* l2_r = 0;
    bool l3_t = 0;
    double l4_t = 0;
    dng_t1_Option_float_ l5_t = {0};
    dng_t1_Option_float_ l6_ret = {0};
    dng_t1_Option_float_ l7_t = {0};
    dng_t1_Option_float_ l8_ret = {0};
    DNG_BT_ENTER("__str_parse_float");
    l1_v = (0e0);
    l2_r = (&l1_v);
    l3_t = (dng_loc_p = "<std>/prelude.dng:102:8", dng_str_parse_float((*l0_s), l2_r));
    if (l3_t) {
        l4_t = l1_v;
        l5_t = ((dng_t1_Option_float_){.tag = 0u, .u.v0 = {l4_t}});
        l6_ret = l5_t;
        { dng_t1_Option_float_ dng_rv = l6_ret; DNG_BT_LEAVE(); return dng_rv; }
    }
    l7_t = ((dng_t1_Option_float_){.tag = 1u});
    l8_ret = l7_t;
    { dng_t1_Option_float_ dng_rv = l8_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_panic_cstr("unreachable");
}

static int64_t dng_f11___pad_count(dng_str* l0_s, int64_t l1_width) {
    int64_t l2_t = 0;
    dng_list_char l3_t = {0};
    dng_list_char* l4_r = 0;
    int64_t l5_t = 0;
    int64_t l6_t = 0;
    int64_t l7_ret = 0;
    DNG_BT_ENTER("__pad_count");
    l2_t = l1_width;
    l3_t = dng_str_chars((*l0_s));
    l4_r = (&l3_t);
    l5_t = (&(*l4_r))->len;
    l6_t = dng_sub_i64(l2_t, l5_t, "<std>/prelude.dng:108:12");
    l7_ret = l6_t;
    dng_drop_list_char(&(l3_t));
    { int64_t dng_rv = l7_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_panic_cstr("unreachable");
}

static dng_str dng_f12___str_pad_left(dng_str* l0_s, int64_t l1_width, uint32_t l2_fill) {
    dng_str l3_out = {0};
    int64_t l4_t = 0;
    int64_t l5_t = 0;
    int64_t l6_i = 0;
    int64_t l7_end = 0;
    bool l8_c = 0;
    int64_t l9_i = 0;
    uint32_t l10_t = 0;
    dng_str l11_t = {0};
    dng_str l12_t = {0};
    dng_str l13_t = {0};
    dng_str l14_ret = {0};
    DNG_BT_ENTER("__str_pad_left");
    l3_out = dng_str_lit("", 0);
    l4_t = l1_width;
    l5_t = (DNG_BT_SITE("<std>/prelude.dng:113:20") dng_f11___pad_count(l0_s, l4_t));
    l6_i = ((int64_t)0LL);
    l7_end = l5_t;
    for (;;) {
        l8_c = (l6_i < l7_end);
        if (l8_c) {
        } else {
            break;
        }
        l9_i = l6_i;
        l6_i = dng_add_i64(l6_i, ((int64_t)1LL), "<std>/prelude.dng:113:5");
        l10_t = l2_fill;
        { dng_sb dng_tmp1 = {0}; dng_sb_char(&dng_tmp1, l10_t); l11_t = dng_sb_finish(&dng_tmp1); }
        l12_t = dng_str_concat(l3_out, l11_t);
        dng_drop_str(&(l3_out));
        l3_out = l12_t;
        dng_drop_str(&(l11_t));
    }
    l13_t = dng_str_concat(l3_out, (*l0_s));
    l14_ret = l13_t;
    dng_drop_str(&(l3_out));
    { dng_str dng_rv = l14_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_drop_str(&(l3_out));
    dng_panic_cstr("unreachable");
}

static dng_str dng_f13___str_pad_right(dng_str* l0_s, int64_t l1_width, uint32_t l2_fill) {
    int64_t l3_t = 0;
    dng_str l4_t = {0};
    dng_str l5_out = {0};
    int64_t l6_t = 0;
    int64_t l7_t = 0;
    int64_t l8_i = 0;
    int64_t l9_end = 0;
    bool l10_c = 0;
    int64_t l11_i = 0;
    uint32_t l12_t = 0;
    dng_str l13_t = {0};
    dng_str l14_t = {0};
    dng_str l15_mv = {0};
    dng_str l16_ret = {0};
    DNG_BT_ENTER("__str_pad_right");
    l3_t = ((*l0_s)).len;
    l4_t = dng_str_slice((*l0_s), ((int64_t)0LL), l3_t, "<std>/prelude.dng:119:15");
    l5_out = l4_t;
    l6_t = l1_width;
    l7_t = (DNG_BT_SITE("<std>/prelude.dng:120:20") dng_f11___pad_count(l0_s, l6_t));
    l8_i = ((int64_t)0LL);
    l9_end = l7_t;
    for (;;) {
        l10_c = (l8_i < l9_end);
        if (l10_c) {
        } else {
            break;
        }
        l11_i = l8_i;
        l8_i = dng_add_i64(l8_i, ((int64_t)1LL), "<std>/prelude.dng:120:5");
        l12_t = l2_fill;
        { dng_sb dng_tmp1 = {0}; dng_sb_char(&dng_tmp1, l12_t); l13_t = dng_sb_finish(&dng_tmp1); }
        l14_t = dng_str_concat(l5_out, l13_t);
        dng_drop_str(&(l5_out));
        l5_out = l14_t;
        dng_drop_str(&(l13_t));
    }
    l15_mv = l5_out;
    l5_out = ((dng_str){0});
    l16_ret = l15_mv;
    dng_drop_str(&(l5_out));
    { dng_str dng_rv = l16_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_drop_str(&(l5_out));
    dng_panic_cstr("unreachable");
}

static dng_str dng_f14___list_join(dng_list_str* l0_xs, dng_str* l1_sep) {
    dng_str l2_out = {0};
    bool l3_first = 0;
    dng_list_str* l4_it = 0;
    int64_t l5_i = 0;
    int64_t l6_n = 0;
    bool l7_c = 0;
    dng_str* l8_x = 0;
    bool l9_t = 0;
    bool l10_t = 0;
    dng_str l11_t = {0};
    dng_str l12_t = {0};
    dng_str l13_mv = {0};
    dng_str l14_ret = {0};
    DNG_BT_ENTER("__list_join");
    l2_out = dng_str_lit("", 0);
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
        l8_x = (&(*l0_xs).data[dng_idx(l5_i, (*l0_xs).len, "<std>/prelude.dng:128:5")]);
        l5_i = dng_add_i64(l5_i, ((int64_t)1LL), "<std>/prelude.dng:128:5");
        l9_t = l3_first;
        l10_t = (!l9_t);
        if (l10_t) {
            l11_t = dng_str_concat(l2_out, (*l1_sep));
            dng_drop_str(&(l2_out));
            l2_out = l11_t;
        }
        l3_first = false;
        l12_t = dng_str_concat(l2_out, (*l8_x));
        dng_drop_str(&(l2_out));
        l2_out = l12_t;
    }
    l13_mv = l2_out;
    l2_out = ((dng_str){0});
    l14_ret = l13_mv;
    dng_drop_str(&(l2_out));
    { dng_str dng_rv = l14_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_drop_str(&(l2_out));
    dng_panic_cstr("unreachable");
}

static dng_chan* dng_f15_try_connect(dng_str l0_addr) {
    dng_str* l1_r = 0;
    dng_chan* l2_t = 0;
    dng_t2_Result_net_Stream__net_Error_ l3_t = {0};
    bool l4_cancelled = 0;
    dng_str l5_ret = {0};
    dng_t3_net_Stream* l6_c = 0;
    dng_str l7_ret = {0};
    dng_t4_net_Error* l8_e = 0;
    dng_str l9_ret = {0};
    dng_str l10_t = {0};
    dng_str l11_t = {0};
    dng_str l12_ret = {0};
    int64_t l13_slot = 0;
    dng_chan* l14_slot = 0;
    dng_chan* l15_slot = 0;
    dng_t10__Sender_Str___Receiver_Str__ l16_chan = {0};
    dng_chan* l17_rx = 0;
    dng_clo* l18_poll = 0;
    dng_str l19_dummy = {0};
    dng_t3_net_Stream l20_dummy = {0};
    dng_t4_net_Error l21_dummy = {0};
    DNG_BT_ENTER("try_connect");
    l1_r = (&l19_dummy);
    l2_t = ((dng_chan*)0);
    l3_t = ((dng_t2_Result_net_Stream__net_Error_){0});
    l4_cancelled = ((bool)0);
    l5_ret = ((dng_str){0});
    l6_c = (&l20_dummy);
    l7_ret = ((dng_str){0});
    l8_e = (&l21_dummy);
    l9_ret = ((dng_str){0});
    l10_t = ((dng_str){0});
    l11_t = ((dng_str){0});
    l12_ret = ((dng_str){0});
    l13_slot = ((int64_t)0);
    l15_slot = ((dng_chan*)0);
    { dng_chan* dng_tmp1 = dng_chan_new(sizeof(dng_str), dng_dropv_str); l16_chan = ((dng_t10__Sender_Str___Receiver_Str__){dng_tmp1, dng_tmp1}); }
    l14_slot = l16_chan.f0;
    l17_rx = l16_chan.f1;
    l18_poll = dng_mkclo_40(l14_slot, l0_addr, l1_r, l2_t, l3_t, l4_cancelled, l5_ret, l6_c, l7_ret, l8_e, l9_ret, l10_t, l11_t, l12_ret, l13_slot, l15_slot);
    (void)(dng_task_spawn(l18_poll, dng_poll_c));
    { dng_chan* dng_rv = l17_rx; DNG_BT_LEAVE(); return dng_rv; }
    dng_panic_cstr("unreachable");
}

static dng_chan* dng_f16_main(void) {
    dng_str l0_t = {0};
    dng_str* l1_r = 0;
    dng_t5_Result_net_Listener__net_Error_ l2_t = {0};
    dng_t4_net_Error* l3_e = 0;
    dng_str l4_t = {0};
    dng_str l5_t = {0};
    dng_t6_net_Listener* l6_l = 0;
    dng_str l7_t = {0};
    dng_str l8_addr = {0};
    dng_str l9_t = {0};
    dng_chan* l10_t = 0;
    dng_chan* l11_a = 0;
    dng_str l12_t = {0};
    dng_chan* l13_t = 0;
    dng_chan* l14_b = 0;
    dng_chan* l15_mv = 0;
    dng_str l16_t = {0};
    bool l17_cancelled = 0;
    dng_chan* l18_mv = 0;
    dng_str l19_t = {0};
    bool l20_cancelled = 0;
    dng_str l21_mv = {0};
    dng_chan* l22_t = 0;
    dng_str l23_t = {0};
    bool l24_cancelled = 0;
    int64_t l25_slot = 0;
    dng_chan* l26_slot = 0;
    dng_chan* l27_slot = 0;
    dng_chan* l28_slot = 0;
    dng_chan* l29_slot = 0;
    dng_t12__Sender_Int_U8____Receiver_Int_U8___ l30_chan = {0};
    dng_chan* l31_rx = 0;
    dng_clo* l32_poll = 0;
    dng_str l33_dummy = {0};
    dng_t4_net_Error l34_dummy = {0};
    dng_t6_net_Listener l35_dummy = {0};
    DNG_BT_ENTER("main");
    l0_t = ((dng_str){0});
    l1_r = (&l33_dummy);
    l2_t = ((dng_t5_Result_net_Listener__net_Error_){0});
    l3_e = (&l34_dummy);
    l4_t = ((dng_str){0});
    l5_t = ((dng_str){0});
    l6_l = (&l35_dummy);
    l7_t = ((dng_str){0});
    l8_addr = ((dng_str){0});
    l9_t = ((dng_str){0});
    l10_t = ((dng_chan*)0);
    l11_a = ((dng_chan*)0);
    l12_t = ((dng_str){0});
    l13_t = ((dng_chan*)0);
    l14_b = ((dng_chan*)0);
    l15_mv = ((dng_chan*)0);
    l16_t = ((dng_str){0});
    l17_cancelled = ((bool)0);
    l18_mv = ((dng_chan*)0);
    l19_t = ((dng_str){0});
    l20_cancelled = ((bool)0);
    l21_mv = ((dng_str){0});
    l22_t = ((dng_chan*)0);
    l23_t = ((dng_str){0});
    l24_cancelled = ((bool)0);
    l25_slot = ((int64_t)0);
    l27_slot = ((dng_chan*)0);
    l28_slot = ((dng_chan*)0);
    l29_slot = ((dng_chan*)0);
    { dng_chan* dng_tmp1 = dng_chan_new(sizeof(uint8_t), NULL); l30_chan = ((dng_t12__Sender_Int_U8____Receiver_Int_U8___){dng_tmp1, dng_tmp1}); }
    l26_slot = l30_chan.f0;
    l31_rx = l30_chan.f1;
    l32_poll = dng_mkclo_41(l26_slot, l0_t, l1_r, l2_t, l3_e, l4_t, l5_t, l6_l, l7_t, l8_addr, l9_t, l10_t, l11_a, l12_t, l13_t, l14_b, l15_mv, l16_t, l17_cancelled, l18_mv, l19_t, l20_cancelled, l21_mv, l22_t, l23_t, l24_cancelled, l25_slot, l27_slot, l28_slot, l29_slot);
    (void)(dng_task_spawn(l32_poll, dng_poll_c));
    { dng_chan* dng_rv = l31_rx; DNG_BT_LEAVE(); return dng_rv; }
    dng_panic_cstr("unreachable");
}

static dng_t4_net_Error dng_f26_net_to_error(int64_t l0_code, dng_str* l1_msg) {
    int64_t l2_t = 0;
    bool l3_t = 0;
    dng_t4_net_Error l4_t = {0};
    dng_t4_net_Error l5_ret = {0};
    int64_t l6_t = 0;
    bool l7_t = 0;
    dng_t4_net_Error l8_t = {0};
    dng_t4_net_Error l9_ret = {0};
    int64_t l10_t = 0;
    bool l11_t = 0;
    dng_t4_net_Error l12_t = {0};
    dng_t4_net_Error l13_ret = {0};
    int64_t l14_t = 0;
    bool l15_t = 0;
    dng_t4_net_Error l16_t = {0};
    dng_t4_net_Error l17_ret = {0};
    dng_str l18_t = {0};
    dng_t4_net_Error l19_t = {0};
    dng_t4_net_Error l20_ret = {0};
    DNG_BT_ENTER("net.to_error");
    l2_t = l0_code;
    l3_t = (l2_t == ((int64_t)1LL));
    if (l3_t) {
        l4_t = ((dng_t4_net_Error){.tag = 0u});
        l5_ret = l4_t;
        { dng_t4_net_Error dng_rv = l5_ret; DNG_BT_LEAVE(); return dng_rv; }
    } else {
        l6_t = l0_code;
        l7_t = (l6_t == ((int64_t)2LL));
        if (l7_t) {
            l8_t = ((dng_t4_net_Error){.tag = 1u});
            l9_ret = l8_t;
            { dng_t4_net_Error dng_rv = l9_ret; DNG_BT_LEAVE(); return dng_rv; }
        } else {
            l10_t = l0_code;
            l11_t = (l10_t == ((int64_t)3LL));
            if (l11_t) {
                l12_t = ((dng_t4_net_Error){.tag = 2u});
                l13_ret = l12_t;
                { dng_t4_net_Error dng_rv = l13_ret; DNG_BT_LEAVE(); return dng_rv; }
            } else {
                l14_t = l0_code;
                l15_t = (l14_t == ((int64_t)4LL));
                if (l15_t) {
                    l16_t = ((dng_t4_net_Error){.tag = 3u});
                    l17_ret = l16_t;
                    { dng_t4_net_Error dng_rv = l17_ret; DNG_BT_LEAVE(); return dng_rv; }
                }
            }
        }
    }
    l18_t = dng_clone_str(&((*l1_msg)));
    l19_t = ((dng_t4_net_Error){.tag = 4u, .u.v4 = {l18_t}});
    l20_ret = l19_t;
    { dng_t4_net_Error dng_rv = l20_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_panic_cstr("unreachable");
}

static dng_t5_Result_net_Listener__net_Error_ dng_f27_net_listen(dng_str* l0_addr) {
    int64_t l1_fd = 0;
    dng_str l2_msg = {0};
    int64_t* l3_r = 0;
    dng_str* l4_r = 0;
    int64_t l5_t = 0;
    int64_t l6_r = 0;
    int64_t l7_t = 0;
    bool l8_t = 0;
    int64_t l9_t = 0;
    dng_str* l10_r = 0;
    dng_t4_net_Error l11_t = {0};
    dng_t5_Result_net_Listener__net_Error_ l12_t = {0};
    dng_t5_Result_net_Listener__net_Error_ l13_ret = {0};
    int64_t l14_t = 0;
    dng_t6_net_Listener l15_t = {0};
    dng_t5_Result_net_Listener__net_Error_ l16_t = {0};
    dng_t5_Result_net_Listener__net_Error_ l17_ret = {0};
    DNG_BT_ENTER("net.listen");
    l1_fd = ((int64_t)-1LL);
    l2_msg = dng_str_lit("", 0);
    l3_r = (&l1_fd);
    l4_r = (&l2_msg);
    l5_t = (dng_loc_p = "<std>/net.dng:85:13", dng_net_listen((*l0_addr), l3_r, l4_r));
    l6_r = l5_t;
    l7_t = l6_r;
    l8_t = (l7_t != ((int64_t)0LL));
    if (l8_t) {
        l9_t = l6_r;
        l10_r = (&l2_msg);
        l11_t = (DNG_BT_SITE("<std>/net.dng:87:20") dng_f26_net_to_error(l9_t, l10_r));
        l12_t = ((dng_t5_Result_net_Listener__net_Error_){.tag = 1u, .u.v1 = {l11_t}});
        l13_ret = l12_t;
        dng_drop_str(&(l2_msg));
        { dng_t5_Result_net_Listener__net_Error_ dng_rv = l13_ret; DNG_BT_LEAVE(); return dng_rv; }
    }
    l14_t = l1_fd;
    l15_t = ((dng_t6_net_Listener){l14_t});
    l16_t = ((dng_t5_Result_net_Listener__net_Error_){.tag = 0u, .u.v0 = {l15_t}});
    l17_ret = l16_t;
    dng_drop_str(&(l2_msg));
    { dng_t5_Result_net_Listener__net_Error_ dng_rv = l17_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_drop_str(&(l2_msg));
    dng_panic_cstr("unreachable");
}

static dng_chan* dng_f28_net_accept_fd(int64_t l0_fd) {
    int64_t l1_s = 0;
    dng_str l2_msg = {0};
    int64_t l3_t = 0;
    int64_t* l4_r = 0;
    dng_str* l5_r = 0;
    int64_t l6_t = 0;
    int64_t l7_r = 0;
    int64_t l8_t = 0;
    bool l9_t = 0;
    int64_t l10_t = 0;
    dng_t3_net_Stream l11_t = {0};
    dng_t2_Result_net_Stream__net_Error_ l12_t = {0};
    dng_t2_Result_net_Stream__net_Error_ l13_ret = {0};
    int64_t l14_t = 0;
    bool l15_t = 0;
    int64_t l16_t = 0;
    dng_str* l17_r = 0;
    dng_t4_net_Error l18_t = {0};
    dng_t2_Result_net_Stream__net_Error_ l19_t = {0};
    dng_t2_Result_net_Stream__net_Error_ l20_ret = {0};
    int64_t l21_t = 0;
    dng_chan* l22_t = 0;
    int64_t l23_t = 0;
    bool l24_cancelled = 0;
    dng_t2_Result_net_Stream__net_Error_ l25_ret = {0};
    dng_t4_net_Error l26_t = {0};
    dng_t2_Result_net_Stream__net_Error_ l27_t = {0};
    dng_t2_Result_net_Stream__net_Error_ l28_ret = {0};
    int64_t l29_slot = 0;
    dng_chan* l30_slot = 0;
    dng_chan* l31_slot = 0;
    dng_t13__Sender_Adt_2____Receiver_Adt_2___ l32_chan = {0};
    dng_chan* l33_rx = 0;
    dng_clo* l34_poll = 0;
    int64_t l35_dummy = 0;
    dng_str l36_dummy = {0};
    dng_str l37_dummy = {0};
    DNG_BT_ENTER("net.accept_fd");
    l1_s = ((int64_t)0);
    l2_msg = ((dng_str){0});
    l3_t = ((int64_t)0);
    l4_r = (&l35_dummy);
    l5_r = (&l36_dummy);
    l6_t = ((int64_t)0);
    l7_r = ((int64_t)0);
    l8_t = ((int64_t)0);
    l9_t = ((bool)0);
    l10_t = ((int64_t)0);
    l11_t = ((dng_t3_net_Stream){0});
    l12_t = ((dng_t2_Result_net_Stream__net_Error_){0});
    l13_ret = ((dng_t2_Result_net_Stream__net_Error_){0});
    l14_t = ((int64_t)0);
    l15_t = ((bool)0);
    l16_t = ((int64_t)0);
    l17_r = (&l37_dummy);
    l18_t = ((dng_t4_net_Error){0});
    l19_t = ((dng_t2_Result_net_Stream__net_Error_){0});
    l20_ret = ((dng_t2_Result_net_Stream__net_Error_){0});
    l21_t = ((int64_t)0);
    l22_t = ((dng_chan*)0);
    l23_t = ((int64_t)0);
    l24_cancelled = ((bool)0);
    l25_ret = ((dng_t2_Result_net_Stream__net_Error_){0});
    l26_t = ((dng_t4_net_Error){0});
    l27_t = ((dng_t2_Result_net_Stream__net_Error_){0});
    l28_ret = ((dng_t2_Result_net_Stream__net_Error_){0});
    l29_slot = ((int64_t)0);
    l31_slot = ((dng_chan*)0);
    { dng_chan* dng_tmp1 = dng_chan_new(sizeof(dng_t2_Result_net_Stream__net_Error_), dng_dropv_t2_Result_net_Stream__net_Error_); l32_chan = ((dng_t13__Sender_Adt_2____Receiver_Adt_2___){dng_tmp1, dng_tmp1}); }
    l30_slot = l32_chan.f0;
    l33_rx = l32_chan.f1;
    l34_poll = dng_mkclo_42(l30_slot, l0_fd, l1_s, l2_msg, l3_t, l4_r, l5_r, l6_t, l7_r, l8_t, l9_t, l10_t, l11_t, l12_t, l13_ret, l14_t, l15_t, l16_t, l17_r, l18_t, l19_t, l20_ret, l21_t, l22_t, l23_t, l24_cancelled, l25_ret, l26_t, l27_t, l28_ret, l29_slot, l31_slot);
    (void)(dng_task_spawn(l34_poll, dng_poll_c));
    { dng_chan* dng_rv = l33_rx; DNG_BT_LEAVE(); return dng_rv; }
    dng_panic_cstr("unreachable");
}

static dng_chan* dng_f29_net_connect_addr(dng_str l0_addr) {
    int64_t l1_fd = 0;
    dng_str l2_msg = {0};
    int64_t* l3_r = 0;
    dng_str* l4_r = 0;
    int64_t l5_t = 0;
    int64_t l6_r = 0;
    int64_t l7_t = 0;
    bool l8_t = 0;
    int64_t l9_t = 0;
    dng_chan* l10_t = 0;
    int64_t l11_t = 0;
    bool l12_cancelled = 0;
    dng_t2_Result_net_Stream__net_Error_ l13_ret = {0};
    int64_t l14_t = 0;
    dng_str* l15_r = 0;
    int64_t l16_t = 0;
    int64_t l17_t = 0;
    bool l18_t = 0;
    int64_t l19_t = 0;
    bool l20_t = 0;
    int64_t l21_t = 0;
    int64_t l22_t = 0;
    dng_str* l23_r = 0;
    dng_t4_net_Error l24_t = {0};
    dng_t2_Result_net_Stream__net_Error_ l25_t = {0};
    dng_t2_Result_net_Stream__net_Error_ l26_ret = {0};
    int64_t l27_t = 0;
    dng_t3_net_Stream l28_t = {0};
    dng_t2_Result_net_Stream__net_Error_ l29_t = {0};
    dng_t2_Result_net_Stream__net_Error_ l30_ret = {0};
    int64_t l31_slot = 0;
    dng_chan* l32_slot = 0;
    dng_chan* l33_slot = 0;
    dng_t13__Sender_Adt_2____Receiver_Adt_2___ l34_chan = {0};
    dng_chan* l35_rx = 0;
    dng_clo* l36_poll = 0;
    int64_t l37_dummy = 0;
    dng_str l38_dummy = {0};
    dng_str l39_dummy = {0};
    dng_str l40_dummy = {0};
    DNG_BT_ENTER("net.connect_addr");
    l1_fd = ((int64_t)0);
    l2_msg = ((dng_str){0});
    l3_r = (&l37_dummy);
    l4_r = (&l38_dummy);
    l5_t = ((int64_t)0);
    l6_r = ((int64_t)0);
    l7_t = ((int64_t)0);
    l8_t = ((bool)0);
    l9_t = ((int64_t)0);
    l10_t = ((dng_chan*)0);
    l11_t = ((int64_t)0);
    l12_cancelled = ((bool)0);
    l13_ret = ((dng_t2_Result_net_Stream__net_Error_){0});
    l14_t = ((int64_t)0);
    l15_r = (&l39_dummy);
    l16_t = ((int64_t)0);
    l17_t = ((int64_t)0);
    l18_t = ((bool)0);
    l19_t = ((int64_t)0);
    l20_t = ((bool)0);
    l21_t = ((int64_t)0);
    l22_t = ((int64_t)0);
    l23_r = (&l40_dummy);
    l24_t = ((dng_t4_net_Error){0});
    l25_t = ((dng_t2_Result_net_Stream__net_Error_){0});
    l26_ret = ((dng_t2_Result_net_Stream__net_Error_){0});
    l27_t = ((int64_t)0);
    l28_t = ((dng_t3_net_Stream){0});
    l29_t = ((dng_t2_Result_net_Stream__net_Error_){0});
    l30_ret = ((dng_t2_Result_net_Stream__net_Error_){0});
    l31_slot = ((int64_t)0);
    l33_slot = ((dng_chan*)0);
    { dng_chan* dng_tmp1 = dng_chan_new(sizeof(dng_t2_Result_net_Stream__net_Error_), dng_dropv_t2_Result_net_Stream__net_Error_); l34_chan = ((dng_t13__Sender_Adt_2____Receiver_Adt_2___){dng_tmp1, dng_tmp1}); }
    l32_slot = l34_chan.f0;
    l35_rx = l34_chan.f1;
    l36_poll = dng_mkclo_43(l32_slot, l0_addr, l1_fd, l2_msg, l3_r, l4_r, l5_t, l6_r, l7_t, l8_t, l9_t, l10_t, l11_t, l12_cancelled, l13_ret, l14_t, l15_r, l16_t, l17_t, l18_t, l19_t, l20_t, l21_t, l22_t, l23_r, l24_t, l25_t, l26_ret, l27_t, l28_t, l29_t, l30_ret, l31_slot, l33_slot);
    (void)(dng_task_spawn(l36_poll, dng_poll_c));
    { dng_chan* dng_rv = l35_rx; DNG_BT_LEAVE(); return dng_rv; }
    dng_panic_cstr("unreachable");
}

static dng_chan* dng_f30_net_connect(dng_str* l0_addr) {
    dng_str l1_t = {0};
    dng_chan* l2_t = 0;
    dng_chan* l3_ret = 0;
    DNG_BT_ENTER("net.connect");
    l1_t = dng_clone_str(&((*l0_addr)));
    l2_t = (DNG_BT_SITE("<std>/net.dng:119:12") dng_f29_net_connect_addr(l1_t));
    l3_ret = l2_t;
    { dng_chan* dng_rv = l3_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_panic_cstr("unreachable");
}

static dng_chan* dng_f31_net_read_fd(int64_t l0_fd, int64_t l1_max) {
    dng_str l2_out = {0};
    dng_str l3_msg = {0};
    int64_t l4_t = 0;
    int64_t l5_t = 0;
    dng_str* l6_r = 0;
    dng_str* l7_r = 0;
    int64_t l8_t = 0;
    int64_t l9_r = 0;
    int64_t l10_t = 0;
    bool l11_t = 0;
    dng_str l12_t = {0};
    dng_t7_Result_str__net_Error_ l13_t = {0};
    dng_t7_Result_str__net_Error_ l14_ret = {0};
    int64_t l15_t = 0;
    bool l16_t = 0;
    int64_t l17_t = 0;
    dng_str* l18_r = 0;
    dng_t4_net_Error l19_t = {0};
    dng_t7_Result_str__net_Error_ l20_t = {0};
    dng_t7_Result_str__net_Error_ l21_ret = {0};
    int64_t l22_t = 0;
    dng_chan* l23_t = 0;
    int64_t l24_t = 0;
    bool l25_cancelled = 0;
    dng_t7_Result_str__net_Error_ l26_ret = {0};
    dng_t4_net_Error l27_t = {0};
    dng_t7_Result_str__net_Error_ l28_t = {0};
    dng_t7_Result_str__net_Error_ l29_ret = {0};
    int64_t l30_slot = 0;
    dng_chan* l31_slot = 0;
    dng_chan* l32_slot = 0;
    dng_t14__Sender_Adt_7____Receiver_Adt_7___ l33_chan = {0};
    dng_chan* l34_rx = 0;
    dng_clo* l35_poll = 0;
    dng_str l36_dummy = {0};
    dng_str l37_dummy = {0};
    dng_str l38_dummy = {0};
    DNG_BT_ENTER("net.read_fd");
    l2_out = ((dng_str){0});
    l3_msg = ((dng_str){0});
    l4_t = ((int64_t)0);
    l5_t = ((int64_t)0);
    l6_r = (&l36_dummy);
    l7_r = (&l37_dummy);
    l8_t = ((int64_t)0);
    l9_r = ((int64_t)0);
    l10_t = ((int64_t)0);
    l11_t = ((bool)0);
    l12_t = ((dng_str){0});
    l13_t = ((dng_t7_Result_str__net_Error_){0});
    l14_ret = ((dng_t7_Result_str__net_Error_){0});
    l15_t = ((int64_t)0);
    l16_t = ((bool)0);
    l17_t = ((int64_t)0);
    l18_r = (&l38_dummy);
    l19_t = ((dng_t4_net_Error){0});
    l20_t = ((dng_t7_Result_str__net_Error_){0});
    l21_ret = ((dng_t7_Result_str__net_Error_){0});
    l22_t = ((int64_t)0);
    l23_t = ((dng_chan*)0);
    l24_t = ((int64_t)0);
    l25_cancelled = ((bool)0);
    l26_ret = ((dng_t7_Result_str__net_Error_){0});
    l27_t = ((dng_t4_net_Error){0});
    l28_t = ((dng_t7_Result_str__net_Error_){0});
    l29_ret = ((dng_t7_Result_str__net_Error_){0});
    l30_slot = ((int64_t)0);
    l32_slot = ((dng_chan*)0);
    { dng_chan* dng_tmp1 = dng_chan_new(sizeof(dng_t7_Result_str__net_Error_), dng_dropv_t7_Result_str__net_Error_); l33_chan = ((dng_t14__Sender_Adt_7____Receiver_Adt_7___){dng_tmp1, dng_tmp1}); }
    l31_slot = l33_chan.f0;
    l34_rx = l33_chan.f1;
    l35_poll = dng_mkclo_44(l31_slot, l0_fd, l1_max, l2_out, l3_msg, l4_t, l5_t, l6_r, l7_r, l8_t, l9_r, l10_t, l11_t, l12_t, l13_t, l14_ret, l15_t, l16_t, l17_t, l18_r, l19_t, l20_t, l21_ret, l22_t, l23_t, l24_t, l25_cancelled, l26_ret, l27_t, l28_t, l29_ret, l30_slot, l32_slot);
    (void)(dng_task_spawn(l35_poll, dng_poll_c));
    { dng_chan* dng_rv = l34_rx; DNG_BT_LEAVE(); return dng_rv; }
    dng_panic_cstr("unreachable");
}

static dng_chan* dng_f32_net_write_fd(int64_t l0_fd, dng_str l1_data) {
    int64_t l2_off = 0;
    int64_t l3_t = 0;
    int64_t l4_total = 0;
    int64_t l5_t = 0;
    int64_t l6_t = 0;
    bool l7_t = 0;
    int64_t l8_n = 0;
    dng_str l9_msg = {0};
    int64_t l10_t = 0;
    int64_t l11_t = 0;
    int64_t* l12_r = 0;
    dng_str* l13_r = 0;
    int64_t l14_t = 0;
    int64_t l15_r = 0;
    int64_t l16_t = 0;
    bool l17_t = 0;
    int64_t l18_t = 0;
    int64_t l19_t = 0;
    bool l20_t = 0;
    int64_t l21_t = 0;
    dng_chan* l22_t = 0;
    int64_t l23_t = 0;
    bool l24_cancelled = 0;
    dng_t8_Result_int__net_Error_ l25_ret = {0};
    int64_t l26_t = 0;
    dng_str* l27_r = 0;
    dng_t4_net_Error l28_t = {0};
    dng_t8_Result_int__net_Error_ l29_t = {0};
    dng_t8_Result_int__net_Error_ l30_ret = {0};
    int64_t l31_t = 0;
    dng_t8_Result_int__net_Error_ l32_t = {0};
    dng_t8_Result_int__net_Error_ l33_ret = {0};
    int64_t l34_slot = 0;
    dng_chan* l35_slot = 0;
    dng_chan* l36_slot = 0;
    dng_t15__Sender_Adt_8____Receiver_Adt_8___ l37_chan = {0};
    dng_chan* l38_rx = 0;
    dng_clo* l39_poll = 0;
    int64_t l40_dummy = 0;
    dng_str l41_dummy = {0};
    dng_str l42_dummy = {0};
    DNG_BT_ENTER("net.write_fd");
    l2_off = ((int64_t)0);
    l3_t = ((int64_t)0);
    l4_total = ((int64_t)0);
    l5_t = ((int64_t)0);
    l6_t = ((int64_t)0);
    l7_t = ((bool)0);
    l8_n = ((int64_t)0);
    l9_msg = ((dng_str){0});
    l10_t = ((int64_t)0);
    l11_t = ((int64_t)0);
    l12_r = (&l40_dummy);
    l13_r = (&l41_dummy);
    l14_t = ((int64_t)0);
    l15_r = ((int64_t)0);
    l16_t = ((int64_t)0);
    l17_t = ((bool)0);
    l18_t = ((int64_t)0);
    l19_t = ((int64_t)0);
    l20_t = ((bool)0);
    l21_t = ((int64_t)0);
    l22_t = ((dng_chan*)0);
    l23_t = ((int64_t)0);
    l24_cancelled = ((bool)0);
    l25_ret = ((dng_t8_Result_int__net_Error_){0});
    l26_t = ((int64_t)0);
    l27_r = (&l42_dummy);
    l28_t = ((dng_t4_net_Error){0});
    l29_t = ((dng_t8_Result_int__net_Error_){0});
    l30_ret = ((dng_t8_Result_int__net_Error_){0});
    l31_t = ((int64_t)0);
    l32_t = ((dng_t8_Result_int__net_Error_){0});
    l33_ret = ((dng_t8_Result_int__net_Error_){0});
    l34_slot = ((int64_t)0);
    l36_slot = ((dng_chan*)0);
    { dng_chan* dng_tmp1 = dng_chan_new(sizeof(dng_t8_Result_int__net_Error_), dng_dropv_t8_Result_int__net_Error_); l37_chan = ((dng_t15__Sender_Adt_8____Receiver_Adt_8___){dng_tmp1, dng_tmp1}); }
    l35_slot = l37_chan.f0;
    l38_rx = l37_chan.f1;
    l39_poll = dng_mkclo_45(l35_slot, l0_fd, l1_data, l2_off, l3_t, l4_total, l5_t, l6_t, l7_t, l8_n, l9_msg, l10_t, l11_t, l12_r, l13_r, l14_t, l15_r, l16_t, l17_t, l18_t, l19_t, l20_t, l21_t, l22_t, l23_t, l24_cancelled, l25_ret, l26_t, l27_r, l28_t, l29_t, l30_ret, l31_t, l32_t, l33_ret, l34_slot, l36_slot);
    (void)(dng_task_spawn(l39_poll, dng_poll_c));
    { dng_chan* dng_rv = l38_rx; DNG_BT_LEAVE(); return dng_rv; }
    dng_panic_cstr("unreachable");
}

static dng_str dng_f33_net_Error_text(dng_t4_net_Error* l0_self) {
    dng_str l1_ret = {0};
    dng_str l2_ret = {0};
    dng_str l3_ret = {0};
    dng_str l4_ret = {0};
    dng_str* l5_m = 0;
    dng_str l6_t = {0};
    dng_str l7_ret = {0};
    DNG_BT_ENTER("net.Error.text");
    { uint32_t dng_tmp1 = (*l0_self).tag;
    if (dng_tmp1 == 0u) {
        l1_ret = dng_str_lit("k\341\272\277t n\341\273\221i b\341\273\213 t\341\273\253 ch\341\273\221i", 28);
        { dng_str dng_rv = l1_ret; DNG_BT_LEAVE(); return dng_rv; }
    } else if (dng_tmp1 == 1u) {
        l2_ret = dng_str_lit("\304\221\341\273\213a ch\341\273\211 \304\221ang \304\221\306\260\341\273\243c d\303\271ng", 33);
        { dng_str dng_rv = l2_ret; DNG_BT_LEAVE(); return dng_rv; }
    } else if (dng_tmp1 == 2u) {
        l3_ret = dng_str_lit("k\341\272\277t n\341\273\221i \304\221\303\243 \304\221\303\263ng", 23);
        { dng_str dng_rv = l3_ret; DNG_BT_LEAVE(); return dng_rv; }
    } else if (dng_tmp1 == 3u) {
        l4_ret = dng_str_lit("h\341\272\277t th\341\273\235i gian ch\341\273\235", 23);
        { dng_str dng_rv = l4_ret; DNG_BT_LEAVE(); return dng_rv; }
    } else if (dng_tmp1 == 4u) {
        l5_m = (&(*l0_self).u.v4.f0);
        { dng_sb dng_tmp2 = {0}; dng_sb_lit(&dng_tmp2, "l\341\273\227i m\341\272\241ng: ", 14); dng_sb_str(&dng_tmp2, (*l5_m)); l6_t = dng_sb_finish(&dng_tmp2); }
        l7_ret = l6_t;
        { dng_str dng_rv = l7_ret; DNG_BT_LEAVE(); return dng_rv; }
    } else {
        (void)(dng_panic_str(dng_str_lit("unreachable", 11), NULL));
    } }
    dng_panic_cstr("unreachable");
}

static dng_str dng_f34_net_Listener_local_addr(dng_t6_net_Listener* l0_self) {
    dng_str l1_out = {0};
    int64_t l2_t = 0;
    dng_str* l3_r = 0;
    dng_str l4_mv = {0};
    dng_str l5_ret = {0};
    DNG_BT_ENTER("net.Listener.local_addr");
    l1_out = dng_str_lit("", 0);
    l2_t = (*l0_self).f0;
    l3_r = (&l1_out);
    (void)((dng_loc_p = "<std>/net.dng:154:9", dng_net_local_addr(l2_t, l3_r)));
    l4_mv = l1_out;
    l1_out = ((dng_str){0});
    l5_ret = l4_mv;
    dng_drop_str(&(l1_out));
    { dng_str dng_rv = l5_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_drop_str(&(l1_out));
    dng_panic_cstr("unreachable");
}

static dng_chan* dng_f35_net_Listener_accept(dng_t6_net_Listener* l0_self) {
    int64_t l1_t = 0;
    dng_chan* l2_t = 0;
    dng_chan* l3_ret = 0;
    DNG_BT_ENTER("net.Listener.accept");
    l1_t = (*l0_self).f0;
    l2_t = (DNG_BT_SITE("<std>/net.dng:159:16") dng_f28_net_accept_fd(l1_t));
    l3_ret = l2_t;
    { dng_chan* dng_rv = l3_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_panic_cstr("unreachable");
}

static void dng_f36_net_Listener_close(dng_t6_net_Listener* l0_self) {
    int64_t l1_t = 0;
    DNG_BT_ENTER("net.Listener.close");
    l1_t = (*l0_self).f0;
    (void)((dng_loc_p = "<std>/net.dng:163:9", dng_net_close(l1_t)));
    DNG_BT_LEAVE();
}

static dng_chan* dng_f37_net_Stream_read(dng_t3_net_Stream* l0_self, int64_t l1_max) {
    int64_t l2_t = 0;
    int64_t l3_t = 0;
    dng_chan* l4_t = 0;
    dng_chan* l5_ret = 0;
    DNG_BT_ENTER("net.Stream.read");
    l2_t = (*l0_self).f0;
    l3_t = l1_max;
    l4_t = (DNG_BT_SITE("<std>/net.dng:168:16") dng_f31_net_read_fd(l2_t, l3_t));
    l5_ret = l4_t;
    { dng_chan* dng_rv = l5_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_panic_cstr("unreachable");
}

static dng_chan* dng_f38_net_Stream_write(dng_t3_net_Stream* l0_self, dng_str* l1_data) {
    int64_t l2_t = 0;
    dng_str l3_t = {0};
    dng_chan* l4_t = 0;
    dng_chan* l5_ret = 0;
    DNG_BT_ENTER("net.Stream.write");
    l2_t = (*l0_self).f0;
    l3_t = dng_clone_str(&((*l1_data)));
    l4_t = (DNG_BT_SITE("<std>/net.dng:172:16") dng_f32_net_write_fd(l2_t, l3_t));
    l5_ret = l4_t;
    { dng_chan* dng_rv = l5_ret; DNG_BT_LEAVE(); return dng_rv; }
    dng_panic_cstr("unreachable");
}

static void dng_f39_net_Stream_close(dng_t3_net_Stream* l0_self) {
    int64_t l1_t = 0;
    DNG_BT_ENTER("net.Stream.close");
    l1_t = (*l0_self).f0;
    (void)((dng_loc_p = "<std>/net.dng:176:9", dng_net_close(l1_t)));
    DNG_BT_LEAVE();
}

static bool dng_f40_try_connect(void** dng_env) {
    dng_str* l0_addr = 0;
    dng_str** l1_r = 0;
    dng_chan** l2_t = 0;
    dng_t2_Result_net_Stream__net_Error_* l3_t = 0;
    bool* l4_cancelled = 0;
    dng_str* l5_ret = 0;
    dng_t3_net_Stream** l6_c = 0;
    dng_str* l7_ret = 0;
    dng_t4_net_Error** l8_e = 0;
    dng_str* l9_ret = 0;
    dng_str* l10_t = 0;
    dng_str* l11_t = 0;
    dng_str* l12_ret = 0;
    int64_t* l13_state = 0;
    dng_chan** l14_tx = 0;
    dng_chan** l15_fut = 0;
    bool l16_cancelled = 0;
    dng_t9_Option_Adt_2__ l17_o = {0};
    bool l18_is_state = 0;
    DNG_BT_ENTER("try_connect");
    l14_tx = (dng_chan**)dng_env[0];
    l0_addr = (dng_str*)dng_env[1];
    l1_r = (dng_str**)dng_env[2];
    l2_t = (dng_chan**)dng_env[3];
    l3_t = (dng_t2_Result_net_Stream__net_Error_*)dng_env[4];
    l4_cancelled = (bool*)dng_env[5];
    l5_ret = (dng_str*)dng_env[6];
    l6_c = (dng_t3_net_Stream**)dng_env[7];
    l7_ret = (dng_str*)dng_env[8];
    l8_e = (dng_t4_net_Error**)dng_env[9];
    l9_ret = (dng_str*)dng_env[10];
    l10_t = (dng_str*)dng_env[11];
    l11_t = (dng_str*)dng_env[12];
    l12_ret = (dng_str*)dng_env[13];
    l13_state = (int64_t*)dng_env[14];
    l15_fut = (dng_chan**)dng_env[15];
    for (;;) {
        l18_is_state = ((*l13_state) == ((int64_t)0LL));
        if (l18_is_state) {
            (*l1_r) = (&(*l0_addr));
            (*l2_t) = (DNG_BT_SITE("a56_net_refused.dng:7:17") dng_f30_net_connect((*l1_r)));
            (*l15_fut) = (*l2_t);
            (*l2_t) = ((dng_chan*)0);
            (*l13_state) = ((int64_t)1LL);
            continue;
        }
        l18_is_state = ((*l13_state) == ((int64_t)1LL));
        if (l18_is_state) {
            (void)(dng_task_wait((*l15_fut)));
            (*l13_state) = ((int64_t)2LL);
            { bool dng_rv = false; DNG_BT_LEAVE(); return dng_rv; }
        }
        l18_is_state = ((*l13_state) == ((int64_t)2LL));
        if (l18_is_state) {
            l16_cancelled = dng_task_cancelled();
            if (l16_cancelled) {
                (*l3_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                dng_drop_rx(&((*l15_fut)));
                (*l15_fut) = ((dng_chan*)0);
                (*l13_state) = ((int64_t)3LL);
                continue;
            }
            { dng_t2_Result_net_Stream__net_Error_ dng_tmp2 = ((dng_t2_Result_net_Stream__net_Error_){0}); dng_t9_Option_Adt_2__ dng_tmp1 = dng_chan_try_recv((*l15_fut), &dng_tmp2) ? ((dng_t9_Option_Adt_2__){.tag = 0u, .u.v0 = {dng_tmp2}}) : ((dng_t9_Option_Adt_2__){.tag = 1u}); l17_o = dng_tmp1; }
            { uint32_t dng_tmp3 = l17_o.tag;
            if (dng_tmp3 == 0u) {
                (*l3_t) = l17_o.u.v0.f0;
                dng_drop_rx(&((*l15_fut)));
                (*l15_fut) = ((dng_chan*)0);
                (*l13_state) = ((int64_t)3LL);
                continue;
            } else {
                (*l13_state) = ((int64_t)1LL);
                continue;
            } }
        }
        l18_is_state = ((*l13_state) == ((int64_t)3LL));
        if (l18_is_state) {
            (*l4_cancelled) = dng_task_cancelled();
            if ((*l4_cancelled)) {
                dng_drop_t2_Result_net_Stream__net_Error_(&((*l3_t)));
                dng_drop_str(&((*l0_addr)));
                (*l5_ret) = ((dng_str){0});
                { dng_str dng_tmp4 = (*l5_ret); dng_chan_send((*l14_tx), &dng_tmp4); (void)(0); }
                (*l0_addr) = ((dng_str){0});
                (*l2_t) = ((dng_chan*)0);
                (*l3_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l5_ret) = ((dng_str){0});
                (*l7_ret) = ((dng_str){0});
                (*l9_ret) = ((dng_str){0});
                (*l10_t) = ((dng_str){0});
                (*l11_t) = ((dng_str){0});
                (*l12_ret) = ((dng_str){0});
                { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            }
            { uint32_t dng_tmp5 = (*l3_t).tag;
            if (dng_tmp5 == 0u) {
                (*l6_c) = (&(*l3_t).u.v0.f0);
                (void)((DNG_BT_SITE("a56_net_refused.dng:9:13") dng_f39_net_Stream_close((*l6_c))));
                (*l7_ret) = dng_str_lit("k\341\272\277t n\341\273\221i \304\221\306\260\341\273\243c\?", 21);
                dng_drop_t2_Result_net_Stream__net_Error_(&((*l3_t)));
                dng_drop_str(&((*l0_addr)));
                { dng_str dng_tmp6 = (*l7_ret); dng_chan_send((*l14_tx), &dng_tmp6); (void)(0); }
                (*l0_addr) = ((dng_str){0});
                (*l2_t) = ((dng_chan*)0);
                (*l3_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l5_ret) = ((dng_str){0});
                (*l7_ret) = ((dng_str){0});
                (*l9_ret) = ((dng_str){0});
                (*l10_t) = ((dng_str){0});
                (*l11_t) = ((dng_str){0});
                (*l12_ret) = ((dng_str){0});
                { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            } else if (dng_tmp5 == 1u) {
                (*l8_e) = (&(*l3_t).u.v1.f0);
                { uint32_t dng_tmp7 = (*(*l8_e)).tag;
                if (dng_tmp7 == 0u) {
                    (*l9_ret) = dng_str_lit("t\341\273\253 ch\341\273\221i", 11);
                    dng_drop_t2_Result_net_Stream__net_Error_(&((*l3_t)));
                    dng_drop_str(&((*l0_addr)));
                    { dng_str dng_tmp8 = (*l9_ret); dng_chan_send((*l14_tx), &dng_tmp8); (void)(0); }
                    (*l0_addr) = ((dng_str){0});
                    (*l2_t) = ((dng_chan*)0);
                    (*l3_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                    (*l5_ret) = ((dng_str){0});
                    (*l7_ret) = ((dng_str){0});
                    (*l9_ret) = ((dng_str){0});
                    (*l10_t) = ((dng_str){0});
                    (*l11_t) = ((dng_str){0});
                    (*l12_ret) = ((dng_str){0});
                    { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
                } else {
                    (*l10_t) = (DNG_BT_SITE("a56_net_refused.dng:14:44") dng_f33_net_Error_text((*l8_e)));
                    (*l11_t) = dng_str_concat(dng_str_lit("l\341\273\227i kh\303\241c: ", 13), (*l10_t));
                    (*l12_ret) = (*l11_t);
                    dng_drop_str(&((*l10_t)));
                    dng_drop_t2_Result_net_Stream__net_Error_(&((*l3_t)));
                    dng_drop_str(&((*l0_addr)));
                    { dng_str dng_tmp9 = (*l12_ret); dng_chan_send((*l14_tx), &dng_tmp9); (void)(0); }
                    (*l0_addr) = ((dng_str){0});
                    (*l2_t) = ((dng_chan*)0);
                    (*l3_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                    (*l5_ret) = ((dng_str){0});
                    (*l7_ret) = ((dng_str){0});
                    (*l9_ret) = ((dng_str){0});
                    (*l10_t) = ((dng_str){0});
                    (*l11_t) = ((dng_str){0});
                    (*l12_ret) = ((dng_str){0});
                    { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
                } }
            } else {
                (void)(dng_panic_str(dng_str_lit("unreachable", 11), NULL));
            } }
            dng_drop_t2_Result_net_Stream__net_Error_(&((*l3_t)));
            dng_drop_str(&((*l0_addr)));
            (void)(dng_panic_str(dng_str_lit("h\303\240m async k\341\272\277t th\303\272c m\303\240 kh\303\264ng tr\341\272\243 v\341\273\201", 44), NULL));
        }
        (void)(dng_panic_str(dng_str_lit("tr\341\272\241ng th\303\241i async h\341\273\217ng", 26), NULL));
    }
    dng_panic_cstr("unreachable");
}

static bool dng_f41_main(void** dng_env) {
    dng_str* l0_t = 0;
    dng_str** l1_r = 0;
    dng_t5_Result_net_Listener__net_Error_* l2_t = 0;
    dng_t4_net_Error** l3_e = 0;
    dng_str* l4_t = 0;
    dng_str* l5_t = 0;
    dng_t6_net_Listener** l6_l = 0;
    dng_str* l7_t = 0;
    dng_str* l8_addr = 0;
    dng_str* l9_t = 0;
    dng_chan** l10_t = 0;
    dng_chan** l11_a = 0;
    dng_str* l12_t = 0;
    dng_chan** l13_t = 0;
    dng_chan** l14_b = 0;
    dng_chan** l15_mv = 0;
    dng_str* l16_t = 0;
    bool* l17_cancelled = 0;
    dng_chan** l18_mv = 0;
    dng_str* l19_t = 0;
    bool* l20_cancelled = 0;
    dng_str* l21_mv = 0;
    dng_chan** l22_t = 0;
    dng_str* l23_t = 0;
    bool* l24_cancelled = 0;
    int64_t* l25_state = 0;
    dng_chan** l26_tx = 0;
    dng_chan** l27_fut = 0;
    bool l28_cancelled = 0;
    dng_t11_Option_Str_ l29_o = {0};
    dng_chan** l30_fut = 0;
    bool l31_cancelled = 0;
    dng_t11_Option_Str_ l32_o = {0};
    dng_chan** l33_fut = 0;
    bool l34_cancelled = 0;
    dng_t11_Option_Str_ l35_o = {0};
    bool l36_is_state = 0;
    DNG_BT_ENTER("main");
    l26_tx = (dng_chan**)dng_env[0];
    l0_t = (dng_str*)dng_env[1];
    l1_r = (dng_str**)dng_env[2];
    l2_t = (dng_t5_Result_net_Listener__net_Error_*)dng_env[3];
    l3_e = (dng_t4_net_Error**)dng_env[4];
    l4_t = (dng_str*)dng_env[5];
    l5_t = (dng_str*)dng_env[6];
    l6_l = (dng_t6_net_Listener**)dng_env[7];
    l7_t = (dng_str*)dng_env[8];
    l8_addr = (dng_str*)dng_env[9];
    l9_t = (dng_str*)dng_env[10];
    l10_t = (dng_chan**)dng_env[11];
    l11_a = (dng_chan**)dng_env[12];
    l12_t = (dng_str*)dng_env[13];
    l13_t = (dng_chan**)dng_env[14];
    l14_b = (dng_chan**)dng_env[15];
    l15_mv = (dng_chan**)dng_env[16];
    l16_t = (dng_str*)dng_env[17];
    l17_cancelled = (bool*)dng_env[18];
    l18_mv = (dng_chan**)dng_env[19];
    l19_t = (dng_str*)dng_env[20];
    l20_cancelled = (bool*)dng_env[21];
    l21_mv = (dng_str*)dng_env[22];
    l22_t = (dng_chan**)dng_env[23];
    l23_t = (dng_str*)dng_env[24];
    l24_cancelled = (bool*)dng_env[25];
    l25_state = (int64_t*)dng_env[26];
    l27_fut = (dng_chan**)dng_env[27];
    l30_fut = (dng_chan**)dng_env[28];
    l33_fut = (dng_chan**)dng_env[29];
    for (;;) {
        l36_is_state = ((*l25_state) == ((int64_t)0LL));
        if (l36_is_state) {
            (*l0_t) = dng_str_lit("127.0.0.1:0", 11);
            (*l1_r) = (&(*l0_t));
            (*l2_t) = (DNG_BT_SITE("a56_net_refused.dng:17:11") dng_f27_net_listen((*l1_r)));
            { uint32_t dng_tmp1 = (*l2_t).tag;
            if (dng_tmp1 == 1u) {
                (*l25_state) = ((int64_t)2LL);
                continue;
            } else if (dng_tmp1 == 0u) {
                (*l25_state) = ((int64_t)3LL);
                continue;
            } else {
                (*l25_state) = ((int64_t)13LL);
                continue;
            } }
        }
        l36_is_state = ((*l25_state) == ((int64_t)1LL));
        if (l36_is_state) {
            dng_drop_t5_Result_net_Listener__net_Error_(&((*l2_t)));
            dng_drop_str(&((*l0_t)));
            { uint8_t dng_tmp2 = ((uint8_t)0ULL); dng_chan_send((*l26_tx), &dng_tmp2); (void)(0); }
            (*l0_t) = ((dng_str){0});
            (*l2_t) = ((dng_t5_Result_net_Listener__net_Error_){0});
            (*l4_t) = ((dng_str){0});
            (*l5_t) = ((dng_str){0});
            (*l7_t) = ((dng_str){0});
            (*l8_addr) = ((dng_str){0});
            (*l9_t) = ((dng_str){0});
            (*l10_t) = ((dng_chan*)0);
            (*l11_a) = ((dng_chan*)0);
            (*l12_t) = ((dng_str){0});
            (*l13_t) = ((dng_chan*)0);
            (*l14_b) = ((dng_chan*)0);
            (*l15_mv) = ((dng_chan*)0);
            (*l16_t) = ((dng_str){0});
            (*l18_mv) = ((dng_chan*)0);
            (*l19_t) = ((dng_str){0});
            (*l21_mv) = ((dng_str){0});
            (*l22_t) = ((dng_chan*)0);
            (*l23_t) = ((dng_str){0});
            { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
        }
        l36_is_state = ((*l25_state) == ((int64_t)2LL));
        if (l36_is_state) {
            (*l3_e) = (&(*l2_t).u.v1.f0);
            (*l4_t) = (DNG_BT_SITE("a56_net_refused.dng:18:36") dng_f33_net_Error_text((*l3_e)));
            { dng_sb dng_tmp3 = {0}; dng_sb_lit(&dng_tmp3, "listen: ", 8); dng_sb_str(&dng_tmp3, (*l4_t)); (*l5_t) = dng_sb_finish(&dng_tmp3); }
            (void)(dng_print_str((*l5_t)));
            dng_drop_str(&((*l5_t)));
            dng_drop_str(&((*l4_t)));
            (*l25_state) = ((int64_t)1LL);
            continue;
        }
        l36_is_state = ((*l25_state) == ((int64_t)3LL));
        if (l36_is_state) {
            (*l6_l) = (&(*l2_t).u.v0.f0);
            (*l7_t) = (DNG_BT_SITE("a56_net_refused.dng:20:24") dng_f34_net_Listener_local_addr((*l6_l)));
            (*l8_addr) = (*l7_t);
            (void)((DNG_BT_SITE("a56_net_refused.dng:21:13") dng_f36_net_Listener_close((*l6_l))));
            (*l9_t) = dng_str_concat((*l8_addr), dng_str_lit("", 0));
            (*l10_t) = (DNG_BT_SITE("a56_net_refused.dng:22:21") dng_f15_try_connect((*l9_t)));
            (*l11_a) = (*l10_t);
            (*l12_t) = dng_str_concat((*l8_addr), dng_str_lit("", 0));
            (*l13_t) = (DNG_BT_SITE("a56_net_refused.dng:23:21") dng_f15_try_connect((*l12_t)));
            (*l14_b) = (*l13_t);
            (*l15_mv) = (*l11_a);
            (*l11_a) = ((dng_chan*)0);
            (*l27_fut) = (*l15_mv);
            (*l15_mv) = ((dng_chan*)0);
            (*l25_state) = ((int64_t)4LL);
            continue;
        }
        l36_is_state = ((*l25_state) == ((int64_t)4LL));
        if (l36_is_state) {
            (void)(dng_task_wait((*l27_fut)));
            (*l25_state) = ((int64_t)5LL);
            { bool dng_rv = false; DNG_BT_LEAVE(); return dng_rv; }
        }
        l36_is_state = ((*l25_state) == ((int64_t)5LL));
        if (l36_is_state) {
            l28_cancelled = dng_task_cancelled();
            if (l28_cancelled) {
                (*l16_t) = ((dng_str){0});
                dng_drop_rx(&((*l27_fut)));
                (*l27_fut) = ((dng_chan*)0);
                (*l25_state) = ((int64_t)6LL);
                continue;
            }
            { dng_str dng_tmp5 = ((dng_str){0}); dng_t11_Option_Str_ dng_tmp4 = dng_chan_try_recv((*l27_fut), &dng_tmp5) ? ((dng_t11_Option_Str_){.tag = 0u, .u.v0 = {dng_tmp5}}) : ((dng_t11_Option_Str_){.tag = 1u}); l29_o = dng_tmp4; }
            { uint32_t dng_tmp6 = l29_o.tag;
            if (dng_tmp6 == 0u) {
                (*l16_t) = l29_o.u.v0.f0;
                dng_drop_rx(&((*l27_fut)));
                (*l27_fut) = ((dng_chan*)0);
                (*l25_state) = ((int64_t)6LL);
                continue;
            } else {
                (*l25_state) = ((int64_t)4LL);
                continue;
            } }
        }
        l36_is_state = ((*l25_state) == ((int64_t)6LL));
        if (l36_is_state) {
            (*l17_cancelled) = dng_task_cancelled();
            if ((*l17_cancelled)) {
                dng_drop_str(&((*l16_t)));
                dng_drop_rx(&((*l14_b)));
                dng_drop_rx(&((*l11_a)));
                dng_drop_str(&((*l8_addr)));
                dng_drop_t5_Result_net_Listener__net_Error_(&((*l2_t)));
                dng_drop_str(&((*l0_t)));
                { uint8_t dng_tmp7 = ((uint8_t)0ULL); dng_chan_send((*l26_tx), &dng_tmp7); (void)(0); }
                (*l0_t) = ((dng_str){0});
                (*l2_t) = ((dng_t5_Result_net_Listener__net_Error_){0});
                (*l4_t) = ((dng_str){0});
                (*l5_t) = ((dng_str){0});
                (*l7_t) = ((dng_str){0});
                (*l8_addr) = ((dng_str){0});
                (*l9_t) = ((dng_str){0});
                (*l10_t) = ((dng_chan*)0);
                (*l11_a) = ((dng_chan*)0);
                (*l12_t) = ((dng_str){0});
                (*l13_t) = ((dng_chan*)0);
                (*l14_b) = ((dng_chan*)0);
                (*l15_mv) = ((dng_chan*)0);
                (*l16_t) = ((dng_str){0});
                (*l18_mv) = ((dng_chan*)0);
                (*l19_t) = ((dng_str){0});
                (*l21_mv) = ((dng_str){0});
                (*l22_t) = ((dng_chan*)0);
                (*l23_t) = ((dng_str){0});
                { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            }
            (void)(dng_print_str((*l16_t)));
            dng_drop_str(&((*l16_t)));
            (*l18_mv) = (*l14_b);
            (*l14_b) = ((dng_chan*)0);
            (*l30_fut) = (*l18_mv);
            (*l18_mv) = ((dng_chan*)0);
            (*l25_state) = ((int64_t)7LL);
            continue;
        }
        l36_is_state = ((*l25_state) == ((int64_t)7LL));
        if (l36_is_state) {
            (void)(dng_task_wait((*l30_fut)));
            (*l25_state) = ((int64_t)8LL);
            { bool dng_rv = false; DNG_BT_LEAVE(); return dng_rv; }
        }
        l36_is_state = ((*l25_state) == ((int64_t)8LL));
        if (l36_is_state) {
            l31_cancelled = dng_task_cancelled();
            if (l31_cancelled) {
                (*l19_t) = ((dng_str){0});
                dng_drop_rx(&((*l30_fut)));
                (*l30_fut) = ((dng_chan*)0);
                (*l25_state) = ((int64_t)9LL);
                continue;
            }
            { dng_str dng_tmp9 = ((dng_str){0}); dng_t11_Option_Str_ dng_tmp8 = dng_chan_try_recv((*l30_fut), &dng_tmp9) ? ((dng_t11_Option_Str_){.tag = 0u, .u.v0 = {dng_tmp9}}) : ((dng_t11_Option_Str_){.tag = 1u}); l32_o = dng_tmp8; }
            { uint32_t dng_tmp10 = l32_o.tag;
            if (dng_tmp10 == 0u) {
                (*l19_t) = l32_o.u.v0.f0;
                dng_drop_rx(&((*l30_fut)));
                (*l30_fut) = ((dng_chan*)0);
                (*l25_state) = ((int64_t)9LL);
                continue;
            } else {
                (*l25_state) = ((int64_t)7LL);
                continue;
            } }
        }
        l36_is_state = ((*l25_state) == ((int64_t)9LL));
        if (l36_is_state) {
            (*l20_cancelled) = dng_task_cancelled();
            if ((*l20_cancelled)) {
                dng_drop_str(&((*l19_t)));
                dng_drop_rx(&((*l14_b)));
                dng_drop_rx(&((*l11_a)));
                dng_drop_str(&((*l8_addr)));
                dng_drop_t5_Result_net_Listener__net_Error_(&((*l2_t)));
                dng_drop_str(&((*l0_t)));
                { uint8_t dng_tmp11 = ((uint8_t)0ULL); dng_chan_send((*l26_tx), &dng_tmp11); (void)(0); }
                (*l0_t) = ((dng_str){0});
                (*l2_t) = ((dng_t5_Result_net_Listener__net_Error_){0});
                (*l4_t) = ((dng_str){0});
                (*l5_t) = ((dng_str){0});
                (*l7_t) = ((dng_str){0});
                (*l8_addr) = ((dng_str){0});
                (*l9_t) = ((dng_str){0});
                (*l10_t) = ((dng_chan*)0);
                (*l11_a) = ((dng_chan*)0);
                (*l12_t) = ((dng_str){0});
                (*l13_t) = ((dng_chan*)0);
                (*l14_b) = ((dng_chan*)0);
                (*l15_mv) = ((dng_chan*)0);
                (*l16_t) = ((dng_str){0});
                (*l18_mv) = ((dng_chan*)0);
                (*l19_t) = ((dng_str){0});
                (*l21_mv) = ((dng_str){0});
                (*l22_t) = ((dng_chan*)0);
                (*l23_t) = ((dng_str){0});
                { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            }
            (void)(dng_print_str((*l19_t)));
            dng_drop_str(&((*l19_t)));
            (*l21_mv) = (*l8_addr);
            (*l8_addr) = ((dng_str){0});
            (*l22_t) = (DNG_BT_SITE("a56_net_refused.dng:26:25") dng_f15_try_connect((*l21_mv)));
            (*l33_fut) = (*l22_t);
            (*l22_t) = ((dng_chan*)0);
            (*l25_state) = ((int64_t)10LL);
            continue;
        }
        l36_is_state = ((*l25_state) == ((int64_t)10LL));
        if (l36_is_state) {
            (void)(dng_task_wait((*l33_fut)));
            (*l25_state) = ((int64_t)11LL);
            { bool dng_rv = false; DNG_BT_LEAVE(); return dng_rv; }
        }
        l36_is_state = ((*l25_state) == ((int64_t)11LL));
        if (l36_is_state) {
            l34_cancelled = dng_task_cancelled();
            if (l34_cancelled) {
                (*l23_t) = ((dng_str){0});
                dng_drop_rx(&((*l33_fut)));
                (*l33_fut) = ((dng_chan*)0);
                (*l25_state) = ((int64_t)12LL);
                continue;
            }
            { dng_str dng_tmp13 = ((dng_str){0}); dng_t11_Option_Str_ dng_tmp12 = dng_chan_try_recv((*l33_fut), &dng_tmp13) ? ((dng_t11_Option_Str_){.tag = 0u, .u.v0 = {dng_tmp13}}) : ((dng_t11_Option_Str_){.tag = 1u}); l35_o = dng_tmp12; }
            { uint32_t dng_tmp14 = l35_o.tag;
            if (dng_tmp14 == 0u) {
                (*l23_t) = l35_o.u.v0.f0;
                dng_drop_rx(&((*l33_fut)));
                (*l33_fut) = ((dng_chan*)0);
                (*l25_state) = ((int64_t)12LL);
                continue;
            } else {
                (*l25_state) = ((int64_t)10LL);
                continue;
            } }
        }
        l36_is_state = ((*l25_state) == ((int64_t)12LL));
        if (l36_is_state) {
            (*l24_cancelled) = dng_task_cancelled();
            if ((*l24_cancelled)) {
                dng_drop_str(&((*l23_t)));
                dng_drop_rx(&((*l14_b)));
                dng_drop_rx(&((*l11_a)));
                dng_drop_str(&((*l8_addr)));
                dng_drop_t5_Result_net_Listener__net_Error_(&((*l2_t)));
                dng_drop_str(&((*l0_t)));
                { uint8_t dng_tmp15 = ((uint8_t)0ULL); dng_chan_send((*l26_tx), &dng_tmp15); (void)(0); }
                (*l0_t) = ((dng_str){0});
                (*l2_t) = ((dng_t5_Result_net_Listener__net_Error_){0});
                (*l4_t) = ((dng_str){0});
                (*l5_t) = ((dng_str){0});
                (*l7_t) = ((dng_str){0});
                (*l8_addr) = ((dng_str){0});
                (*l9_t) = ((dng_str){0});
                (*l10_t) = ((dng_chan*)0);
                (*l11_a) = ((dng_chan*)0);
                (*l12_t) = ((dng_str){0});
                (*l13_t) = ((dng_chan*)0);
                (*l14_b) = ((dng_chan*)0);
                (*l15_mv) = ((dng_chan*)0);
                (*l16_t) = ((dng_str){0});
                (*l18_mv) = ((dng_chan*)0);
                (*l19_t) = ((dng_str){0});
                (*l21_mv) = ((dng_str){0});
                (*l22_t) = ((dng_chan*)0);
                (*l23_t) = ((dng_str){0});
                { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            }
            (void)(dng_print_str((*l23_t)));
            dng_drop_str(&((*l23_t)));
            dng_drop_rx(&((*l14_b)));
            dng_drop_rx(&((*l11_a)));
            dng_drop_str(&((*l8_addr)));
            (*l25_state) = ((int64_t)1LL);
            continue;
        }
        l36_is_state = ((*l25_state) == ((int64_t)13LL));
        if (l36_is_state) {
            (void)(dng_panic_str(dng_str_lit("unreachable", 11), NULL));
            (*l25_state) = ((int64_t)1LL);
            continue;
        }
        (void)(dng_panic_str(dng_str_lit("tr\341\272\241ng th\303\241i async h\341\273\217ng", 26), NULL));
    }
    dng_panic_cstr("unreachable");
}

static bool dng_f42_net_accept_fd(void** dng_env) {
    int64_t* l0_fd = 0;
    int64_t* l1_s = 0;
    dng_str* l2_msg = 0;
    int64_t* l3_t = 0;
    int64_t** l4_r = 0;
    dng_str** l5_r = 0;
    int64_t* l6_t = 0;
    int64_t* l7_r = 0;
    int64_t* l8_t = 0;
    bool* l9_t = 0;
    int64_t* l10_t = 0;
    dng_t3_net_Stream* l11_t = 0;
    dng_t2_Result_net_Stream__net_Error_* l12_t = 0;
    dng_t2_Result_net_Stream__net_Error_* l13_ret = 0;
    int64_t* l14_t = 0;
    bool* l15_t = 0;
    int64_t* l16_t = 0;
    dng_str** l17_r = 0;
    dng_t4_net_Error* l18_t = 0;
    dng_t2_Result_net_Stream__net_Error_* l19_t = 0;
    dng_t2_Result_net_Stream__net_Error_* l20_ret = 0;
    int64_t* l21_t = 0;
    dng_chan** l22_t = 0;
    int64_t* l23_t = 0;
    bool* l24_cancelled = 0;
    dng_t2_Result_net_Stream__net_Error_* l25_ret = 0;
    dng_t4_net_Error* l26_t = 0;
    dng_t2_Result_net_Stream__net_Error_* l27_t = 0;
    dng_t2_Result_net_Stream__net_Error_* l28_ret = 0;
    int64_t* l29_state = 0;
    dng_chan** l30_tx = 0;
    dng_chan** l31_fut = 0;
    bool l32_cancelled = 0;
    dng_t0_Option_int_ l33_o = {0};
    bool l34_is_state = 0;
    DNG_BT_ENTER("net.accept_fd");
    l30_tx = (dng_chan**)dng_env[0];
    l0_fd = (int64_t*)dng_env[1];
    l1_s = (int64_t*)dng_env[2];
    l2_msg = (dng_str*)dng_env[3];
    l3_t = (int64_t*)dng_env[4];
    l4_r = (int64_t**)dng_env[5];
    l5_r = (dng_str**)dng_env[6];
    l6_t = (int64_t*)dng_env[7];
    l7_r = (int64_t*)dng_env[8];
    l8_t = (int64_t*)dng_env[9];
    l9_t = (bool*)dng_env[10];
    l10_t = (int64_t*)dng_env[11];
    l11_t = (dng_t3_net_Stream*)dng_env[12];
    l12_t = (dng_t2_Result_net_Stream__net_Error_*)dng_env[13];
    l13_ret = (dng_t2_Result_net_Stream__net_Error_*)dng_env[14];
    l14_t = (int64_t*)dng_env[15];
    l15_t = (bool*)dng_env[16];
    l16_t = (int64_t*)dng_env[17];
    l17_r = (dng_str**)dng_env[18];
    l18_t = (dng_t4_net_Error*)dng_env[19];
    l19_t = (dng_t2_Result_net_Stream__net_Error_*)dng_env[20];
    l20_ret = (dng_t2_Result_net_Stream__net_Error_*)dng_env[21];
    l21_t = (int64_t*)dng_env[22];
    l22_t = (dng_chan**)dng_env[23];
    l23_t = (int64_t*)dng_env[24];
    l24_cancelled = (bool*)dng_env[25];
    l25_ret = (dng_t2_Result_net_Stream__net_Error_*)dng_env[26];
    l26_t = (dng_t4_net_Error*)dng_env[27];
    l27_t = (dng_t2_Result_net_Stream__net_Error_*)dng_env[28];
    l28_ret = (dng_t2_Result_net_Stream__net_Error_*)dng_env[29];
    l29_state = (int64_t*)dng_env[30];
    l31_fut = (dng_chan**)dng_env[31];
    for (;;) {
        l34_is_state = ((*l29_state) == ((int64_t)0LL));
        if (l34_is_state) {
            (*l29_state) = ((int64_t)1LL);
            continue;
        }
        l34_is_state = ((*l29_state) == ((int64_t)1LL));
        if (l34_is_state) {
            (*l1_s) = ((int64_t)-1LL);
            (*l2_msg) = dng_str_lit("", 0);
            (*l3_t) = (*l0_fd);
            (*l4_r) = (&(*l1_s));
            (*l5_r) = (&(*l2_msg));
            (*l6_t) = (dng_loc_p = "<std>/net.dng:95:17", dng_net_accept((*l3_t), (*l4_r), (*l5_r)));
            (*l7_r) = (*l6_t);
            (*l8_t) = (*l7_r);
            (*l9_t) = ((*l8_t) == ((int64_t)0LL));
            if ((*l9_t)) {
                (*l10_t) = (*l1_s);
                (*l11_t) = ((dng_t3_net_Stream){(*l10_t)});
                (*l12_t) = ((dng_t2_Result_net_Stream__net_Error_){.tag = 0u, .u.v0 = {(*l11_t)}});
                (*l13_ret) = (*l12_t);
                dng_drop_str(&((*l2_msg)));
                { dng_t2_Result_net_Stream__net_Error_ dng_tmp1 = (*l13_ret); dng_chan_send((*l30_tx), &dng_tmp1); (void)(0); }
                (*l2_msg) = ((dng_str){0});
                (*l11_t) = ((dng_t3_net_Stream){0});
                (*l12_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l13_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l18_t) = ((dng_t4_net_Error){0});
                (*l19_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l20_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l22_t) = ((dng_chan*)0);
                (*l25_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l26_t) = ((dng_t4_net_Error){0});
                (*l27_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l28_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            }
            (*l14_t) = (*l7_r);
            (*l15_t) = ((*l14_t) != ((int64_t)10LL));
            if ((*l15_t)) {
                (*l16_t) = (*l7_r);
                (*l17_r) = (&(*l2_msg));
                (*l18_t) = (DNG_BT_SITE("<std>/net.dng:99:24") dng_f26_net_to_error((*l16_t), (*l17_r)));
                (*l19_t) = ((dng_t2_Result_net_Stream__net_Error_){.tag = 1u, .u.v1 = {(*l18_t)}});
                (*l20_ret) = (*l19_t);
                dng_drop_str(&((*l2_msg)));
                { dng_t2_Result_net_Stream__net_Error_ dng_tmp2 = (*l20_ret); dng_chan_send((*l30_tx), &dng_tmp2); (void)(0); }
                (*l2_msg) = ((dng_str){0});
                (*l11_t) = ((dng_t3_net_Stream){0});
                (*l12_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l13_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l18_t) = ((dng_t4_net_Error){0});
                (*l19_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l20_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l22_t) = ((dng_chan*)0);
                (*l25_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l26_t) = ((dng_t4_net_Error){0});
                (*l27_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l28_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            }
            (*l21_t) = (*l0_fd);
            (*l22_t) = (dng_loc_p = "<std>/net.dng:100:15", dng_net_wait((*l21_t), ((int64_t)0LL)));
            (*l31_fut) = (*l22_t);
            (*l22_t) = ((dng_chan*)0);
            (*l29_state) = ((int64_t)3LL);
            continue;
        }
        l34_is_state = ((*l29_state) == ((int64_t)2LL));
        if (l34_is_state) {
            (*l26_t) = ((dng_t4_net_Error){.tag = 2u});
            (*l27_t) = ((dng_t2_Result_net_Stream__net_Error_){.tag = 1u, .u.v1 = {(*l26_t)}});
            (*l28_ret) = (*l27_t);
            { dng_t2_Result_net_Stream__net_Error_ dng_tmp3 = (*l28_ret); dng_chan_send((*l30_tx), &dng_tmp3); (void)(0); }
            (*l2_msg) = ((dng_str){0});
            (*l11_t) = ((dng_t3_net_Stream){0});
            (*l12_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
            (*l13_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
            (*l18_t) = ((dng_t4_net_Error){0});
            (*l19_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
            (*l20_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
            (*l22_t) = ((dng_chan*)0);
            (*l25_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
            (*l26_t) = ((dng_t4_net_Error){0});
            (*l27_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
            (*l28_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
            { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            (void)(dng_panic_str(dng_str_lit("h\303\240m async k\341\272\277t th\303\272c m\303\240 kh\303\264ng tr\341\272\243 v\341\273\201", 44), "<std>/net.dng:101:12"));
        }
        l34_is_state = ((*l29_state) == ((int64_t)3LL));
        if (l34_is_state) {
            (void)(dng_task_wait((*l31_fut)));
            (*l29_state) = ((int64_t)4LL);
            { bool dng_rv = false; DNG_BT_LEAVE(); return dng_rv; }
        }
        l34_is_state = ((*l29_state) == ((int64_t)4LL));
        if (l34_is_state) {
            l32_cancelled = dng_task_cancelled();
            if (l32_cancelled) {
                (*l23_t) = ((int64_t)0);
                dng_drop_rx(&((*l31_fut)));
                (*l31_fut) = ((dng_chan*)0);
                (*l29_state) = ((int64_t)5LL);
                continue;
            }
            { int64_t dng_tmp5 = ((int64_t)0); dng_t0_Option_int_ dng_tmp4 = dng_chan_try_recv((*l31_fut), &dng_tmp5) ? ((dng_t0_Option_int_){.tag = 0u, .u.v0 = {dng_tmp5}}) : ((dng_t0_Option_int_){.tag = 1u}); l33_o = dng_tmp4; }
            { uint32_t dng_tmp6 = l33_o.tag;
            if (dng_tmp6 == 0u) {
                (*l23_t) = l33_o.u.v0.f0;
                dng_drop_rx(&((*l31_fut)));
                (*l31_fut) = ((dng_chan*)0);
                (*l29_state) = ((int64_t)5LL);
                continue;
            } else {
                (*l29_state) = ((int64_t)3LL);
                continue;
            } }
        }
        l34_is_state = ((*l29_state) == ((int64_t)5LL));
        if (l34_is_state) {
            (*l24_cancelled) = dng_task_cancelled();
            if ((*l24_cancelled)) {
                dng_drop_str(&((*l2_msg)));
                (*l25_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                { dng_t2_Result_net_Stream__net_Error_ dng_tmp7 = (*l25_ret); dng_chan_send((*l30_tx), &dng_tmp7); (void)(0); }
                (*l2_msg) = ((dng_str){0});
                (*l11_t) = ((dng_t3_net_Stream){0});
                (*l12_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l13_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l18_t) = ((dng_t4_net_Error){0});
                (*l19_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l20_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l22_t) = ((dng_chan*)0);
                (*l25_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l26_t) = ((dng_t4_net_Error){0});
                (*l27_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l28_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            }
            dng_drop_str(&((*l2_msg)));
            (*l29_state) = ((int64_t)1LL);
            continue;
        }
        (void)(dng_panic_str(dng_str_lit("tr\341\272\241ng th\303\241i async h\341\273\217ng", 26), NULL));
    }
    dng_panic_cstr("unreachable");
}

static bool dng_f43_net_connect_addr(void** dng_env) {
    dng_str* l0_addr = 0;
    int64_t* l1_fd = 0;
    dng_str* l2_msg = 0;
    int64_t** l3_r = 0;
    dng_str** l4_r = 0;
    int64_t* l5_t = 0;
    int64_t* l6_r = 0;
    int64_t* l7_t = 0;
    bool* l8_t = 0;
    int64_t* l9_t = 0;
    dng_chan** l10_t = 0;
    int64_t* l11_t = 0;
    bool* l12_cancelled = 0;
    dng_t2_Result_net_Stream__net_Error_* l13_ret = 0;
    int64_t* l14_t = 0;
    dng_str** l15_r = 0;
    int64_t* l16_t = 0;
    int64_t* l17_t = 0;
    bool* l18_t = 0;
    int64_t* l19_t = 0;
    bool* l20_t = 0;
    int64_t* l21_t = 0;
    int64_t* l22_t = 0;
    dng_str** l23_r = 0;
    dng_t4_net_Error* l24_t = 0;
    dng_t2_Result_net_Stream__net_Error_* l25_t = 0;
    dng_t2_Result_net_Stream__net_Error_* l26_ret = 0;
    int64_t* l27_t = 0;
    dng_t3_net_Stream* l28_t = 0;
    dng_t2_Result_net_Stream__net_Error_* l29_t = 0;
    dng_t2_Result_net_Stream__net_Error_* l30_ret = 0;
    int64_t* l31_state = 0;
    dng_chan** l32_tx = 0;
    dng_chan** l33_fut = 0;
    bool l34_cancelled = 0;
    dng_t0_Option_int_ l35_o = {0};
    bool l36_is_state = 0;
    DNG_BT_ENTER("net.connect_addr");
    l32_tx = (dng_chan**)dng_env[0];
    l0_addr = (dng_str*)dng_env[1];
    l1_fd = (int64_t*)dng_env[2];
    l2_msg = (dng_str*)dng_env[3];
    l3_r = (int64_t**)dng_env[4];
    l4_r = (dng_str**)dng_env[5];
    l5_t = (int64_t*)dng_env[6];
    l6_r = (int64_t*)dng_env[7];
    l7_t = (int64_t*)dng_env[8];
    l8_t = (bool*)dng_env[9];
    l9_t = (int64_t*)dng_env[10];
    l10_t = (dng_chan**)dng_env[11];
    l11_t = (int64_t*)dng_env[12];
    l12_cancelled = (bool*)dng_env[13];
    l13_ret = (dng_t2_Result_net_Stream__net_Error_*)dng_env[14];
    l14_t = (int64_t*)dng_env[15];
    l15_r = (dng_str**)dng_env[16];
    l16_t = (int64_t*)dng_env[17];
    l17_t = (int64_t*)dng_env[18];
    l18_t = (bool*)dng_env[19];
    l19_t = (int64_t*)dng_env[20];
    l20_t = (bool*)dng_env[21];
    l21_t = (int64_t*)dng_env[22];
    l22_t = (int64_t*)dng_env[23];
    l23_r = (dng_str**)dng_env[24];
    l24_t = (dng_t4_net_Error*)dng_env[25];
    l25_t = (dng_t2_Result_net_Stream__net_Error_*)dng_env[26];
    l26_ret = (dng_t2_Result_net_Stream__net_Error_*)dng_env[27];
    l27_t = (int64_t*)dng_env[28];
    l28_t = (dng_t3_net_Stream*)dng_env[29];
    l29_t = (dng_t2_Result_net_Stream__net_Error_*)dng_env[30];
    l30_ret = (dng_t2_Result_net_Stream__net_Error_*)dng_env[31];
    l31_state = (int64_t*)dng_env[32];
    l33_fut = (dng_chan**)dng_env[33];
    for (;;) {
        l36_is_state = ((*l31_state) == ((int64_t)0LL));
        if (l36_is_state) {
            (*l1_fd) = ((int64_t)-1LL);
            (*l2_msg) = dng_str_lit("", 0);
            (*l3_r) = (&(*l1_fd));
            (*l4_r) = (&(*l2_msg));
            (*l5_t) = (dng_loc_p = "<std>/net.dng:107:13", dng_net_connect((*l0_addr), (*l3_r), (*l4_r)));
            (*l6_r) = (*l5_t);
            (*l7_t) = (*l6_r);
            (*l8_t) = ((*l7_t) == ((int64_t)10LL));
            if ((*l8_t)) {
                (*l31_state) = ((int64_t)2LL);
                continue;
            } else {
                (*l31_state) = ((int64_t)6LL);
                continue;
            }
        }
        l36_is_state = ((*l31_state) == ((int64_t)1LL));
        if (l36_is_state) {
            (*l17_t) = (*l6_r);
            (*l18_t) = ((*l17_t) != ((int64_t)0LL));
            if ((*l18_t)) {
                (*l19_t) = (*l1_fd);
                (*l20_t) = ((*l19_t) >= ((int64_t)0LL));
                if ((*l20_t)) {
                    (*l21_t) = (*l1_fd);
                    (void)((dng_loc_p = "<std>/net.dng:113:13", dng_net_close((*l21_t))));
                }
                (*l22_t) = (*l6_r);
                (*l23_r) = (&(*l2_msg));
                (*l24_t) = (DNG_BT_SITE("<std>/net.dng:114:20") dng_f26_net_to_error((*l22_t), (*l23_r)));
                (*l25_t) = ((dng_t2_Result_net_Stream__net_Error_){.tag = 1u, .u.v1 = {(*l24_t)}});
                (*l26_ret) = (*l25_t);
                dng_drop_str(&((*l2_msg)));
                dng_drop_str(&((*l0_addr)));
                { dng_t2_Result_net_Stream__net_Error_ dng_tmp1 = (*l26_ret); dng_chan_send((*l32_tx), &dng_tmp1); (void)(0); }
                (*l0_addr) = ((dng_str){0});
                (*l2_msg) = ((dng_str){0});
                (*l10_t) = ((dng_chan*)0);
                (*l13_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l24_t) = ((dng_t4_net_Error){0});
                (*l25_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l26_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l28_t) = ((dng_t3_net_Stream){0});
                (*l29_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l30_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            }
            (*l27_t) = (*l1_fd);
            (*l28_t) = ((dng_t3_net_Stream){(*l27_t)});
            (*l29_t) = ((dng_t2_Result_net_Stream__net_Error_){.tag = 0u, .u.v0 = {(*l28_t)}});
            (*l30_ret) = (*l29_t);
            dng_drop_str(&((*l2_msg)));
            dng_drop_str(&((*l0_addr)));
            { dng_t2_Result_net_Stream__net_Error_ dng_tmp2 = (*l30_ret); dng_chan_send((*l32_tx), &dng_tmp2); (void)(0); }
            (*l0_addr) = ((dng_str){0});
            (*l2_msg) = ((dng_str){0});
            (*l10_t) = ((dng_chan*)0);
            (*l13_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
            (*l24_t) = ((dng_t4_net_Error){0});
            (*l25_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
            (*l26_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
            (*l28_t) = ((dng_t3_net_Stream){0});
            (*l29_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
            (*l30_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
            { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            dng_drop_str(&((*l2_msg)));
            dng_drop_str(&((*l0_addr)));
            (void)(dng_panic_str(dng_str_lit("h\303\240m async k\341\272\277t th\303\272c m\303\240 kh\303\264ng tr\341\272\243 v\341\273\201", 44), "<std>/net.dng:115:12"));
        }
        l36_is_state = ((*l31_state) == ((int64_t)2LL));
        if (l36_is_state) {
            (*l9_t) = (*l1_fd);
            (*l10_t) = (dng_loc_p = "<std>/net.dng:109:15", dng_net_wait((*l9_t), ((int64_t)1LL)));
            (*l33_fut) = (*l10_t);
            (*l10_t) = ((dng_chan*)0);
            (*l31_state) = ((int64_t)3LL);
            continue;
        }
        l36_is_state = ((*l31_state) == ((int64_t)3LL));
        if (l36_is_state) {
            (void)(dng_task_wait((*l33_fut)));
            (*l31_state) = ((int64_t)4LL);
            { bool dng_rv = false; DNG_BT_LEAVE(); return dng_rv; }
        }
        l36_is_state = ((*l31_state) == ((int64_t)4LL));
        if (l36_is_state) {
            l34_cancelled = dng_task_cancelled();
            if (l34_cancelled) {
                (*l11_t) = ((int64_t)0);
                dng_drop_rx(&((*l33_fut)));
                (*l33_fut) = ((dng_chan*)0);
                (*l31_state) = ((int64_t)5LL);
                continue;
            }
            { int64_t dng_tmp4 = ((int64_t)0); dng_t0_Option_int_ dng_tmp3 = dng_chan_try_recv((*l33_fut), &dng_tmp4) ? ((dng_t0_Option_int_){.tag = 0u, .u.v0 = {dng_tmp4}}) : ((dng_t0_Option_int_){.tag = 1u}); l35_o = dng_tmp3; }
            { uint32_t dng_tmp5 = l35_o.tag;
            if (dng_tmp5 == 0u) {
                (*l11_t) = l35_o.u.v0.f0;
                dng_drop_rx(&((*l33_fut)));
                (*l33_fut) = ((dng_chan*)0);
                (*l31_state) = ((int64_t)5LL);
                continue;
            } else {
                (*l31_state) = ((int64_t)3LL);
                continue;
            } }
        }
        l36_is_state = ((*l31_state) == ((int64_t)5LL));
        if (l36_is_state) {
            (*l12_cancelled) = dng_task_cancelled();
            if ((*l12_cancelled)) {
                dng_drop_str(&((*l2_msg)));
                dng_drop_str(&((*l0_addr)));
                (*l13_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                { dng_t2_Result_net_Stream__net_Error_ dng_tmp6 = (*l13_ret); dng_chan_send((*l32_tx), &dng_tmp6); (void)(0); }
                (*l0_addr) = ((dng_str){0});
                (*l2_msg) = ((dng_str){0});
                (*l10_t) = ((dng_chan*)0);
                (*l13_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l24_t) = ((dng_t4_net_Error){0});
                (*l25_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l26_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l28_t) = ((dng_t3_net_Stream){0});
                (*l29_t) = ((dng_t2_Result_net_Stream__net_Error_){0});
                (*l30_ret) = ((dng_t2_Result_net_Stream__net_Error_){0});
                { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            }
            (*l14_t) = (*l1_fd);
            (*l15_r) = (&(*l2_msg));
            (*l16_t) = (dng_loc_p = "<std>/net.dng:110:13", dng_net_connect_done((*l14_t), (*l15_r)));
            (*l6_r) = (*l16_t);
            (*l31_state) = ((int64_t)1LL);
            continue;
        }
        l36_is_state = ((*l31_state) == ((int64_t)6LL));
        if (l36_is_state) {
            (*l31_state) = ((int64_t)1LL);
            continue;
        }
        (void)(dng_panic_str(dng_str_lit("tr\341\272\241ng th\303\241i async h\341\273\217ng", 26), NULL));
    }
    dng_panic_cstr("unreachable");
}

static bool dng_f44_net_read_fd(void** dng_env) {
    int64_t* l0_fd = 0;
    int64_t* l1_max = 0;
    dng_str* l2_out = 0;
    dng_str* l3_msg = 0;
    int64_t* l4_t = 0;
    int64_t* l5_t = 0;
    dng_str** l6_r = 0;
    dng_str** l7_r = 0;
    int64_t* l8_t = 0;
    int64_t* l9_r = 0;
    int64_t* l10_t = 0;
    bool* l11_t = 0;
    dng_str* l12_t = 0;
    dng_t7_Result_str__net_Error_* l13_t = 0;
    dng_t7_Result_str__net_Error_* l14_ret = 0;
    int64_t* l15_t = 0;
    bool* l16_t = 0;
    int64_t* l17_t = 0;
    dng_str** l18_r = 0;
    dng_t4_net_Error* l19_t = 0;
    dng_t7_Result_str__net_Error_* l20_t = 0;
    dng_t7_Result_str__net_Error_* l21_ret = 0;
    int64_t* l22_t = 0;
    dng_chan** l23_t = 0;
    int64_t* l24_t = 0;
    bool* l25_cancelled = 0;
    dng_t7_Result_str__net_Error_* l26_ret = 0;
    dng_t4_net_Error* l27_t = 0;
    dng_t7_Result_str__net_Error_* l28_t = 0;
    dng_t7_Result_str__net_Error_* l29_ret = 0;
    int64_t* l30_state = 0;
    dng_chan** l31_tx = 0;
    dng_chan** l32_fut = 0;
    bool l33_cancelled = 0;
    dng_t0_Option_int_ l34_o = {0};
    bool l35_is_state = 0;
    DNG_BT_ENTER("net.read_fd");
    l31_tx = (dng_chan**)dng_env[0];
    l0_fd = (int64_t*)dng_env[1];
    l1_max = (int64_t*)dng_env[2];
    l2_out = (dng_str*)dng_env[3];
    l3_msg = (dng_str*)dng_env[4];
    l4_t = (int64_t*)dng_env[5];
    l5_t = (int64_t*)dng_env[6];
    l6_r = (dng_str**)dng_env[7];
    l7_r = (dng_str**)dng_env[8];
    l8_t = (int64_t*)dng_env[9];
    l9_r = (int64_t*)dng_env[10];
    l10_t = (int64_t*)dng_env[11];
    l11_t = (bool*)dng_env[12];
    l12_t = (dng_str*)dng_env[13];
    l13_t = (dng_t7_Result_str__net_Error_*)dng_env[14];
    l14_ret = (dng_t7_Result_str__net_Error_*)dng_env[15];
    l15_t = (int64_t*)dng_env[16];
    l16_t = (bool*)dng_env[17];
    l17_t = (int64_t*)dng_env[18];
    l18_r = (dng_str**)dng_env[19];
    l19_t = (dng_t4_net_Error*)dng_env[20];
    l20_t = (dng_t7_Result_str__net_Error_*)dng_env[21];
    l21_ret = (dng_t7_Result_str__net_Error_*)dng_env[22];
    l22_t = (int64_t*)dng_env[23];
    l23_t = (dng_chan**)dng_env[24];
    l24_t = (int64_t*)dng_env[25];
    l25_cancelled = (bool*)dng_env[26];
    l26_ret = (dng_t7_Result_str__net_Error_*)dng_env[27];
    l27_t = (dng_t4_net_Error*)dng_env[28];
    l28_t = (dng_t7_Result_str__net_Error_*)dng_env[29];
    l29_ret = (dng_t7_Result_str__net_Error_*)dng_env[30];
    l30_state = (int64_t*)dng_env[31];
    l32_fut = (dng_chan**)dng_env[32];
    for (;;) {
        l35_is_state = ((*l30_state) == ((int64_t)0LL));
        if (l35_is_state) {
            (*l30_state) = ((int64_t)1LL);
            continue;
        }
        l35_is_state = ((*l30_state) == ((int64_t)1LL));
        if (l35_is_state) {
            (*l2_out) = dng_str_lit("", 0);
            (*l3_msg) = dng_str_lit("", 0);
            (*l4_t) = (*l0_fd);
            (*l5_t) = (*l1_max);
            (*l6_r) = (&(*l2_out));
            (*l7_r) = (&(*l3_msg));
            (*l8_t) = (dng_loc_p = "<std>/net.dng:126:17", dng_net_read((*l4_t), (*l5_t), (*l6_r), (*l7_r)));
            (*l9_r) = (*l8_t);
            (*l10_t) = (*l9_r);
            (*l11_t) = ((*l10_t) == ((int64_t)0LL));
            if ((*l11_t)) {
                (*l12_t) = dng_clone_str(&((*l2_out)));
                (*l13_t) = ((dng_t7_Result_str__net_Error_){.tag = 0u, .u.v0 = {(*l12_t)}});
                (*l14_ret) = (*l13_t);
                dng_drop_str(&((*l3_msg)));
                dng_drop_str(&((*l2_out)));
                { dng_t7_Result_str__net_Error_ dng_tmp1 = (*l14_ret); dng_chan_send((*l31_tx), &dng_tmp1); (void)(0); }
                (*l2_out) = ((dng_str){0});
                (*l3_msg) = ((dng_str){0});
                (*l12_t) = ((dng_str){0});
                (*l13_t) = ((dng_t7_Result_str__net_Error_){0});
                (*l14_ret) = ((dng_t7_Result_str__net_Error_){0});
                (*l19_t) = ((dng_t4_net_Error){0});
                (*l20_t) = ((dng_t7_Result_str__net_Error_){0});
                (*l21_ret) = ((dng_t7_Result_str__net_Error_){0});
                (*l23_t) = ((dng_chan*)0);
                (*l26_ret) = ((dng_t7_Result_str__net_Error_){0});
                (*l27_t) = ((dng_t4_net_Error){0});
                (*l28_t) = ((dng_t7_Result_str__net_Error_){0});
                (*l29_ret) = ((dng_t7_Result_str__net_Error_){0});
                { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            }
            (*l15_t) = (*l9_r);
            (*l16_t) = ((*l15_t) != ((int64_t)10LL));
            if ((*l16_t)) {
                (*l17_t) = (*l9_r);
                (*l18_r) = (&(*l3_msg));
                (*l19_t) = (DNG_BT_SITE("<std>/net.dng:130:24") dng_f26_net_to_error((*l17_t), (*l18_r)));
                (*l20_t) = ((dng_t7_Result_str__net_Error_){.tag = 1u, .u.v1 = {(*l19_t)}});
                (*l21_ret) = (*l20_t);
                dng_drop_str(&((*l3_msg)));
                dng_drop_str(&((*l2_out)));
                { dng_t7_Result_str__net_Error_ dng_tmp2 = (*l21_ret); dng_chan_send((*l31_tx), &dng_tmp2); (void)(0); }
                (*l2_out) = ((dng_str){0});
                (*l3_msg) = ((dng_str){0});
                (*l12_t) = ((dng_str){0});
                (*l13_t) = ((dng_t7_Result_str__net_Error_){0});
                (*l14_ret) = ((dng_t7_Result_str__net_Error_){0});
                (*l19_t) = ((dng_t4_net_Error){0});
                (*l20_t) = ((dng_t7_Result_str__net_Error_){0});
                (*l21_ret) = ((dng_t7_Result_str__net_Error_){0});
                (*l23_t) = ((dng_chan*)0);
                (*l26_ret) = ((dng_t7_Result_str__net_Error_){0});
                (*l27_t) = ((dng_t4_net_Error){0});
                (*l28_t) = ((dng_t7_Result_str__net_Error_){0});
                (*l29_ret) = ((dng_t7_Result_str__net_Error_){0});
                { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            }
            (*l22_t) = (*l0_fd);
            (*l23_t) = (dng_loc_p = "<std>/net.dng:131:15", dng_net_wait((*l22_t), ((int64_t)0LL)));
            (*l32_fut) = (*l23_t);
            (*l23_t) = ((dng_chan*)0);
            (*l30_state) = ((int64_t)3LL);
            continue;
        }
        l35_is_state = ((*l30_state) == ((int64_t)2LL));
        if (l35_is_state) {
            (*l27_t) = ((dng_t4_net_Error){.tag = 2u});
            (*l28_t) = ((dng_t7_Result_str__net_Error_){.tag = 1u, .u.v1 = {(*l27_t)}});
            (*l29_ret) = (*l28_t);
            { dng_t7_Result_str__net_Error_ dng_tmp3 = (*l29_ret); dng_chan_send((*l31_tx), &dng_tmp3); (void)(0); }
            (*l2_out) = ((dng_str){0});
            (*l3_msg) = ((dng_str){0});
            (*l12_t) = ((dng_str){0});
            (*l13_t) = ((dng_t7_Result_str__net_Error_){0});
            (*l14_ret) = ((dng_t7_Result_str__net_Error_){0});
            (*l19_t) = ((dng_t4_net_Error){0});
            (*l20_t) = ((dng_t7_Result_str__net_Error_){0});
            (*l21_ret) = ((dng_t7_Result_str__net_Error_){0});
            (*l23_t) = ((dng_chan*)0);
            (*l26_ret) = ((dng_t7_Result_str__net_Error_){0});
            (*l27_t) = ((dng_t4_net_Error){0});
            (*l28_t) = ((dng_t7_Result_str__net_Error_){0});
            (*l29_ret) = ((dng_t7_Result_str__net_Error_){0});
            { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            (void)(dng_panic_str(dng_str_lit("h\303\240m async k\341\272\277t th\303\272c m\303\240 kh\303\264ng tr\341\272\243 v\341\273\201", 44), "<std>/net.dng:132:12"));
        }
        l35_is_state = ((*l30_state) == ((int64_t)3LL));
        if (l35_is_state) {
            (void)(dng_task_wait((*l32_fut)));
            (*l30_state) = ((int64_t)4LL);
            { bool dng_rv = false; DNG_BT_LEAVE(); return dng_rv; }
        }
        l35_is_state = ((*l30_state) == ((int64_t)4LL));
        if (l35_is_state) {
            l33_cancelled = dng_task_cancelled();
            if (l33_cancelled) {
                (*l24_t) = ((int64_t)0);
                dng_drop_rx(&((*l32_fut)));
                (*l32_fut) = ((dng_chan*)0);
                (*l30_state) = ((int64_t)5LL);
                continue;
            }
            { int64_t dng_tmp5 = ((int64_t)0); dng_t0_Option_int_ dng_tmp4 = dng_chan_try_recv((*l32_fut), &dng_tmp5) ? ((dng_t0_Option_int_){.tag = 0u, .u.v0 = {dng_tmp5}}) : ((dng_t0_Option_int_){.tag = 1u}); l34_o = dng_tmp4; }
            { uint32_t dng_tmp6 = l34_o.tag;
            if (dng_tmp6 == 0u) {
                (*l24_t) = l34_o.u.v0.f0;
                dng_drop_rx(&((*l32_fut)));
                (*l32_fut) = ((dng_chan*)0);
                (*l30_state) = ((int64_t)5LL);
                continue;
            } else {
                (*l30_state) = ((int64_t)3LL);
                continue;
            } }
        }
        l35_is_state = ((*l30_state) == ((int64_t)5LL));
        if (l35_is_state) {
            (*l25_cancelled) = dng_task_cancelled();
            if ((*l25_cancelled)) {
                dng_drop_str(&((*l3_msg)));
                dng_drop_str(&((*l2_out)));
                (*l26_ret) = ((dng_t7_Result_str__net_Error_){0});
                { dng_t7_Result_str__net_Error_ dng_tmp7 = (*l26_ret); dng_chan_send((*l31_tx), &dng_tmp7); (void)(0); }
                (*l2_out) = ((dng_str){0});
                (*l3_msg) = ((dng_str){0});
                (*l12_t) = ((dng_str){0});
                (*l13_t) = ((dng_t7_Result_str__net_Error_){0});
                (*l14_ret) = ((dng_t7_Result_str__net_Error_){0});
                (*l19_t) = ((dng_t4_net_Error){0});
                (*l20_t) = ((dng_t7_Result_str__net_Error_){0});
                (*l21_ret) = ((dng_t7_Result_str__net_Error_){0});
                (*l23_t) = ((dng_chan*)0);
                (*l26_ret) = ((dng_t7_Result_str__net_Error_){0});
                (*l27_t) = ((dng_t4_net_Error){0});
                (*l28_t) = ((dng_t7_Result_str__net_Error_){0});
                (*l29_ret) = ((dng_t7_Result_str__net_Error_){0});
                { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            }
            dng_drop_str(&((*l3_msg)));
            dng_drop_str(&((*l2_out)));
            (*l30_state) = ((int64_t)1LL);
            continue;
        }
        (void)(dng_panic_str(dng_str_lit("tr\341\272\241ng th\303\241i async h\341\273\217ng", 26), NULL));
    }
    dng_panic_cstr("unreachable");
}

static bool dng_f45_net_write_fd(void** dng_env) {
    int64_t* l0_fd = 0;
    dng_str* l1_data = 0;
    int64_t* l2_off = 0;
    int64_t* l3_t = 0;
    int64_t* l4_total = 0;
    int64_t* l5_t = 0;
    int64_t* l6_t = 0;
    bool* l7_t = 0;
    int64_t* l8_n = 0;
    dng_str* l9_msg = 0;
    int64_t* l10_t = 0;
    int64_t* l11_t = 0;
    int64_t** l12_r = 0;
    dng_str** l13_r = 0;
    int64_t* l14_t = 0;
    int64_t* l15_r = 0;
    int64_t* l16_t = 0;
    bool* l17_t = 0;
    int64_t* l18_t = 0;
    int64_t* l19_t = 0;
    bool* l20_t = 0;
    int64_t* l21_t = 0;
    dng_chan** l22_t = 0;
    int64_t* l23_t = 0;
    bool* l24_cancelled = 0;
    dng_t8_Result_int__net_Error_* l25_ret = 0;
    int64_t* l26_t = 0;
    dng_str** l27_r = 0;
    dng_t4_net_Error* l28_t = 0;
    dng_t8_Result_int__net_Error_* l29_t = 0;
    dng_t8_Result_int__net_Error_* l30_ret = 0;
    int64_t* l31_t = 0;
    dng_t8_Result_int__net_Error_* l32_t = 0;
    dng_t8_Result_int__net_Error_* l33_ret = 0;
    int64_t* l34_state = 0;
    dng_chan** l35_tx = 0;
    dng_chan** l36_fut = 0;
    bool l37_cancelled = 0;
    dng_t0_Option_int_ l38_o = {0};
    bool l39_is_state = 0;
    DNG_BT_ENTER("net.write_fd");
    l35_tx = (dng_chan**)dng_env[0];
    l0_fd = (int64_t*)dng_env[1];
    l1_data = (dng_str*)dng_env[2];
    l2_off = (int64_t*)dng_env[3];
    l3_t = (int64_t*)dng_env[4];
    l4_total = (int64_t*)dng_env[5];
    l5_t = (int64_t*)dng_env[6];
    l6_t = (int64_t*)dng_env[7];
    l7_t = (bool*)dng_env[8];
    l8_n = (int64_t*)dng_env[9];
    l9_msg = (dng_str*)dng_env[10];
    l10_t = (int64_t*)dng_env[11];
    l11_t = (int64_t*)dng_env[12];
    l12_r = (int64_t**)dng_env[13];
    l13_r = (dng_str**)dng_env[14];
    l14_t = (int64_t*)dng_env[15];
    l15_r = (int64_t*)dng_env[16];
    l16_t = (int64_t*)dng_env[17];
    l17_t = (bool*)dng_env[18];
    l18_t = (int64_t*)dng_env[19];
    l19_t = (int64_t*)dng_env[20];
    l20_t = (bool*)dng_env[21];
    l21_t = (int64_t*)dng_env[22];
    l22_t = (dng_chan**)dng_env[23];
    l23_t = (int64_t*)dng_env[24];
    l24_cancelled = (bool*)dng_env[25];
    l25_ret = (dng_t8_Result_int__net_Error_*)dng_env[26];
    l26_t = (int64_t*)dng_env[27];
    l27_r = (dng_str**)dng_env[28];
    l28_t = (dng_t4_net_Error*)dng_env[29];
    l29_t = (dng_t8_Result_int__net_Error_*)dng_env[30];
    l30_ret = (dng_t8_Result_int__net_Error_*)dng_env[31];
    l31_t = (int64_t*)dng_env[32];
    l32_t = (dng_t8_Result_int__net_Error_*)dng_env[33];
    l33_ret = (dng_t8_Result_int__net_Error_*)dng_env[34];
    l34_state = (int64_t*)dng_env[35];
    l36_fut = (dng_chan**)dng_env[36];
    for (;;) {
        l39_is_state = ((*l34_state) == ((int64_t)0LL));
        if (l39_is_state) {
            (*l2_off) = ((int64_t)0LL);
            (*l3_t) = ((*l1_data)).len;
            (*l4_total) = (*l3_t);
            (*l34_state) = ((int64_t)1LL);
            continue;
        }
        l39_is_state = ((*l34_state) == ((int64_t)1LL));
        if (l39_is_state) {
            (*l5_t) = (*l2_off);
            (*l6_t) = (*l4_total);
            (*l7_t) = ((*l5_t) < (*l6_t));
            if ((*l7_t)) {
            } else {
                (*l34_state) = ((int64_t)2LL);
                continue;
            }
            (*l8_n) = ((int64_t)0LL);
            (*l9_msg) = dng_str_lit("", 0);
            (*l10_t) = (*l0_fd);
            (*l11_t) = (*l2_off);
            (*l12_r) = (&(*l8_n));
            (*l13_r) = (&(*l9_msg));
            (*l14_t) = (dng_loc_p = "<std>/net.dng:141:17", dng_net_write((*l10_t), (*l1_data), (*l11_t), (*l12_r), (*l13_r)));
            (*l15_r) = (*l14_t);
            (*l16_t) = (*l15_r);
            (*l17_t) = ((*l16_t) == ((int64_t)0LL));
            if ((*l17_t)) {
                (*l34_state) = ((int64_t)4LL);
                continue;
            } else {
                (*l34_state) = ((int64_t)5LL);
                continue;
            }
        }
        l39_is_state = ((*l34_state) == ((int64_t)2LL));
        if (l39_is_state) {
            (*l31_t) = (*l4_total);
            (*l32_t) = ((dng_t8_Result_int__net_Error_){.tag = 0u, .u.v0 = {(*l31_t)}});
            (*l33_ret) = (*l32_t);
            dng_drop_str(&((*l1_data)));
            { dng_t8_Result_int__net_Error_ dng_tmp1 = (*l33_ret); dng_chan_send((*l35_tx), &dng_tmp1); (void)(0); }
            (*l1_data) = ((dng_str){0});
            (*l9_msg) = ((dng_str){0});
            (*l22_t) = ((dng_chan*)0);
            (*l25_ret) = ((dng_t8_Result_int__net_Error_){0});
            (*l28_t) = ((dng_t4_net_Error){0});
            (*l29_t) = ((dng_t8_Result_int__net_Error_){0});
            (*l30_ret) = ((dng_t8_Result_int__net_Error_){0});
            (*l32_t) = ((dng_t8_Result_int__net_Error_){0});
            (*l33_ret) = ((dng_t8_Result_int__net_Error_){0});
            { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            dng_drop_str(&((*l1_data)));
            (void)(dng_panic_str(dng_str_lit("h\303\240m async k\341\272\277t th\303\272c m\303\240 kh\303\264ng tr\341\272\243 v\341\273\201", 44), "<std>/net.dng:148:12"));
        }
        l39_is_state = ((*l34_state) == ((int64_t)3LL));
        if (l39_is_state) {
            dng_drop_str(&((*l9_msg)));
            (*l34_state) = ((int64_t)1LL);
            continue;
        }
        l39_is_state = ((*l34_state) == ((int64_t)4LL));
        if (l39_is_state) {
            (*l18_t) = (*l8_n);
            (*l2_off) = dng_add_i64((*l2_off), (*l18_t), "<std>/net.dng:143:13");
            (*l34_state) = ((int64_t)3LL);
            continue;
        }
        l39_is_state = ((*l34_state) == ((int64_t)5LL));
        if (l39_is_state) {
            (*l19_t) = (*l15_r);
            (*l20_t) = ((*l19_t) == ((int64_t)10LL));
            if ((*l20_t)) {
                (*l34_state) = ((int64_t)7LL);
                continue;
            } else {
                (*l34_state) = ((int64_t)11LL);
                continue;
            }
        }
        l39_is_state = ((*l34_state) == ((int64_t)6LL));
        if (l39_is_state) {
            (*l34_state) = ((int64_t)3LL);
            continue;
        }
        l39_is_state = ((*l34_state) == ((int64_t)7LL));
        if (l39_is_state) {
            (*l21_t) = (*l0_fd);
            (*l22_t) = (dng_loc_p = "<std>/net.dng:145:19", dng_net_wait((*l21_t), ((int64_t)1LL)));
            (*l36_fut) = (*l22_t);
            (*l22_t) = ((dng_chan*)0);
            (*l34_state) = ((int64_t)8LL);
            continue;
        }
        l39_is_state = ((*l34_state) == ((int64_t)8LL));
        if (l39_is_state) {
            (void)(dng_task_wait((*l36_fut)));
            (*l34_state) = ((int64_t)9LL);
            { bool dng_rv = false; DNG_BT_LEAVE(); return dng_rv; }
        }
        l39_is_state = ((*l34_state) == ((int64_t)9LL));
        if (l39_is_state) {
            l37_cancelled = dng_task_cancelled();
            if (l37_cancelled) {
                (*l23_t) = ((int64_t)0);
                dng_drop_rx(&((*l36_fut)));
                (*l36_fut) = ((dng_chan*)0);
                (*l34_state) = ((int64_t)10LL);
                continue;
            }
            { int64_t dng_tmp3 = ((int64_t)0); dng_t0_Option_int_ dng_tmp2 = dng_chan_try_recv((*l36_fut), &dng_tmp3) ? ((dng_t0_Option_int_){.tag = 0u, .u.v0 = {dng_tmp3}}) : ((dng_t0_Option_int_){.tag = 1u}); l38_o = dng_tmp2; }
            { uint32_t dng_tmp4 = l38_o.tag;
            if (dng_tmp4 == 0u) {
                (*l23_t) = l38_o.u.v0.f0;
                dng_drop_rx(&((*l36_fut)));
                (*l36_fut) = ((dng_chan*)0);
                (*l34_state) = ((int64_t)10LL);
                continue;
            } else {
                (*l34_state) = ((int64_t)8LL);
                continue;
            } }
        }
        l39_is_state = ((*l34_state) == ((int64_t)10LL));
        if (l39_is_state) {
            (*l24_cancelled) = dng_task_cancelled();
            if ((*l24_cancelled)) {
                dng_drop_str(&((*l9_msg)));
                dng_drop_str(&((*l1_data)));
                (*l25_ret) = ((dng_t8_Result_int__net_Error_){0});
                { dng_t8_Result_int__net_Error_ dng_tmp5 = (*l25_ret); dng_chan_send((*l35_tx), &dng_tmp5); (void)(0); }
                (*l1_data) = ((dng_str){0});
                (*l9_msg) = ((dng_str){0});
                (*l22_t) = ((dng_chan*)0);
                (*l25_ret) = ((dng_t8_Result_int__net_Error_){0});
                (*l28_t) = ((dng_t4_net_Error){0});
                (*l29_t) = ((dng_t8_Result_int__net_Error_){0});
                (*l30_ret) = ((dng_t8_Result_int__net_Error_){0});
                (*l32_t) = ((dng_t8_Result_int__net_Error_){0});
                (*l33_ret) = ((dng_t8_Result_int__net_Error_){0});
                { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            }
            (*l34_state) = ((int64_t)6LL);
            continue;
        }
        l39_is_state = ((*l34_state) == ((int64_t)11LL));
        if (l39_is_state) {
            (*l26_t) = (*l15_r);
            (*l27_r) = (&(*l9_msg));
            (*l28_t) = (DNG_BT_SITE("<std>/net.dng:147:24") dng_f26_net_to_error((*l26_t), (*l27_r)));
            (*l29_t) = ((dng_t8_Result_int__net_Error_){.tag = 1u, .u.v1 = {(*l28_t)}});
            (*l30_ret) = (*l29_t);
            dng_drop_str(&((*l9_msg)));
            dng_drop_str(&((*l1_data)));
            { dng_t8_Result_int__net_Error_ dng_tmp6 = (*l30_ret); dng_chan_send((*l35_tx), &dng_tmp6); (void)(0); }
            (*l1_data) = ((dng_str){0});
            (*l9_msg) = ((dng_str){0});
            (*l22_t) = ((dng_chan*)0);
            (*l25_ret) = ((dng_t8_Result_int__net_Error_){0});
            (*l28_t) = ((dng_t4_net_Error){0});
            (*l29_t) = ((dng_t8_Result_int__net_Error_){0});
            (*l30_ret) = ((dng_t8_Result_int__net_Error_){0});
            (*l32_t) = ((dng_t8_Result_int__net_Error_){0});
            (*l33_ret) = ((dng_t8_Result_int__net_Error_){0});
            { bool dng_rv = true; DNG_BT_LEAVE(); return dng_rv; }
            (*l34_state) = ((int64_t)6LL);
            continue;
        }
        (void)(dng_panic_str(dng_str_lit("tr\341\272\241ng th\303\241i async h\341\273\217ng", 26), NULL));
    }
    dng_panic_cstr("unreachable");
}

static void dng_f46_main(void) {
    dng_chan* l0_rx = 0;
    dng_chan** l1_r = 0;
    DNG_BT_ENTER("main");
    l0_rx = (DNG_BT_SITE(NULL) dng_f16_main());
    l1_r = (&l0_rx);
    (void)(dng_run_loop((*l1_r)));
    dng_drop_rx(&(l0_rx));
    DNG_BT_LEAVE();
}


int main(void) {
    dng_rt_init();
    dng_f46_main();
    return dng_rt_exit();
}
