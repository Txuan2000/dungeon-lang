#define DG_BT 1
/* Dungeon C runtime (embedded by dg-cgen). All symbols are prefixed `dg_`. */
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
#if defined(_WIN32) && defined(DG_WINDOWS_H) /* set by dg-cgen when threads / OS random are used */
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <ntsecapi.h> /* RtlGenRandom */
#ifdef DG_NET
#include <winsock2.h>
#include <ws2tcpip.h>
#endif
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

#ifdef DG_BT
#define DG_BT_N 64
#define DG_BT_MAXLINES 20
typedef struct { const char* fn; const char* site; } dg_bt_ent;
static _Thread_local dg_bt_ent dg_bt_stk[DG_BT_N];
static _Thread_local int64_t dg_bt_n;
static _Thread_local const char* dg_bt_site_v;
static _Thread_local char dg_cb_bt[4096]; /* backtrace of a panic caught in a C callback, printed when it is re-raised */
static _Thread_local int dg_bt_reraise;
static inline void dg_bt_push(const char* fn) {
    dg_bt_ent* e = &dg_bt_stk[dg_bt_n & (DG_BT_N - 1)];
    e->fn = fn;
    e->site = dg_bt_site_v;
    dg_bt_site_v = NULL;
    dg_bt_n++;
}
#define DG_BT_ENTER(fn) dg_bt_push(fn)
#define DG_BT_LEAVE() (dg_bt_n--)
#define DG_BT_SITE(L) dg_bt_site_v = (L),
#define DG_BT_SAVE() int64_t dg_bt_sv = dg_bt_n
#define DG_BT_RESTORE() (dg_bt_n = dg_bt_sv)
static void dg_bt_cat(char* b, size_t cap, size_t* n, const char* s, size_t len) {
    if (*n + len >= cap) len = cap - 1 - *n;
    memcpy(b + *n, s, len);
    *n += len;
}
static void dg_bt_cats(char* b, size_t cap, size_t* n, const char* s) { dg_bt_cat(b, cap, n, s, strlen(s)); }
/* ` (file:line)`: the location without its column; nothing if there is none. */
static void dg_bt_cat_loc(char* b, size_t cap, size_t* n, const char* loc) {
    if (!loc || !*loc) return;
    size_t len = strlen(loc), k = len;
    while (k > 0 && loc[k - 1] != ':') k--;
    if (k > 1) len = k - 1;
    dg_bt_cats(b, cap, n, " (");
    dg_bt_cat(b, cap, n, loc, len);
    dg_bt_cats(b, cap, n, ")");
}
/* Innermost first: `  trong f (loc)` for the panicking function, `  gọi từ g (site)` for each caller. */
static bool dg_bt_same(const char* a, const char* b) { return a == b || (a && b && strcmp(a, b) == 0); }
#define DG_BT_E(i) dg_bt_stk[(i) & (DG_BT_N - 1)]
/* At most DG_BT_MAXLINES lines; a run of identical frames (recursion) is one line plus a repeat count. Only the last
   DG_BT_N frames are kept, the rest are counted in `… N khung nữa`. */
static void dg_bt_fmt(char* b, size_t cap, const char* L) {
    size_t n = 0;
    int64_t d = dg_bt_n, lo = d > DG_BT_N ? d - DG_BT_N : 0, j = d - 1, used = 0, lines = 0;
    char t[64];
    while (j >= lo && lines < DG_BT_MAXLINES) {
        const char* loc = j == d - 1 ? L : DG_BT_E(j + 1).site;
        int64_t k = j;
        if (j != d - 1)
            while (k - 1 >= lo && dg_bt_same(DG_BT_E(k - 1).fn, DG_BT_E(j).fn) && dg_bt_same(DG_BT_E(k).site, loc)) k--;
        dg_bt_cats(b, cap, &n, j == d - 1 ? "  trong " : "  gọi từ ");
        dg_bt_cats(b, cap, &n, DG_BT_E(j).fn);
        dg_bt_cat_loc(b, cap, &n, loc);
        dg_bt_cats(b, cap, &n, "\n");
        lines++;
        if (j > k) {
            int m = snprintf(t, sizeof t, "  … lặp lại thêm %lld lần\n", (long long)(j - k));
            dg_bt_cat(b, cap, &n, t, (size_t)m);
            lines++;
        }
        used += j - k + 1;
        j = k - 1;
    }
    if (d > used) {
        int m = snprintf(t, sizeof t, "  … %lld khung nữa\n", (long long)(d - used));
        dg_bt_cat(b, cap, &n, t, (size_t)m);
    }
    b[n] = 0;
}
#else
#define DG_BT_ENTER(fn) ((void)0)
#define DG_BT_LEAVE() ((void)0)
#define DG_BT_SITE(L)
#define DG_BT_SAVE()
#define DG_BT_RESTORE() ((void)0)
#endif

#ifdef DG_THREADS
static void dg_task_cancel_on_panic(void);
#endif
static _Noreturn DG_COLD void dg_panic_at(const char* L, const char* msg, int64_t len) {
#ifndef DG_NO_CB_CATCH
    if (dg_cb_jmp) {
        dg_cb_loc = L;
#ifdef DG_BT
        if (dg_bt_reraise) dg_bt_reraise = 0; else dg_bt_fmt(dg_cb_bt, sizeof dg_cb_bt, L);
#endif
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
#ifdef DG_BT
    {
        char bt[4096];
        if (dg_bt_reraise) fputs(dg_cb_bt, stderr);
        else { dg_bt_fmt(bt, sizeof bt, L); fputs(bt, stderr); }
    }
#endif
    fflush(stderr);
#ifdef DG_THREADS
    dg_task_cancel_on_panic(); /* async: drop the frames of the group's other children before exiting */
#endif
    exit(101);
}
static _Noreturn DG_COLD void dg_panic_bytes(const char* msg, int64_t len) { dg_panic_at(dg_loc_p, msg, len); }
static inline void dg_cabi_in(void) { dg_cabi_depth++; }
static DG_COLD void dg_cb_reraise(void) {
    char buf[sizeof dg_cb_msg];
    int64_t n = dg_cb_len;
    memcpy(buf, dg_cb_msg, (size_t)n);
    dg_cb_pend = 0;
#ifdef DG_BT
    dg_bt_reraise = 1;
#endif
    dg_panic_at(dg_cb_loc, buf, n);
}
static inline void dg_cabi_out(void) {
    dg_cabi_depth--;
    if (dg_cb_pend) dg_cb_reraise();
}
static _Noreturn DG_COLD void dg_panic_cstr(const char* msg) { dg_panic_bytes(msg, (int64_t)strlen(msg)); }
static _Noreturn DG_COLD void dg_panic_cstr_at(const char* L, const char* msg) { dg_panic_at(L, msg, (int64_t)strlen(msg)); }

/* ---- stack overflow: `panic: tràn ngăn xếp (đệ quy quá sâu)` on stderr, exit 101 (no unwinding, no frames dropped).
   Windows: vectored exception handler + SetThreadStackGuarantee (the handler needs stack to run).
   POSIX (not wasi): SIGSEGV/SIGBUS on a per-thread sigaltstack; only faults near the thread's stack limit count. */
#define DG_SO_MSG "panic: tr\xC3\xA0n ng\xC4\x83n x\xE1\xBA\xBFp (\xC4\x91\xE1\xBB\x87 quy qu\xC3\xA1 s\xC3\xA2u)\n"
#if defined(_WIN32)
#ifndef DG_WINDOWS_H /* no <windows.h>: declare what we call (types compatible with the real prototypes) */
__declspec(dllimport) void* __stdcall AddVectoredExceptionHandler(unsigned long, void*);
__declspec(dllimport) int __stdcall SetThreadStackGuarantee(unsigned long*);
__declspec(dllimport) void* __stdcall GetStdHandle(unsigned long);
__declspec(dllimport) int __stdcall WriteFile(void*, const void*, unsigned long, unsigned long*, void*);
__declspec(dllimport) void __stdcall ExitProcess(unsigned int);
#endif
/* EXCEPTION_POINTERS starts with a pointer to EXCEPTION_RECORD, whose first field is the DWORD code */
static long __stdcall dg_so_handler(void* info) {
    if (**(unsigned long**)info != 0xC00000FDUL) return 0; /* EXCEPTION_CONTINUE_SEARCH */
    static volatile long once = 0;
    if (__atomic_exchange_n(&once, 1, __ATOMIC_ACQ_REL)) for (;;) {} /* another thread is already exiting */
    fflush(stdout);
    unsigned long n;
    WriteFile(GetStdHandle((unsigned long)-12), DG_SO_MSG, (unsigned long)(sizeof DG_SO_MSG - 1), &n, NULL);
    ExitProcess(101);
    return 0;
}
static void dg_stack_guard_thread(void) { unsigned long g = 65536; SetThreadStackGuarantee(&g); }
static void dg_stack_guard_init(void) {
#ifdef DG_WINDOWS_H
    AddVectoredExceptionHandler(1, (PVECTORED_EXCEPTION_HANDLER)dg_so_handler);
#else
    AddVectoredExceptionHandler(1, (void*)dg_so_handler);
#endif
    dg_stack_guard_thread();
}
#elif !defined(__wasi__) && !defined(__wasm__)
#include <signal.h>
#include <pthread.h>
#include <unistd.h>
static __thread char* dg_so_lo; /* lowest address of this thread's stack */
static void dg_so_handler(int sig, siginfo_t* si, void* uc) {
    (void)uc;
    char* a = (char*)si->si_addr;
    if (dg_so_lo && a >= dg_so_lo - ((size_t)1 << 20) && a < dg_so_lo + ((size_t)128 << 10)) {
        fflush(stdout);
        ssize_t r = write(2, DG_SO_MSG, sizeof DG_SO_MSG - 1);
        (void)r;
        _exit(101);
    }
    signal(sig, SIG_DFL); /* a real wild access: return and fault again with the default action */
}
static void dg_stack_guard_thread(void) {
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
    dg_so_lo = (char*)lo;
#elif defined(__APPLE__)
    pthread_t me = pthread_self();
    dg_so_lo = (char*)pthread_get_stackaddr_np(me) - pthread_get_stacksize_np(me); /* addr is the top */
#endif
}
static void dg_stack_guard_init(void) {
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = dg_so_handler;
    sa.sa_flags = SA_SIGINFO | SA_ONSTACK;
    sigemptyset(&sa.sa_mask);
    sigaction(SIGSEGV, &sa, NULL);
    sigaction(SIGBUS, &sa, NULL);
    dg_stack_guard_thread();
}
#else
static void dg_stack_guard_thread(void) {}
static void dg_stack_guard_init(void) {}
#endif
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
/* sign test picked by the preprocessor: an unsigned `a < 0` trips gcc -Wtype-limits (-Wextra -Werror) */
#define DG_ISNEG_0(a) 0
#define DG_ISNEG_1(a) ((a) < 0)
#define DG_ISNEG(S, a) DG_ISNEG_##S(a)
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
static inline T dg_abs_##K(T a, const char* L) { return DG_ISNEG(S, a) ? dg_neg_##K(a, L) : a; } \
static inline T dg_shl_##K(T a, T b, const char* L) { \
    /* negative (signed) or >= BITS as one unsigned compare; huge u64 counts land here too */ \
    if ((uint64_t)(int64_t)b >= (uint64_t)(BITS)) dg_panic_overflow(L); \
    return (T)((UT)a << (int)b); } \
static inline T dg_shr_##K(T a, T b, const char* L) { \
    if ((uint64_t)(int64_t)b >= (uint64_t)(BITS)) dg_panic_overflow(L); \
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

/* now + ms without int64 overflow (ms <= 0 counts as 0): a huge timeout must mean "far away", not a wrapped past deadline. */
static inline int64_t dg_deadline(int64_t now, int64_t ms) {
    if (ms <= 0) return now;
    return ms > INT64_MAX - now ? INT64_MAX : now + ms;
}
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
static dg_str dg_array_to_str(const void* data, int64_t n);
/* NUL-terminated C string -> str; invalid UTF-8 becomes U+FFFD (a str must be valid: the decoders read ahead by lead byte). */
static dg_str dg_ptr_to_str(const void* p) { return dg_array_to_str(p, p ? (int64_t)strlen((const char*)p) : 0); }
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

/* True on every thread started by `dg_scope_spawn`; false on the thread that runs `main` and the async executor. */
static _Thread_local bool dg_in_thread;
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
static DWORD WINAPI dg_thread_main(LPVOID t) { dg_in_thread = true; dg_stack_guard_thread(); ((dg_thread*)t)->run((dg_thread*)t); return 0; }
static bool dg_os_start(dg_thread* t) { t->os = CreateThread(NULL, 0, dg_thread_main, t, 0, NULL); return t->os != NULL; }
static void dg_os_join(dg_thread* t) { WaitForSingleObject(t->os, INFINITE); CloseHandle(t->os); }
#else
static void* dg_thread_main(void* t) { dg_in_thread = true; dg_stack_guard_thread(); ((dg_thread*)t)->run((dg_thread*)t); return NULL; }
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
static void dg_task_wake(void* t);
static void dg_wake(void* t);
static void dg_group_done(void* g);
typedef struct dg_chan {
    dg_mutex m;
    dg_cond c;
    int64_t refs; /* atomic: every Sender and Receiver end */
    int64_t senders; /* live Sender ends; guarded by m */
    char* buf;
    int64_t head, len, cap;
    void* waiter; /* async: task to wake on send */
    void* group;  /* async: group notified on send */
    void* task;   /* async: the unfinished task that will send the value (cancellation) */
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
    void* wk = c->waiter;
    void* grp = c->group;
    c->waiter = c->group = c->task = NULL;
    dg_cond_broadcast(&c->c);
    dg_unlock(&c->m);
    if (wk) dg_wake(wk);
    if (grp) dg_group_done(grp);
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
    void* wk = NULL;
    if (--c->senders == 0) { /* wake receivers: they panic */
        dg_cond_broadcast(&c->c);
        wk = c->waiter; /* an async waiter retries and reports the closed channel (dg_task_wait) */
        c->waiter = NULL;
    }
    dg_unlock(&c->m);
    if (wk) dg_wake(wk);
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

/* ---------------------------------------------------------------- std.task (async/await, 5.5) */
/* A single-threaded executor. A future is a `dg_chan` with one value; a task is a heap closure
   (`dg_clo`) whose poll returns true when finished. `dg_chan_send` wakes the task registered by
   `dg_task_wait` (and notifies the group registered by `dg_group_add`). Timers live in a binary
   heap ordered by (deadline, creation order). `dg_io_wait` is the one place the loop blocks: the
   socket readiness of `std.net` plugs in there (poll / an IOCP with the timeout of the earliest timer). */

/* Cancellation (see `dg_task_cancel_on_panic`): a task knows the group it is a child of (`grp`, in that
   group's `children` list), the groups it owns while awaiting `task.group` (`groups`, innermost first)
   and, during its eager first poll, the task that called it (`parent`). */
typedef struct dg_task {
    dg_clo* clo;
    bool (*poll)(dg_clo*); /* per backend calling convention */
    struct dg_task* next;  /* ready queue link */
    struct dg_task* rnext; /* remote wake list link (see dg_wake) */
    bool queued;
    bool eager;             /* running its first poll, inside the caller's call stack */
    bool cancelled;         /* resumed only to unwind: `dg_task_cancelled()` */
    uint8_t mark;           /* panic path: 1 = on the chain of the panicking task, 2 = cancelled, 3 = chain, handled */
    struct dg_group* grp;
    struct dg_task *gprev, *gnext, *parent;
    struct dg_group* groups;
    dg_chan* waiting;      /* future this task is suspended on */
} dg_task;
typedef struct dg_group {
    int64_t pending;
    dg_task* waiter;
    dg_task* owner;
    struct dg_group* up;
    dg_task* children;
} dg_group;
typedef struct { int64_t at, seq; dg_chan* c; } dg_timer;

static dg_task* dg_cur_task;
static dg_task *dg_rq_head, *dg_rq_tail;
static dg_timer* dg_timers;
static int64_t dg_ntimers, dg_captimers, dg_timer_seq;
static int64_t dg_loop_now = -1; /* ms; refreshed once per event-loop turn: timers made in one turn share a base */

static int64_t dg_now_ms(void) {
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
static void dg_io_wait(int64_t ms) {
    if (ms <= 0) return;
#ifdef _WIN32
    Sleep((DWORD)(ms > 0x7fffffff ? 0x7fffffff : ms));
#else
    struct timespec ts = { (time_t)(ms / 1000), (long)(ms % 1000) * 1000000L };
    nanosleep(&ts, NULL);
#endif
}
static void dg_task_wake(void* p) {
    dg_task* t = (dg_task*)p;
    if (!t || t->queued) return;
    t->queued = true;
    t->next = NULL;
    if (dg_rq_tail) dg_rq_tail->next = t; else dg_rq_head = t;
    dg_rq_tail = t;
}
/* Thread safety of the executor. All executor state (ready queue, timers, groups, `dg_cur_task`, socket
   waiters) belongs to the thread that runs `main`: only it polls tasks. `std.thread` threads can reach it
   in exactly one way: `dg_chan_send` / `dg_drop_tx` on a channel an async task waits on (`await rx.recv()`),
   which would call `dg_task_wake`. From a thread that wake goes to a mutex-protected list instead
   (`dg_wake`); the executor thread moves it into the ready queue in `dg_run_ready`, i.e. before every
   deadlock check. A thread cannot be alive while the loop idles: threads belong to a `thread.scope`, whose
   body is plain code on the executor thread and joins them all before it returns, and the loop only runs from
   `async fn main`'s suspension points. So nothing ever has to interrupt the loop's blocking wait (no
   IOCP post / self-pipe), and "nothing runnable" is never decided while a remote waker could still exist.
   Starting executor work from a thread (an `async fn` call, a sleep) is a runtime panic (`dg_exec_only`). */
static dg_mutex dg_rmx;
static bool dg_rinit;
static dg_task* dg_rhead;
static void dg_exec_only(void) {
    if (dg_in_thread) {
        dg_panic_cstr("không gọi được `async fn` / `task.sleep_ms` từ trong thread: executor chỉ chạy trên thread của `main`");
    }
}
static void dg_wake(void* p) {
    if (!dg_in_thread) { dg_task_wake(p); return; }
    dg_task* t = (dg_task*)p;
    dg_lock(&dg_rmx);
    t->rnext = dg_rhead;
    dg_rhead = t;
    dg_unlock(&dg_rmx);
}
static void dg_remote_drain(void) {
    if (!dg_rinit) return;
    dg_lock(&dg_rmx);
    dg_task* t = dg_rhead;
    dg_rhead = NULL;
    dg_unlock(&dg_rmx);
    dg_task* rev = NULL; /* the list is LIFO: restore arrival order */
    while (t) { dg_task* n = t->rnext; t->rnext = rev; rev = t; t = n; }
    while (rev) { dg_task* n = rev->rnext; rev->rnext = NULL; dg_task_wake(rev); rev = n; }
}
static void dg_group_done(void* p) {
    dg_group* g = (dg_group*)p;
    if (--g->pending == 0 && g->waiter) { dg_task_wake(g->waiter); g->waiter = NULL; }
}
static bool dg_poll_c(dg_clo* c) { return ((bool (*)(void**))c->code)(c->env); }
static void dg_group_unlink(dg_task* t) {
    if (!t->grp) return;
    if (t->gprev) t->gprev->gnext = t->gnext; else t->grp->children = t->gnext;
    if (t->gnext) t->gnext->gprev = t->gprev;
    t->grp = NULL;
}
static bool dg_task_cancelled(void) { return dg_cur_task && dg_cur_task->cancelled; }
static bool dg_task_run(dg_task* t) { /* true: finished (t is freed) */
    dg_task* prev = dg_cur_task;
    dg_cur_task = t;
    t->waiting = NULL;
    bool fin = t->poll(t->clo);
    dg_cur_task = prev;
    if (fin) { dg_group_unlink(t); dg_drop_clo(&t->clo); dg_free(t); } else t->eager = false;
    return fin;
}
/* Takes ownership of the poll closure and polls it once, right now (an async call runs eagerly
   until its first suspension). */
static void dg_task_spawn(dg_clo* c, bool (*poll)(dg_clo*)) {
    dg_exec_only();
    dg_task* t = (dg_task*)dg_alloc(sizeof *t);
    memset(t, 0, sizeof *t);
    t->clo = c;
    t->poll = poll;
    t->parent = dg_cur_task;
    if (c->envn > 0) { /* `asynclower` puts the result Sender first: the future knows its task */
        dg_chan* tx = *(dg_chan**)c->env[0];
        if (tx) tx->task = t;
    }
    if (dg_loop_now < 0) dg_loop_now = dg_now_ms();
    t->eager = true;
    dg_task_run(t); /* frees t when it finishes at once */
}
static void dg_task_wait(dg_chan* c) {
    if (!dg_rinit) { dg_mutex_init(&dg_rmx); dg_rinit = true; } /* before any thread can hold a waiter */
    dg_lock(&c->m);
    if (c->len > 0) dg_task_wake(dg_cur_task);
    else if (c->senders == 0) {
        dg_unlock(&c->m);
        dg_panic_cstr("kênh đã đóng: mọi Sender đã bị hủy");
    } else if (c->waiter && c->waiter != dg_cur_task) {
        dg_unlock(&c->m);
        dg_panic_cstr("hai task cùng đợi một kênh: mỗi kênh chỉ có một task đợi tại một thời điểm");
    } else c->waiter = dg_cur_task;
    dg_cur_task->waiting = c;
    dg_unlock(&c->m);
}
static dg_group* dg_group_new(void) {
    dg_group* g = (dg_group*)dg_alloc(sizeof *g);
    memset(g, 0, sizeof *g);
    g->owner = dg_cur_task;
    if (g->owner) { g->up = g->owner->groups; g->owner->groups = g; }
    return g;
}
static dg_chan* dg_group_add(dg_group* g, dg_chan* c) {
    dg_lock(&c->m);
    if (c->len == 0) {
        c->group = g;
        g->pending++;
        dg_task* t = (dg_task*)c->task;
        if (t && !t->grp) { /* join the group's children list */
            t->grp = g;
            t->gprev = NULL;
            t->gnext = g->children;
            if (g->children) g->children->gprev = t;
            g->children = t;
        }
    }
    dg_unlock(&c->m);
    return c;
}
static bool dg_group_wait(dg_group* g) {
    if (g->pending == 0) return true;
    g->waiter = dg_cur_task;
    return false;
}
static void dg_group_end(dg_group* g) {
    if (g->owner) {
        dg_group** pp = &g->owner->groups;
        while (*pp && *pp != g) pp = &(*pp)->up;
        if (*pp) *pp = g->up;
    }
    dg_free(g);
}
static bool dg_timer_less(const dg_timer* a, const dg_timer* b) { return a->at < b->at || (a->at == b->at && a->seq < b->seq); }
static dg_chan* dg_task_sleep(int64_t ms) {
    dg_exec_only();
    dg_chan* c = dg_chan_new(1, NULL);
    if (dg_ntimers == dg_captimers) {
        dg_captimers = dg_captimers ? dg_captimers * 2 : 64;
        dg_timers = (dg_timer*)realloc(dg_timers, (size_t)dg_captimers * sizeof(dg_timer)); /* not dg_realloc: process-lifetime state */
        if (!dg_timers) dg_panic_oom();
    }
    if (dg_loop_now < 0) dg_loop_now = dg_now_ms();
    dg_timer t = { dg_deadline(dg_loop_now, ms), dg_timer_seq++, c };
    int64_t i = dg_ntimers++;
    while (i > 0 && dg_timer_less(&t, &dg_timers[(i - 1) / 2])) { dg_timers[i] = dg_timers[(i - 1) / 2]; i = (i - 1) / 2; }
    dg_timers[i] = t;
    return c;
}
static dg_timer dg_timer_pop(void) {
    dg_timer top = dg_timers[0], last = dg_timers[--dg_ntimers];
    int64_t i = 0;
    for (;;) {
        int64_t k = 2 * i + 1;
        if (k >= dg_ntimers) break;
        if (k + 1 < dg_ntimers && dg_timer_less(&dg_timers[k + 1], &dg_timers[k])) k++;
        if (!dg_timer_less(&dg_timers[k], &last)) break;
        dg_timers[i] = dg_timers[k];
        i = k;
    }
    if (dg_ntimers > 0) dg_timers[i] = last;
    return top;
}
/* Structured cancellation, run by the panic path (after the message and backtrace are printed) when
   no handler catches the panic. A panic in a child of `task.group` cancels the group: every other
   child is resumed at its suspension point with `dg_task_cancelled()` true; the code the front end
   emits after every `await` then runs the same drops as a `return` and finishes the task, so it runs no
   user code and frees what it owns. Sub-groups of a cancelled child (and a task it awaits directly) are
   cancelled first. Then the panic is re-raised in the group's awaiter, and so on up through enclosing
   groups: the language has no way to catch a panic, so the re-raise ends the process (code 101, the
   message/location/backtrace printed are the child's). The tasks on that chain (the panicking one and
   the awaiters above it) are left as they are. A panic in `main` or a detached task cancels only the
   groups it is itself inside. */
static dg_task* dg_task_up(dg_task* y) { return y->grp ? y->grp->owner : (y->eager ? y->parent : NULL); }
static void dg_task_cancel(dg_task* c) {
    c->mark = 2;
    for (dg_group* g = c->groups; g; g = g->up)
        for (;;) {
            dg_task* d = g->children;
            while (d && d->mark) d = d->gnext;
            if (!d) break;
            dg_task_cancel(d);
        }
    if (c->waiting) { /* a task awaited directly (not through a group) goes with this one */
        dg_chan* w = c->waiting;
        c->waiting = NULL;
        dg_lock(&w->m);
        if (w->waiter == c) w->waiter = NULL;
        dg_unlock(&w->m);
        if (w->task && !((dg_task*)w->task)->mark) dg_task_cancel((dg_task*)w->task);
    }
    c->cancelled = true;
    if (!dg_task_run(c)) dg_group_unlink(c); /* did not finish: stays allocated */
}
static void dg_task_cancel_on_panic(void) {
    dg_task* x = dg_cur_task;
    if (!x || dg_in_thread) return; /* a thread panic just ends the process: `dg_cur_task` is the executor's */
    for (dg_task* y = x; y && !y->mark; y = dg_task_up(y)) y->mark = 1;
    dg_rq_head = dg_rq_tail = NULL; /* nothing but the cancelled tasks runs from here on */
    for (dg_task* y = x; y && y->mark == 1; y = dg_task_up(y)) {
        y->mark = 3;
        for (dg_group* g = y->groups; g; g = g->up)
            for (;;) {
                dg_task* d = g->children;
                while (d && d->mark) d = d->gnext;
                if (!d) break;
                dg_task_cancel(d);
            }
    }
    while (dg_ntimers > 0) { dg_timer t = dg_timer_pop(); dg_drop_tx(&t.c); } /* stale sleepers */
#ifdef DG_ALLOC_CHECK
    fprintf(stderr, "dg: live allocations after cancel: %lld\n", (long long)dg_live_allocs);
#endif
}
#ifdef DG_NET
static int64_t dg_nwaiters;
#ifndef _WIN32
typedef struct { int64_t fd; int ev; dg_chan* c; } dg_waiter; /* ev: 0 = readable, 1 = writable */
static dg_waiter* dg_waiters;
static int64_t dg_capwaiters;
#endif
static void dg_net_poll(int64_t wait_ms);
#endif
static void dg_run_ready(void) {
    for (;;) {
        dg_remote_drain(); /* wakes sent by threads while the executor thread was in a thread.scope */
        if (!dg_rq_head) return;
        while (dg_rq_head) {
            dg_task* t = dg_rq_head;
            dg_rq_head = t->next;
            if (!dg_rq_head) dg_rq_tail = NULL;
            t->queued = false;
            dg_task_run(t);
        }
    }
}
static bool dg_chan_has(dg_chan* c) {
    dg_lock(&c->m);
    bool r = c->len > 0;
    dg_unlock(&c->m);
    return r;
}
/* Runs ready tasks and timers until `rx` has its value; panics when nothing is left that could
   produce it. Due timers fire one at a time, in (deadline, creation) order, and the ready queue is
   drained after each (like a JS timer callback followed by its microtasks). While a timer's tasks run,
   the clock timers are based on is that timer's deadline, so the order of events does not depend on
   how late the loop woke up. */
static void dg_run_loop(dg_chan* rx) {
    for (;;) {
        dg_run_ready();
        if (dg_chan_has(rx)) return;
#ifdef DG_NET
        int64_t nw = dg_nwaiters;
#else
        int64_t nw = 0;
#endif
        if (dg_ntimers == 0 && nw == 0) dg_panic_cstr("bế tắc: không còn task nào chạy được nhưng `main` chưa xong");
        int64_t now = dg_now_ms();
        int64_t wait = dg_ntimers > 0 ? (dg_timers[0].at > now ? dg_timers[0].at - now : 0) : -1;
#ifdef DG_NET
        if (nw > 0) dg_net_poll(wait); /* sockets: poll with the earliest timer as timeout */
        else
#endif
        if (wait > 0) dg_io_wait(wait);
        now = dg_now_ms();
        dg_loop_now = now;
        while (dg_ntimers > 0 && dg_timers[0].at <= now) {
            dg_timer t = dg_timer_pop();
            dg_loop_now = t.at;
            uint8_t z = 0;
            dg_chan_send(t.c, &z);
            dg_drop_tx(&t.c);
            dg_run_ready();
            if (dg_chan_has(rx)) return;
        }
    }
}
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
    dg_stack_guard_init();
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
#ifdef _WIN32
__declspec(dllimport) int __stdcall MoveFileExW(const wchar_t*, const wchar_t*, unsigned long);
__declspec(dllimport) unsigned long __stdcall GetLastError(void);
#define DG_MoveFileExW MoveFileExW
#define DG_GetLastError GetLastError
#endif
static int64_t dg_fs_rename(dg_str from, dg_str to, dg_str* err) {
    dg_pc* a = dg_pc_new(from);
    dg_pc* b = dg_pc_new(to);
    if (!a || !b) {
        dg_free(a);
        dg_free(b);
        return dg_fs_fail(from, EINVAL, err);
    }
#ifdef _WIN32
    /* atomic replace of an existing target; prototypes declared here because <windows.h> is optional */
    errno = 0;
    int r = DG_MoveFileExW(a, b, 0x1 /* REPLACE_EXISTING */ | 0x8 /* WRITE_THROUGH */) ? 0 : -1;
    if (r != 0) {
        unsigned long le = DG_GetLastError();
        errno = (le == 2 || le == 3) ? ENOENT : le == 5 ? EACCES : EIO;
    }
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

/* ================================================================ std.process, os.exe_path */
/* os.exe_path: absolute path of the running executable, "" when the OS cannot tell. */
#ifdef __APPLE__
#include <mach-o/dyld.h>
#endif
#if defined(_WIN32) && !defined(DG_WINDOWS_H)
__declspec(dllimport) unsigned long __stdcall GetModuleFileNameW(void*, wchar_t*, unsigned long);
#endif
static void dg_os_exe_path(dg_str* out) {
#if defined(_WIN32)
    wchar_t* b = (wchar_t*)dg_alloc(32768 * sizeof(wchar_t));
    unsigned long n = GetModuleFileNameW(NULL, b, 32768);
    if (n > 0 && n < 32768) dg_set_owned_str(out, dg_str_from_w(b, (int)n));
    dg_free(b);
#elif defined(__linux__)
    char b[4096];
    ssize_t n = readlink("/proc/self/exe", b, sizeof b);
    if (n > 0 && (size_t)n < sizeof b) dg_set_owned_str(out, dg_str_copy_n(b, (int64_t)n));
#elif defined(__APPLE__)
    char b[4096];
    uint32_t n = sizeof b;
    if (_NSGetExecutablePath(b, &n) == 0) dg_set_owned_str(out, dg_str_copy_n(b, (int64_t)strlen(b)));
#else
    (void)out;
#endif
}

/* std/process.dg `run_raw`. `args` = every argument followed by a NUL byte (so [] and [""] differ).
   timeout_ms < 0: none. Returns 0 ok (`code`, `out`, `err` set), 1 not found, 2 permission denied,
   3 timed out (child killed), 4 other; 1/2/4 put a message in `msg`. No shell is involved; stdin is empty.
   Captured output that is not UTF-8 gets U+FFFD for each bad sequence (like Node's Buffer.toString). */
static dg_str dg_proc_text(dg_sb* raw) {
    const unsigned char* s = raw->mem ? (const unsigned char*)(raw->mem + 2) : (const unsigned char*)"";
    int64_t n = raw->len;
    if (dg_utf8_valid(s, n)) return dg_sb_finish(raw);
    dg_sb o = { NULL, 0, 0 };
    for (int64_t i = 0; i < n;) {
        unsigned c = s[i];
        if (c < 0x80) { dg_sb_byte(&o, (char)c); i++; continue; }
        int need = 0;
        unsigned lo = 0x80, hi = 0xBF;
        if (c >= 0xC2 && c <= 0xDF) need = 1;
        else if (c >= 0xE0 && c <= 0xEF) { need = 2; if (c == 0xE0) lo = 0xA0; if (c == 0xED) hi = 0x9F; }
        else if (c >= 0xF0 && c <= 0xF4) { need = 3; if (c == 0xF0) lo = 0x90; if (c == 0xF4) hi = 0x8F; }
        int64_t j = i + 1;
        int k = 0;
        while (k < need && j < n && s[j] >= lo && s[j] <= hi) { j++; k++; lo = 0x80; hi = 0xBF; }
        if (need && k == need) dg_sb_lit(&o, (const char*)s + i, j - i);
        else dg_sb_lit(&o, "\xEF\xBF\xBD", 3);
        i = need ? j : i + 1;
    }
    dg_free(raw->mem);
    return dg_sb_finish(&o);
}
static int64_t dg_proc_fail(int64_t rc, dg_str cmd, const char* why, dg_str* msg) {
    dg_sb sb = { NULL, 0, 0 };
    dg_sb_str(&sb, cmd);
    if (why) {
        dg_sb_lit(&sb, ": ", 2);
        dg_sb_lit(&sb, why, (int64_t)strlen(why));
    }
    dg_set_owned(msg, &sb);
    return rc;
}
#if defined(__wasi__)
static int64_t dg_proc_run(dg_str cmd, dg_str args, int64_t timeout_ms, int64_t* code, dg_str* out, dg_str* err, dg_str* msg) {
    (void)args; (void)timeout_ms; (void)code; (void)out; (void)err;
    return dg_proc_fail(4, cmd, "wasi không hỗ trợ chạy tiến trình con", msg);
}
#elif defined(_WIN32)
#ifndef DG_WINDOWS_H
static int64_t dg_proc_run(dg_str cmd, dg_str args, int64_t timeout_ms, int64_t* code, dg_str* out, dg_str* err, dg_str* msg) {
    (void)args; (void)timeout_ms; (void)code; (void)out; (void)err; /* dg-cgen defines DG_WINDOWS_H whenever std.process is used */
    return dg_proc_fail(4, cmd, "thiếu windows.h", msg);
}
#else
static bool dg_proc_ends(const wchar_t* s, size_t n, const wchar_t* ext) { /* case-insensitive suffix */
    size_t e = wcslen(ext);
    return n >= e && _wcsicmp(s + n - e, ext) == 0;
}
static bool dg_proc_isfile(const wchar_t* p) {
    unsigned long a = GetFileAttributesW(p);
    return a != 0xFFFFFFFFul && !(a & FILE_ATTRIBUTE_DIRECTORY);
}
/* Appends one argument to the command line with the MSVCRT (CommandLineToArgvW / argv) rules:
   quote when empty or holding a space, tab or `"`; backslashes are literal except before a `"`
   (doubled, plus one more to escape the quote) and at the end of a quoted argument (doubled). */
static void dg_proc_quote(wchar_t** buf, size_t* len, size_t* cap, const wchar_t* a, size_t n) {
    size_t need = n * 2 + 4;
    if (*len + need > *cap) {
        while (*len + need > *cap) *cap = *cap ? *cap * 2 : 256;
        *buf = (wchar_t*)dg_realloc(*buf, *cap * sizeof(wchar_t));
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
static wchar_t* dg_proc_wide(const char* p, int64_t n, size_t* wn) { /* UTF-8 -> new wchar_t[] (may be empty) */
    int k = n > 0 ? MultiByteToWideChar(65001, 8, p, (int)n, NULL, 0) : 0;
    if (n > 0 && k <= 0) return NULL;
    wchar_t* w = (wchar_t*)dg_alloc(((size_t)k + 1) * sizeof(wchar_t));
    if (k > 0) MultiByteToWideChar(65001, 8, p, (int)n, w, k);
    w[k] = 0;
    *wn = (size_t)k;
    return w;
}
/* `cmd` -> full path of an existing program (no shell, PATH only, never the current directory), or NULL. */
static wchar_t* dg_proc_find(const wchar_t* c, size_t cn) {
    bool ext = dg_proc_ends(c, cn, L".exe") || dg_proc_ends(c, cn, L".com");
    bool path = wcspbrk(c, L"/\\:") != NULL;
    const wchar_t* penv = path ? L"" : _wgetenv(L"PATH");
    const wchar_t* d = penv ? penv : L"";
    for (;;) {
        const wchar_t* e = path ? d : wcschr(d, L';');
        size_t dl = path ? 0 : (e ? (size_t)(e - d) : wcslen(d));
        if (path || dl > 0) {
            size_t tot = dl + cn + 8;
            wchar_t* f = (wchar_t*)dg_alloc(tot * sizeof(wchar_t));
            size_t k = 0;
            if (!path) {
                memcpy(f, d, dl * sizeof(wchar_t));
                k = dl;
                if (f[k - 1] != L'\\' && f[k - 1] != L'/') f[k++] = L'\\';
                if (f[0] == L'"') { dg_free(f); goto next; } /* quoted PATH entries: skipped (rare) */
            }
            memcpy(f + k, c, cn * sizeof(wchar_t));
            k += cn;
            if (!ext) { memcpy(f + k, L".exe", 4 * sizeof(wchar_t)); k += 4; }
            f[k] = 0;
            if (dg_proc_isfile(f)) return f;
            dg_free(f);
        }
    next:
        if (path || !e) return NULL;
        d = e + 1;
    }
}
static int64_t dg_proc_run(dg_str cmd, dg_str args, int64_t timeout_ms, int64_t* code, dg_str* out, dg_str* err, dg_str* msg) {
    size_t cn = 0;
    wchar_t* c = (cmd.len > 0 && !memchr(cmd.ptr, 0, (size_t)cmd.len)) ? dg_proc_wide(cmd.ptr, cmd.len, &cn) : NULL;
    if (!c) return dg_proc_fail(4, cmd, "tên lệnh rỗng hoặc không hợp lệ", msg);
    /* .bat/.cmd would make CreateProcess start cmd.exe (a shell parses the arguments): refused, also
       with trailing dots/spaces that Windows strips from file names. */
    if (dg_proc_ends(c, cn, L".bat") || dg_proc_ends(c, cn, L".cmd") || c[cn - 1] == L'.' || c[cn - 1] == L' ') {
        dg_free(c);
        return dg_proc_fail(4, cmd, "không chạy .bat/.cmd (sẽ qua cmd.exe); gọi trực tiếp chương trình .exe", msg);
    }
    wchar_t* exe = dg_proc_find(c, cn);
    dg_free(c);
    if (!exe) return dg_proc_fail(1, cmd, NULL, msg);
    size_t el = wcslen(exe);
    if (dg_proc_ends(exe, el, L".bat") || dg_proc_ends(exe, el, L".cmd")) {
        dg_free(exe);
        return dg_proc_fail(4, cmd, "không chạy .bat/.cmd (sẽ qua cmd.exe); gọi trực tiếp chương trình .exe", msg);
    }
    wchar_t* line = NULL;
    size_t ll = 0, lc = 0;
    dg_proc_quote(&line, &ll, &lc, exe, el);
    for (int64_t i = 0; i < args.len;) {
        int64_t j = i;
        while (args.ptr[j]) j++;
        size_t wn;
        wchar_t* w = dg_proc_wide(args.ptr + i, j - i, &wn);
        if (!w) { dg_free(line); dg_free(exe); return dg_proc_fail(4, cmd, "tham số không phải UTF-8 hợp lệ", msg); }
        if (ll + 1 >= lc) { lc = lc ? lc * 2 : 256; line = (wchar_t*)dg_realloc(line, lc * sizeof(wchar_t)); }
        line[ll++] = L' ';
        dg_proc_quote(&line, &ll, &lc, w, wn);
        dg_free(w);
        i = j + 1;
    }
    line[ll] = 0; /* dg_proc_quote reserves room for the terminator via the +4 slack */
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
    dg_free(line);
    dg_free(exe);
    if (!created) {
        for (int i = 0; i < 2; i++) if (rd[i]) CloseHandle(rd[i]);
        if (!ok) return dg_proc_fail(4, cmd, "không tạo được pipe", msg);
        if (le == ERROR_FILE_NOT_FOUND || le == ERROR_PATH_NOT_FOUND) return dg_proc_fail(1, cmd, NULL, msg);
        if (le == ERROR_ACCESS_DENIED) return dg_proc_fail(2, cmd, "không có quyền thực thi", msg);
        char why[64];
        snprintf(why, sizeof why, "không chạy được (mã lỗi %lu)", le);
        return dg_proc_fail(4, cmd, why, msg);
    }
    CloseHandle(pi.hThread);
    dg_sb bufs[2] = { { NULL, 0, 0 }, { NULL, 0, 0 } };
    int64_t deadline = timeout_ms >= 0 ? dg_deadline(dg_time_now_ms(), timeout_ms) : 0;
    bool timed = false;
    char chunk[65536];
    for (;;) {
        bool exited = WaitForSingleObject(pi.hProcess, 0) == WAIT_OBJECT_0, got = false;
        for (int i = 0; i < 2; i++) {
            if (!rd[i]) continue;
            unsigned long avail = 0, n = 0;
            if (!PeekNamedPipe(rd[i], NULL, 0, NULL, &avail, NULL)) { CloseHandle(rd[i]); rd[i] = NULL; continue; }
            if (avail && ReadFile(rd[i], chunk, avail < sizeof chunk ? avail : (unsigned long)sizeof chunk, &n, NULL) && n) {
                dg_sb_lit(&bufs[i], chunk, (int64_t)n);
                got = true;
            }
        }
        if (!rd[0] && !rd[1]) break;
        if (exited && !got) break;
        if (timeout_ms >= 0 && dg_time_now_ms() >= deadline) { timed = true; break; }
        if (!got) Sleep(1);
    }
    for (int i = 0; i < 2; i++) if (rd[i]) CloseHandle(rd[i]);
    if (!timed) {
        int64_t left = timeout_ms >= 0 ? deadline - dg_time_now_ms() : -1;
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
        dg_free(bufs[0].mem);
        dg_free(bufs[1].mem);
        return dg_proc_fail(3, cmd, NULL, msg);
    }
    *code = (int64_t)ec;
    dg_set_owned_str(out, dg_proc_text(&bufs[0]));
    dg_set_owned_str(err, dg_proc_text(&bufs[1]));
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
#define DG_ENVIRON (*_NSGetEnviron())
#else
extern char** environ;
#define DG_ENVIRON environ
#endif
static int64_t dg_proc_run(dg_str cmd, dg_str args, int64_t timeout_ms, int64_t* code, dg_str* out, dg_str* err, dg_str* msg) {
    if (cmd.len == 0 || memchr(cmd.ptr, 0, (size_t)cmd.len)) return dg_proc_fail(4, cmd, "tên lệnh rỗng hoặc không hợp lệ", msg);
    char* c = (char*)dg_pc_new(cmd);
    int64_t argc = 0;
    for (int64_t i = 0; i < args.len; i++) if (!args.ptr[i]) argc++;
    char** argv = (char**)dg_alloc((size_t)(argc + 2) * sizeof(char*));
    argv[0] = c;
    for (int64_t i = 0, k = 1; i < args.len; k++) { /* each argument already ends in its own NUL */
        argv[k] = (char*)args.ptr + i;
        i += (int64_t)strlen(args.ptr + i) + 1;
    }
    argv[argc + 1] = NULL;
    int po[2], pe[2];
    if (pipe(po) != 0) { dg_free(c); dg_free(argv); return dg_proc_fail(4, cmd, "không tạo được pipe", msg); }
    if (pipe(pe) != 0) {
        close(po[0]); close(po[1]); dg_free(c); dg_free(argv);
        return dg_proc_fail(4, cmd, "không tạo được pipe", msg);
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
    int rc = posix_spawnp(&pid, c, &fa, NULL, argv, DG_ENVIRON);
    posix_spawn_file_actions_destroy(&fa);
    close(po[1]);
    close(pe[1]);
    dg_free(c);
    dg_free(argv);
    if (rc != 0) {
        close(po[0]);
        close(pe[0]);
        if (rc == ENOENT || rc == ENOTDIR) return dg_proc_fail(1, cmd, NULL, msg);
        if (rc == EACCES || rc == EPERM) return dg_proc_fail(2, cmd, "không có quyền thực thi", msg);
        return dg_proc_fail(4, cmd, strerror(rc), msg);
    }
    dg_sb bufs[2] = { { NULL, 0, 0 }, { NULL, 0, 0 } };
    int fds[2] = { po[0], pe[0] };
    int64_t deadline = timeout_ms >= 0 ? dg_deadline(dg_time_now_ms(), timeout_ms) : 0;
    bool timed = false;
    char chunk[65536];
    while (fds[0] >= 0 || fds[1] >= 0) {
        int wait = -1;
        if (timeout_ms >= 0) {
            int64_t left = deadline - dg_time_now_ms();
            if (left <= 0) { timed = true; break; }
            wait = left > 1000000 ? 1000000 : (int)left;
        }
        struct pollfd p[2] = { { fds[0], POLLIN, 0 }, { fds[1], POLLIN, 0 } };
        if (poll(p, 2, wait) < 0) { if (errno == EINTR) continue; break; }
        for (int i = 0; i < 2; i++) {
            if (fds[i] < 0 || !p[i].revents) continue;
            ssize_t n = read(fds[i], chunk, sizeof chunk);
            if (n > 0) dg_sb_lit(&bufs[i], chunk, (int64_t)n);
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
                if (dg_time_now_ms() >= deadline) { timed = true; break; }
                struct timespec ts = { 0, 1000000L };
                nanosleep(&ts, NULL);
            }
        }
    }
    if (timed) {
        kill(pid, SIGKILL);
        while (waitpid(pid, &st, 0) < 0 && errno == EINTR) {}
        dg_free(bufs[0].mem);
        dg_free(bufs[1].mem);
        return dg_proc_fail(3, cmd, NULL, msg);
    }
    *code = WIFEXITED(st) ? WEXITSTATUS(st) : (WIFSIGNALED(st) ? 128 + WTERMSIG(st) : 1);
    dg_set_owned_str(out, dg_proc_text(&bufs[0]));
    dg_set_owned_str(err, dg_proc_text(&bufs[1]));
    return 0;
}
#endif

/* ---------------------------------------------------------------- std.net (TCP, non-blocking, DG_NET) */
/* Every socket is non-blocking. The Dungeon side (std/net.dg) loops: try the operation, and on
   "not ready" (10) await `dg_net_wait(fd, ev)`, a future the event loop completes when `poll` /
   an AFD poll on an IOCP (Windows) reports the fd ready (see dg_run_loop). Error kinds (return codes): 1 refused, 2 address in use,
   3 closed / reset, 4 timed out, 5 other (message in `msg`), 10 not ready. Sockets are plain OS handles:
   using one after `close` is the caller's bug (a recycled number could then hit another socket). */
#ifdef DG_NET
#if defined(__wasm__)
static int64_t dg_net_fail_str(dg_str* msg, const char* t) { dg_set_owned_str(msg, dg_str_copy_n(t, (int64_t)strlen(t))); return 5; }
static void dg_net_poll(int64_t wait_ms) { (void)wait_ms; }
static int64_t dg_net_listen(dg_str a, int64_t* fd, dg_str* msg) { (void)a; (void)fd; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static void dg_net_local_addr(int64_t fd, dg_str* out) { (void)fd; (void)out; }
static int64_t dg_net_accept(int64_t fd, int64_t* o, dg_str* msg) { (void)fd; (void)o; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dg_net_connect(dg_str a, int64_t* fd, dg_str* msg) { (void)a; (void)fd; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dg_net_connect_done(int64_t fd, dg_str* msg) { (void)fd; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dg_net_read(int64_t fd, int64_t max, dg_str* o, dg_str* msg) { (void)fd; (void)max; (void)o; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dg_net_write(int64_t fd, dg_str d, int64_t off, int64_t* n, dg_str* msg) { (void)fd; (void)d; (void)off; (void)n; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static void dg_net_close(int64_t fd) { (void)fd; }
static dg_chan* dg_net_wait(int64_t fd, int64_t ev) {
    (void)fd; (void)ev;
    dg_chan* c = dg_chan_new(8, NULL);
    dg_chan* tx = c;
    int64_t z = 0;
    dg_chan_send(c, &z);
    dg_drop_tx(&tx);
    return c;
}
#else
#ifdef _WIN32
typedef SOCKET dg_sock;
#define DG_BADSOCK INVALID_SOCKET
#define dg_sock_close closesocket
#define DG_SEND_FLAGS 0
#else
#include <sys/socket.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <netdb.h>
#include <poll.h>
#include <fcntl.h>
#include <unistd.h>
typedef int dg_sock;
#define DG_BADSOCK (-1)
#define dg_sock_close close
#ifdef MSG_NOSIGNAL
#define DG_SEND_FLAGS MSG_NOSIGNAL
#else
#define DG_SEND_FLAGS 0 /* macOS: SO_NOSIGPIPE is set on every socket instead */
#endif
#endif
static bool dg_net_up;
#ifdef _WIN32
/* Readiness on Windows: one-shot AFD polls (IOCTL_AFD_POLL on the socket's base handle, the mechanism of
   libuv / mio / wepoll) whose completions land on one IOCP. A waiter is a heap record; its completion
   packet carries it back, so a loop turn costs O(events), not O(registered sockets). Closing a socket
   completes its polls (LOCAL_CLOSE / cancelled), which wakes the waiting tasks. */
typedef LONG (__stdcall *dg_afd_ioctl_fn)(HANDLE, HANDLE, void*, void*, void*, ULONG, void*, ULONG, void*, ULONG);
typedef struct { HANDLE h; ULONG events; LONG status; } dg_afd_h;
typedef struct { LARGE_INTEGER timeout; ULONG n; ULONG exclusive; dg_afd_h h[1]; } dg_afd_info;
typedef struct { OVERLAPPED ov; dg_afd_info info; dg_afd_info out; struct { LONG_PTR a, b; } iosb; dg_chan* c; } dg_afd_wait;
static HANDLE dg_iocp;
static dg_afd_ioctl_fn dg_afd_ioctl;
#define DG_AFD_READ (0x1 | 0x8 | 0x10 | 0x20 | 0x80 | 0x100)  /* receive|disconnect|abort|local close|accept|connect fail */
#define DG_AFD_WRITE (0x4 | 0x8 | 0x10 | 0x20 | 0x100)        /* send|disconnect|abort|local close|connect fail */
#endif
static void dg_net_init(void) {
    if (dg_net_up) return;
    dg_net_up = true;
#ifdef _WIN32
    WSADATA d;
    WSAStartup(MAKEWORD(2, 2), &d);
    dg_iocp = CreateIoCompletionPort(INVALID_HANDLE_VALUE, NULL, 0, 1);
    dg_afd_ioctl = (dg_afd_ioctl_fn)(void*)GetProcAddress(GetModuleHandleA("ntdll.dll"), "NtDeviceIoControlFile");
    if (!dg_iocp || !dg_afd_ioctl) { fputs("std.net: không khởi tạo được IOCP\n", stderr); exit(1); }
#endif
}
#ifdef _WIN32
static HANDLE dg_net_base(dg_sock s) {
    HANDLE b = (HANDLE)s;
    DWORD n = 0;
    WSAIoctl(s, 0x48000022 /* SIO_BASE_HANDLE */, NULL, 0, &b, sizeof b, &n, NULL, NULL);
    return b;
}
#endif
static int dg_net_errno(void) {
#ifdef _WIN32
    return WSAGetLastError();
#else
    return errno;
#endif
}
static bool dg_net_again(int e) {
#ifdef _WIN32
    return e == WSAEWOULDBLOCK || e == WSAEINPROGRESS || e == WSAEINTR;
#else
    return e == EAGAIN || e == EWOULDBLOCK || e == EINPROGRESS || e == EINTR;
#endif
}
static void dg_net_text(dg_str* msg, const char* t) { dg_set_owned_str(msg, dg_str_copy_n(t, (int64_t)strlen(t))); }
/* OS error -> error kind (see above); kind 5 carries the system's text */
static int64_t dg_net_fail(int e, dg_str* msg) {
#ifdef _WIN32
    switch (e) {
    case WSAECONNREFUSED: return 1;
    case WSAEADDRINUSE: return 2;
    case WSAECONNRESET: case WSAECONNABORTED: case WSAENOTSOCK: case WSAENOTCONN: case WSAESHUTDOWN: return 3;
    case WSAETIMEDOUT: return 4;
    }
    char b[64];
    snprintf(b, sizeof b, "mã lỗi hệ thống %d", e);
    dg_net_text(msg, b);
#else
    switch (e) {
    case ECONNREFUSED: return 1;
    case EADDRINUSE: return 2;
    case ECONNRESET: case ECONNABORTED: case EPIPE: case EBADF: case ENOTSOCK: case ENOTCONN: return 3;
    case ETIMEDOUT: return 4;
    }
    dg_net_text(msg, strerror(e));
#endif
    return 5;
}
/* 0, or an error code: a socket not attached to the IOCP would never get its poll completion (a hang) */
static int dg_net_prep(dg_sock s) {
#ifdef _WIN32
    u_long m = 1;
    ioctlsocket(s, FIONBIO, &m);
    if (!CreateIoCompletionPort(dg_net_base(s), dg_iocp, 0, 0)) return (int)GetLastError();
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
static void dg_net_nodelay(dg_sock s) {
    int one = 1;
    setsockopt(s, IPPROTO_TCP, TCP_NODELAY, (const char*)&one, sizeof one);
}
/* "host:port" / "[v6]:port" (host may be empty when listening) -> addrinfo list; 0 ok, else error kind */
static int64_t dg_net_resolve(dg_str addr, bool passive, struct addrinfo** res, dg_str* msg) {
    int64_t colon = -1;
    for (int64_t i = 0; i < addr.len; i++) if (addr.ptr[i] == ':') colon = i;
    if (colon < 0 || memchr(addr.ptr, 0, (size_t)addr.len)) { dg_net_text(msg, "địa chỉ phải có dạng host:cổng"); return 5; }
    char* host = (char*)dg_alloc((size_t)addr.len + 1);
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
    dg_free(host);
    if (rc != 0) { dg_net_text(msg, "không phân giải được địa chỉ"); return 5; }
    return 0;
}
#ifdef _WIN32
static void dg_net_poll(int64_t wait_ms) {
    OVERLAPPED_ENTRY e[64];
    ULONG got = 0;
    DWORD t = wait_ms < 0 ? INFINITE : (DWORD)(wait_ms > 0x7ffffff0 ? 0x7ffffff0 : wait_ms);
    if (!GetQueuedCompletionStatusEx(dg_iocp, e, 64, &got, t, FALSE)) return; /* timeout: the loop turns again */
    for (ULONG i = 0; i < got; i++) { /* any event (even error/hangup) lets the task retry its call */
        dg_afd_wait* w = (dg_afd_wait*)e[i].lpOverlapped;
        int64_t z = 0;
        dg_chan_send(w->c, &z);
        dg_drop_tx(&w->c);
        free(w);
        dg_nwaiters--;
    }
}
static dg_chan* dg_net_wait(int64_t fd, int64_t ev) {
    dg_chan* c = dg_chan_new(8, NULL);
    dg_chan* tx = c;
    dg_afd_wait* w = fd < 0 ? NULL : (dg_afd_wait*)calloc(1, sizeof *w);
    if (w) {
        w->c = tx;
        w->info.timeout.QuadPart = INT64_MAX;
        w->info.n = 1;
        w->info.h[0].h = dg_net_base((dg_sock)fd);
        w->info.h[0].events = ev ? DG_AFD_WRITE : DG_AFD_READ;
        LONG st = dg_afd_ioctl(w->info.h[0].h, NULL, NULL, &w->ov, &w->iosb, 0x00012024 /* IOCTL_AFD_POLL */,
                                &w->info, (ULONG)sizeof w->info, &w->info, (ULONG)sizeof w->info);
        if (st == 0 || st == 0x103 /* PENDING */) { dg_nwaiters++; return c; } /* a packet follows either way */
        free(w); /* the call failed (e.g. a bad handle): wake now, the task's retry reports the error */
    }
    int64_t z = 0;
    dg_chan_send(c, &z);
    dg_drop_tx(&tx);
    return c;
}
#else
static struct pollfd* dg_pfds;
static int64_t dg_cappfds;
static void dg_net_poll(int64_t wait_ms) {
    if (dg_cappfds < dg_nwaiters) {
        dg_cappfds = dg_nwaiters * 2;
        dg_pfds = (struct pollfd*)realloc(dg_pfds, (size_t)dg_cappfds * sizeof(struct pollfd)); /* process-lifetime state */
        if (!dg_pfds) dg_panic_oom();
    }
    for (int64_t i = 0; i < dg_nwaiters; i++) {
        dg_pfds[i].fd = (dg_sock)dg_waiters[i].fd;
        dg_pfds[i].events = dg_waiters[i].ev ? POLLOUT : POLLIN;
        dg_pfds[i].revents = 0;
    }
    int t = wait_ms < 0 ? -1 : (wait_ms > 0x7fffffff ? 0x7fffffff : (int)wait_ms);
    if (poll(dg_pfds, (nfds_t)dg_nwaiters, t) <= 0) return; /* timeout, EINTR or error: the loop turns again */
    int64_t k = 0; /* wake in registration order; any event (even error/hangup) lets the task retry its call */
    for (int64_t i = 0; i < dg_nwaiters; i++) {
        if (dg_pfds[i].revents) {
            int64_t z = 0;
            dg_chan_send(dg_waiters[i].c, &z);
            dg_drop_tx(&dg_waiters[i].c);
        } else dg_waiters[k++] = dg_waiters[i];
    }
    dg_nwaiters = k;
}
static dg_chan* dg_net_wait(int64_t fd, int64_t ev) {
    dg_chan* c = dg_chan_new(8, NULL);
    dg_chan* tx = c;
    if (fd < 0) { int64_t z = 0; dg_chan_send(c, &z); dg_drop_tx(&tx); return c; }
    if (dg_nwaiters == dg_capwaiters) {
        dg_capwaiters = dg_capwaiters ? dg_capwaiters * 2 : 64;
        dg_waiters = (dg_waiter*)realloc(dg_waiters, (size_t)dg_capwaiters * sizeof(dg_waiter)); /* process-lifetime state */
        if (!dg_waiters) dg_panic_oom();
    }
    dg_waiter w = { fd, ev ? 1 : 0, tx };
    dg_waiters[dg_nwaiters++] = w;
    return c;
}
#endif
static int64_t dg_net_listen(dg_str addr, int64_t* fd, dg_str* msg) {
    dg_net_init();
    struct addrinfo* ai = NULL;
    int64_t rc = dg_net_resolve(addr, true, &ai, msg);
    if (rc) return rc;
    dg_sock s = DG_BADSOCK;
    int err = 0;
    for (struct addrinfo* p = ai; p; p = p->ai_next) {
        s = socket(p->ai_family, p->ai_socktype, p->ai_protocol);
        if (s == DG_BADSOCK) { err = dg_net_errno(); continue; }
#ifndef _WIN32
        int one = 1;
        setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
#endif
        if (bind(s, p->ai_addr, (int)p->ai_addrlen) == 0 && listen(s, SOMAXCONN) == 0) break;
        err = dg_net_errno();
        dg_sock_close(s);
        s = DG_BADSOCK;
    }
    freeaddrinfo(ai);
    if (s == DG_BADSOCK) return dg_net_fail(err, msg);
    int pe = dg_net_prep(s);
    if (pe) { dg_sock_close(s); return dg_net_fail(pe, msg); }
    *fd = (int64_t)s;
    return 0;
}
static void dg_net_local_addr(int64_t fd, dg_str* out) {
    struct sockaddr_storage ss;
    socklen_t n = (socklen_t)sizeof ss;
    if (getsockname((dg_sock)fd, (struct sockaddr*)&ss, &n) != 0) return;
    char h[256], sv[32];
    if (getnameinfo((struct sockaddr*)&ss, n, h, sizeof h, sv, sizeof sv, NI_NUMERICHOST | NI_NUMERICSERV) != 0) return;
    char b[320];
    snprintf(b, sizeof b, ss.ss_family == AF_INET6 ? "[%s]:%s" : "%s:%s", h, sv);
    dg_net_text(out, b);
}
static int64_t dg_net_accept(int64_t fd, int64_t* out, dg_str* msg) {
    dg_sock s = accept((dg_sock)fd, NULL, NULL);
    if (s == DG_BADSOCK) {
        int e = dg_net_errno();
#ifdef _WIN32
        if (dg_net_again(e) || e == WSAECONNRESET) return 10;
#else
        if (dg_net_again(e) || e == ECONNABORTED) return 10;
#endif
        return dg_net_fail(e, msg);
    }
    int pe = dg_net_prep(s);
    if (pe) { dg_sock_close(s); return dg_net_fail(pe, msg); }
    dg_net_nodelay(s);
    *out = (int64_t)s;
    return 0;
}
static int64_t dg_net_connect(dg_str addr, int64_t* fd, dg_str* msg) {
    dg_net_init();
    struct addrinfo* ai = NULL;
    int64_t rc = dg_net_resolve(addr, false, &ai, msg);
    if (rc) return rc;
    int err = 0;
    int64_t res = -1;
    for (struct addrinfo* p = ai; p; p = p->ai_next) {
        dg_sock s = socket(p->ai_family, p->ai_socktype, p->ai_protocol);
        if (s == DG_BADSOCK) { err = dg_net_errno(); continue; }
        int pe = dg_net_prep(s);
        if (pe) { err = pe; dg_sock_close(s); continue; }
        dg_net_nodelay(s);
        if (connect(s, p->ai_addr, (int)p->ai_addrlen) == 0) { *fd = (int64_t)s; res = 0; break; }
        err = dg_net_errno();
        if (dg_net_again(err)) { *fd = (int64_t)s; res = 10; break; } /* shortcut: only the first address is tried once the connect is in flight */
        dg_sock_close(s);
    }
    freeaddrinfo(ai);
    return res >= 0 ? res : dg_net_fail(err, msg);
}
static int64_t dg_net_connect_done(int64_t fd, dg_str* msg) {
    int e = 0;
    socklen_t n = (socklen_t)sizeof e;
    if (getsockopt((dg_sock)fd, SOL_SOCKET, SO_ERROR, (char*)&e, &n) != 0) e = dg_net_errno();
    return e == 0 ? 0 : dg_net_fail(e, msg);
}
static int64_t dg_net_read(int64_t fd, int64_t max, dg_str* out, dg_str* msg) {
    char buf[65536];
    if (max < 1) max = 1;
    if (max > (int64_t)sizeof buf) max = (int64_t)sizeof buf;
    int64_t n = (int64_t)recv((dg_sock)fd, buf, (int)max, MSG_PEEK);
    if (n < 0) {
        int e = dg_net_errno();
        return dg_net_again(e) ? 10 : dg_net_fail(e, msg);
    }
    int64_t k = n; /* consume only whole characters: an incomplete UTF-8 tail stays in the socket for the next read */
    for (int64_t j = 1; j <= 3 && j <= n; j++) {
        unsigned char b = (unsigned char)buf[n - j];
        if ((b & 0xC0) == 0x80) continue;
        int need = b >= 0xF0 ? 4 : b >= 0xE0 ? 3 : b >= 0xC0 ? 2 : 1;
        if (need > j && n - j > 0) k = n - j; /* all-incomplete data is consumed (nothing more to wait for here) */
        break;
    }
    if (k > 0 && recv((dg_sock)fd, buf, (int)k, 0) != k) return dg_net_fail(dg_net_errno(), msg);
    n = k;
    dg_sb sb = { NULL, 0, 0 };
    dg_sb_lit(&sb, buf, n);
    dg_set_owned_str(out, dg_proc_text(&sb)); /* bad UTF-8 -> U+FFFD, like std.process output */
    return 0;
}
static int64_t dg_net_write(int64_t fd, dg_str data, int64_t off, int64_t* n, dg_str* msg) {
    int64_t left = data.len - off;
    if (left > 1 << 20) left = 1 << 20;
    int64_t w = (int64_t)send((dg_sock)fd, data.ptr + off, (int)left, DG_SEND_FLAGS);
    if (w < 0) {
        int e = dg_net_errno();
        return dg_net_again(e) ? 10 : dg_net_fail(e, msg);
    }
    *n = w;
    return 0;
}
static void dg_net_close(int64_t fd) {
    if (fd < 0) return;
#ifndef _WIN32
    int64_t k = 0; /* tasks waiting on this fd wake up and see the error on retry */
    for (int64_t i = 0; i < dg_nwaiters; i++) {
        if (dg_waiters[i].fd == fd) {
            int64_t z = 0;
            dg_chan_send(dg_waiters[i].c, &z);
            dg_drop_tx(&dg_waiters[i].c);
        } else dg_waiters[k++] = dg_waiters[i];
    }
    dg_nwaiters = k;
#endif
    dg_sock_close((dg_sock)fd); /* Windows: pending polls complete on their own (LOCAL_CLOSE) */
}
#endif
#endif

/* types */
typedef struct dg_t0_Option_int_ dg_t0_Option_int_;
typedef struct dg_t1_Option_float_ dg_t1_Option_float_;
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
static int64_t dg_f15_f(int64_t l0_n);
static void dg_f16_main(void);

/* helpers */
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
    DG_BT_ENTER("__str_find");
    l2_t = (dg_loc_p = "<std>/prelude.dg:29:13", dg_sx_find((*l0_s), (*l1_needle), ((int64_t)0LL)));
    l3_i = l2_t;
    l4_t = l3_i;
    l5_t = (l4_t < ((int64_t)0LL));
    if (l5_t) {
        l6_t = ((dg_t0_Option_int_){.tag = 1u});
        l7_ret = l6_t;
        { dg_t0_Option_int_ dg_rv = l7_ret; DG_BT_LEAVE(); return dg_rv; }
    }
    l8_t = l3_i;
    l9_t = ((dg_t0_Option_int_){.tag = 0u, .u.v0 = {l8_t}});
    l10_ret = l9_t;
    { dg_t0_Option_int_ dg_rv = l10_ret; DG_BT_LEAVE(); return dg_rv; }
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
    DG_BT_ENTER("__str_replace");
    l3_t = ((*l1_old)).len;
    l4_t = (l3_t == ((int64_t)0LL));
    if (l4_t) {
        l5_t = ((*l0_s)).len;
        l6_t = dg_str_slice((*l0_s), ((int64_t)0LL), l5_t, "<std>/prelude.dg:37:16");
        l7_ret = l6_t;
        { dg_str dg_rv = l7_ret; DG_BT_LEAVE(); return dg_rv; }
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
    { dg_str dg_rv = l28_ret; DG_BT_LEAVE(); return dg_rv; }
    dg_drop_str(&(l8_out));
    dg_panic_cstr("unreachable");
}

static dg_str dg_f5___str_to_upper(dg_str* l0_s) {
    dg_str l1_out = {0};
    dg_str* l2_r = 0;
    dg_str l3_mv = {0};
    dg_str l4_ret = {0};
    DG_BT_ENTER("__str_to_upper");
    l1_out = dg_str_lit("", 0);
    l2_r = (&l1_out);
    (void)((dg_loc_p = "<std>/prelude.dg:53:5", dg_str_case((*l0_s), true, l2_r)));
    l3_mv = l1_out;
    l1_out = ((dg_str){0});
    l4_ret = l3_mv;
    dg_drop_str(&(l1_out));
    { dg_str dg_rv = l4_ret; DG_BT_LEAVE(); return dg_rv; }
    dg_drop_str(&(l1_out));
    dg_panic_cstr("unreachable");
}

static dg_str dg_f6___str_to_lower(dg_str* l0_s) {
    dg_str l1_out = {0};
    dg_str* l2_r = 0;
    dg_str l3_mv = {0};
    dg_str l4_ret = {0};
    DG_BT_ENTER("__str_to_lower");
    l1_out = dg_str_lit("", 0);
    l2_r = (&l1_out);
    (void)((dg_loc_p = "<std>/prelude.dg:59:5", dg_str_case((*l0_s), false, l2_r)));
    l3_mv = l1_out;
    l1_out = ((dg_str){0});
    l4_ret = l3_mv;
    dg_drop_str(&(l1_out));
    { dg_str dg_rv = l4_ret; DG_BT_LEAVE(); return dg_rv; }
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
    DG_BT_ENTER("__str_repeat");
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
    { dg_str dg_rv = l12_ret; DG_BT_LEAVE(); return dg_rv; }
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
    DG_BT_ENTER("__utf8_len");
    l1_t = l0_c;
    l2_t = ((int64_t)dg_cast_ui((uint64_t)(l1_t), INT64_MAX, "<std>/prelude.dg:73:13"));
    l3_n = l2_t;
    l4_t = l3_n;
    l5_t = (l4_t < ((int64_t)128LL));
    if (l5_t) {
        l6_ret = ((int64_t)1LL);
        { int64_t dg_rv = l6_ret; DG_BT_LEAVE(); return dg_rv; }
    }
    l7_t = l3_n;
    l8_t = (l7_t < ((int64_t)2048LL));
    if (l8_t) {
        l9_ret = ((int64_t)2LL);
        { int64_t dg_rv = l9_ret; DG_BT_LEAVE(); return dg_rv; }
    }
    l10_t = l3_n;
    l11_t = (l10_t < ((int64_t)65536LL));
    if (l11_t) {
        l12_ret = ((int64_t)3LL);
        { int64_t dg_rv = l12_ret; DG_BT_LEAVE(); return dg_rv; }
    }
    l13_ret = ((int64_t)4LL);
    { int64_t dg_rv = l13_ret; DG_BT_LEAVE(); return dg_rv; }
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
    DG_BT_ENTER("__str_split_whitespace");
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
        l23_t = (DG_BT_SITE("<std>/prelude.dg:94:16") dg_f8___utf8_len(l22_t));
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
    { dg_list_str dg_rv = l31_ret; DG_BT_LEAVE(); return dg_rv; }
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
    DG_BT_ENTER("__str_parse_float");
    l1_v = (0e0);
    l2_r = (&l1_v);
    l3_t = (dg_loc_p = "<std>/prelude.dg:102:8", dg_str_parse_float((*l0_s), l2_r));
    if (l3_t) {
        l4_t = l1_v;
        l5_t = ((dg_t1_Option_float_){.tag = 0u, .u.v0 = {l4_t}});
        l6_ret = l5_t;
        { dg_t1_Option_float_ dg_rv = l6_ret; DG_BT_LEAVE(); return dg_rv; }
    }
    l7_t = ((dg_t1_Option_float_){.tag = 1u});
    l8_ret = l7_t;
    { dg_t1_Option_float_ dg_rv = l8_ret; DG_BT_LEAVE(); return dg_rv; }
    dg_panic_cstr("unreachable");
}

static int64_t dg_f11___pad_count(dg_str* l0_s, int64_t l1_width) {
    int64_t l2_t = 0;
    dg_list_char l3_t = {0};
    dg_list_char* l4_r = 0;
    int64_t l5_t = 0;
    int64_t l6_t = 0;
    int64_t l7_ret = 0;
    DG_BT_ENTER("__pad_count");
    l2_t = l1_width;
    l3_t = dg_str_chars((*l0_s));
    l4_r = (&l3_t);
    l5_t = (&(*l4_r))->len;
    l6_t = dg_sub_i64(l2_t, l5_t, "<std>/prelude.dg:108:12");
    l7_ret = l6_t;
    dg_drop_list_char(&(l3_t));
    { int64_t dg_rv = l7_ret; DG_BT_LEAVE(); return dg_rv; }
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
    DG_BT_ENTER("__str_pad_left");
    l3_out = dg_str_lit("", 0);
    l4_t = l1_width;
    l5_t = (DG_BT_SITE("<std>/prelude.dg:113:20") dg_f11___pad_count(l0_s, l4_t));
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
    { dg_str dg_rv = l14_ret; DG_BT_LEAVE(); return dg_rv; }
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
    DG_BT_ENTER("__str_pad_right");
    l3_t = ((*l0_s)).len;
    l4_t = dg_str_slice((*l0_s), ((int64_t)0LL), l3_t, "<std>/prelude.dg:119:15");
    l5_out = l4_t;
    l6_t = l1_width;
    l7_t = (DG_BT_SITE("<std>/prelude.dg:120:20") dg_f11___pad_count(l0_s, l6_t));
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
    { dg_str dg_rv = l16_ret; DG_BT_LEAVE(); return dg_rv; }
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
    DG_BT_ENTER("__list_join");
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
    { dg_str dg_rv = l14_ret; DG_BT_LEAVE(); return dg_rv; }
    dg_drop_str(&(l2_out));
    dg_panic_cstr("unreachable");
}

static int64_t dg_f15_f(int64_t l0_n) {
    int64_t l1_t = 0;
    int64_t l2_t = 0;
    bool l3_t = 0;
    int64_t l4_t = 0;
    dg_str l5_t = {0};
    int64_t l6_t = 0;
    int64_t l7_t = 0;
    int64_t l8_t = 0;
    int64_t l9_t = 0;
    int64_t l10_ret = 0;
    DG_BT_ENTER("f");
    l1_t = l0_n;
    l2_t = dg_mod_i64(l1_t, ((int64_t)100000LL), "ms_stack_overflow.dg:3:8");
    l3_t = (l2_t == ((int64_t)0LL));
    if (l3_t) {
        l4_t = l0_n;
        { dg_sb dg_tmp1 = {0}; dg_fmt_i64(&dg_tmp1, &(l4_t)); l5_t = dg_sb_finish(&dg_tmp1); }
        (void)(dg_print_str(l5_t));
        dg_drop_str(&(l5_t));
    }
    l6_t = l0_n;
    l7_t = dg_add_i64(l6_t, ((int64_t)1LL), "ms_stack_overflow.dg:5:14");
    l8_t = (DG_BT_SITE("ms_stack_overflow.dg:5:12") dg_f15_f(l7_t));
    l9_t = dg_add_i64(l8_t, ((int64_t)1LL), "ms_stack_overflow.dg:5:12");
    l10_ret = l9_t;
    { int64_t dg_rv = l10_ret; DG_BT_LEAVE(); return dg_rv; }
    dg_panic_cstr("unreachable");
}

static void dg_f16_main(void) {
    int64_t l0_t = 0;
    dg_str l1_t = {0};
    DG_BT_ENTER("main");
    (void)(dg_print_str(dg_str_lit("start", 5)));
    l0_t = (DG_BT_SITE("ms_stack_overflow.dg:9:11") dg_f15_f(((int64_t)0LL)));
    { dg_sb dg_tmp1 = {0}; dg_fmt_i64(&dg_tmp1, &(l0_t)); l1_t = dg_sb_finish(&dg_tmp1); }
    (void)(dg_print_str(l1_t));
    dg_drop_str(&(l1_t));
    (void)(dg_print_str(dg_str_lit("end", 3)));
    DG_BT_LEAVE();
}


int main(void) {
    dg_rt_init();
    dg_f16_main();
    return dg_rt_exit();
}
