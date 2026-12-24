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
#ifndef NOGDI
#define NOGDI
#endif
#ifndef NOUSER
#define NOUSER
#endif
#include <windows.h>
#include <ntsecapi.h> /* RtlGenRandom */
#ifdef DNG_NET
#include <winsock2.h>
#include <ws2tcpip.h>
#define SECURITY_WIN32
#include <sspi.h>
#include <schannel.h>
#include <wincrypt.h>
#include <ncrypt.h>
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
#include <sys/resource.h>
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
static __thread char dng_so_altstack[(size_t)64 << 10]; /* static TLS: nothing to free */
static __thread stack_t dng_so_prev; /* what was registered before ours (a sanitizer's own, or none) */
static __thread int dng_so_installed; /* ours is registered and dng_so_prev is valid */
static void dng_stack_guard_thread(void) {
    if (dng_so_installed) return;
    stack_t ss;
    ss.ss_sp = dng_so_altstack;
    ss.ss_size = sizeof dng_so_altstack;
    ss.ss_flags = 0;
    dng_so_installed = sigaltstack(&ss, &dng_so_prev) == 0; /* on failure the guard is simply off for this thread */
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
/* worker threads only, as a pthread cleanup handler (normal return, pthread_exit, cancellation): a runtime that owns the
   previous altstack (ASan) unmaps whatever is registered when the thread dies, so hand it back; if that fails, disable ours */
static void dng_stack_guard_thread_end(void* unused) {
    (void)unused;
    if (!dng_so_installed) return;
    dng_so_installed = 0;
    if (sigaltstack(&dng_so_prev, NULL) != 0) {
        stack_t off;
        memset(&off, 0, sizeof off);
        off.ss_flags = SS_DISABLE;
        sigaltstack(&off, NULL);
    }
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
#if defined(__linux__)
    /* main thread: musl's pthread_getattr_np reports only the stack mapped so far (~124 KiB), not what may still grow,
       so the real fault lies ~8 MiB below `dng_so_lo` and was taken for a wild access (SIGSEGV, 139, not panic + 101).
       The limit is the rlimit: lower `dng_so_lo` to top - rlimit (a no-op on glibc, which already reports that). */
    pthread_attr_t at;
    void* lo = NULL;
    size_t len = 0;
    struct rlimit rl;
    if (pthread_getattr_np(pthread_self(), &at) == 0) {
        pthread_attr_getstack(&at, &lo, &len);
        pthread_attr_destroy(&at);
        if (lo && getrlimit(RLIMIT_STACK, &rl) == 0 && rl.rlim_cur != RLIM_INFINITY && (size_t)rl.rlim_cur > len &&
            (uintptr_t)lo + len > (uintptr_t)rl.rlim_cur)
            dng_so_lo = (char*)lo + len - (size_t)rl.rlim_cur;
    }
#endif
}
#else
static void dng_stack_guard_thread(void) {}
static void dng_stack_guard_thread_end(void* unused) { (void)unused; }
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

static void* dng_reserve(void* data, int64_t* cap, int64_t len, int64_t more, size_t elsz) {
    int64_t max = (int64_t)((uint64_t)PTRDIFF_MAX / (elsz ? elsz : 1));
    if (more > max - len) dng_panic_oom();
    int64_t nc = *cap > max / 2 ? max : *cap * 2;
    if (nc < len + more) nc = len + more;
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
#if defined(__linux__)
#include <sys/random.h>
#elif defined(__wasi__)
#include <wasi/api.h>
#endif
#define DNG_DWORDS(n) (((n) + 63) >> 6)
#define DNG_DDEAD(d, i) ((d)->dead && ((d)->dead[(i) >> 6] >> ((i) & 63) & 1))
static uint64_t dng_hash_k0;
static uint64_t dng_hash_k1;
static int dng_hash_ready;
static DNG_COLD void dng_hash_seed(void) {
    int none = 0;
    if (!__atomic_compare_exchange_n(&dng_hash_ready, &none, 1, false, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) {
        while (__atomic_load_n(&dng_hash_ready, __ATOMIC_ACQUIRE) != 2) {}
        return;
    }
    uint64_t k[2] = { 0, 0 };
#if defined(_WIN32)
    extern int __cdecl rand_s(unsigned int*);
    unsigned int w[4] = { 0 };
    for (int i = 0; i < 4; i++) (void)rand_s(&w[i]);
    memcpy(k, w, sizeof k);
#elif defined(__linux__)
    while (getrandom(k, sizeof k, 0) < 0 && errno == EINTR) {}
#elif defined(__APPLE__)
    arc4random_buf(k, sizeof k);
#elif defined(__wasi__)
    (void)!__wasi_random_get((uint8_t*)k, sizeof k);
#endif
    if ((k[0] | k[1]) == 0) {
        k[0] = (uint64_t)(uintptr_t)&none ^ (uint64_t)time(NULL) * UINT64_C(0x9E3779B97F4A7C15);
        k[1] = (uint64_t)(uintptr_t)&dng_hash_ready * UINT64_C(0xBF58476D1CE4E5B9) ^ (uint64_t)time(NULL) << 20;
    }
    dng_hash_k0 = k[0];
    dng_hash_k1 = k[1] | 1;
    __atomic_store_n(&dng_hash_ready, 2, __ATOMIC_RELEASE);
}
static inline void dng_hash_init(void) {
    if (__atomic_load_n(&dng_hash_ready, __ATOMIC_ACQUIRE) != 2) dng_hash_seed();
}
static inline uint64_t dng_hash_int(uint64_t x) {
    unsigned __int128 p = (unsigned __int128)(x ^ dng_hash_k0) * dng_hash_k1;
    return (uint64_t)p ^ (uint64_t)(p >> 64);
}
#define DNG_ROTL(x, b) (((x) << (b)) | ((x) >> (64 - (b))))
#define DNG_SIP_ROUND do { \
    v0 += v1; v1 = DNG_ROTL(v1, 13); v1 ^= v0; v0 = DNG_ROTL(v0, 32); \
    v2 += v3; v3 = DNG_ROTL(v3, 16); v3 ^= v2; \
    v0 += v3; v3 = DNG_ROTL(v3, 21); v3 ^= v0; \
    v2 += v1; v1 = DNG_ROTL(v1, 17); v1 ^= v2; v2 = DNG_ROTL(v2, 32); \
} while (0)
static uint64_t dng_siphash13(const unsigned char* p, int64_t n, uint64_t k0, uint64_t k1) {
    uint64_t v0 = k0 ^ UINT64_C(0x736f6d6570736575), v1 = k1 ^ UINT64_C(0x646f72616e646f6d);
    uint64_t v2 = k0 ^ UINT64_C(0x6c7967656e657261), v3 = k1 ^ UINT64_C(0x7465646279746573);
    uint64_t last = (uint64_t)n << 56, m;
    for (; n >= 8; p += 8, n -= 8) {
        memcpy(&m, p, 8);
        v3 ^= m; DNG_SIP_ROUND; v0 ^= m;
    }
    for (int64_t i = 0; i < n; i++) last |= (uint64_t)p[i] << (8 * i);
    v3 ^= last; DNG_SIP_ROUND; v0 ^= last;
    v2 ^= 0xff;
    DNG_SIP_ROUND; DNG_SIP_ROUND; DNG_SIP_ROUND;
    return v0 ^ v1 ^ v2 ^ v3;
}
static uint64_t dng_hash_str(dng_str s) {
    return dng_siphash13((const unsigned char*)s.ptr, s.len, dng_hash_k0, dng_hash_k1);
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
#define DNG_MUTEX_INIT SRWLOCK_INIT
#define DNG_COND_INIT CONDITION_VARIABLE_INIT
static void dng_mutex_init(dng_mutex* m) { InitializeSRWLock(m); }
static void dng_mutex_destroy(dng_mutex* m) { (void)m; }
static void dng_lock(dng_mutex* m) { AcquireSRWLockExclusive(m); }
static bool dng_trylock(dng_mutex* m) { return TryAcquireSRWLockExclusive(m) != 0; }
static void dng_unlock(dng_mutex* m) { ReleaseSRWLockExclusive(m); }
static void dng_cond_init(dng_cond* c) { InitializeConditionVariable(c); }
static void dng_cond_destroy(dng_cond* c) { (void)c; }
static void dng_cond_wait(dng_cond* c, dng_mutex* m) { SleepConditionVariableSRW(c, m, INFINITE, 0); }
static void dng_cond_broadcast(dng_cond* c) { WakeAllConditionVariable(c); }
static void dng_cond_signal(dng_cond* c) { WakeConditionVariable(c); }
#else
#include <pthread.h>
typedef pthread_mutex_t dng_mutex;
typedef pthread_cond_t dng_cond;
typedef pthread_t dng_os_thread;
#define DNG_MUTEX_INIT PTHREAD_MUTEX_INITIALIZER
#define DNG_COND_INIT PTHREAD_COND_INITIALIZER
static void dng_mutex_init(dng_mutex* m) { pthread_mutex_init(m, NULL); }
static void dng_mutex_destroy(dng_mutex* m) { pthread_mutex_destroy(m); }
static void dng_lock(dng_mutex* m) { pthread_mutex_lock(m); }
static bool dng_trylock(dng_mutex* m) { return pthread_mutex_trylock(m) == 0; }
static void dng_unlock(dng_mutex* m) { pthread_mutex_unlock(m); }
static void dng_cond_init(dng_cond* c) { pthread_cond_init(c, NULL); }
static void dng_cond_destroy(dng_cond* c) { pthread_cond_destroy(c); }
static void dng_cond_wait(dng_cond* c, dng_mutex* m) { pthread_cond_wait(c, m); }
static void dng_cond_broadcast(dng_cond* c) { pthread_cond_broadcast(c); }
static void dng_cond_signal(dng_cond* c) { pthread_cond_signal(c); }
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
static void* dng_thread_main(void* t) {
    dng_in_thread = true;
    dng_stack_guard_thread();
    pthread_cleanup_push(dng_stack_guard_thread_end, NULL);
    ((dng_thread*)t)->run((dng_thread*)t);
    pthread_cleanup_pop(1);
    return NULL;
}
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
    int64_t timer; /* async: position + 1 in the timer heap, 0 = no timer */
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
    if (wk) dng_wake(wk);
    dng_unlock(&c->m);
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
    if (wk) dng_wake(wk);
    dng_unlock(&c->m);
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
typedef struct { int64_t at, seq; dng_chan* c; int64_t fd; void* wait; } dng_timer;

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
static void dng_task_wake(void* p) {
    dng_task* t = (dng_task*)p;
    if (!t || t->queued) return;
    t->queued = true;
    t->next = NULL;
    if (dng_rq_tail) dng_rq_tail->next = t; else dng_rq_head = t;
    dng_rq_tail = t;
}
#define DNG_JOB_THREADS 64
typedef struct dng_job {
    dng_clo* clo;
    void (*run)(dng_clo*);
    struct dng_job* next;
} dng_job;
static dng_mutex dng_rmx = DNG_MUTEX_INIT;
static dng_cond dng_job_cv = DNG_COND_INIT;
static dng_cond dng_job_end = DNG_COND_INIT;
static dng_task* dng_rhead;
static dng_job *dng_job_head, *dng_job_tail;
static int64_t dng_jobs, dng_jobs_queued, dng_job_threads, dng_job_idle;
static bool dng_wk_up;
#ifdef _WIN32
static HANDLE dng_wk_event;
#else
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
static int dng_wk[2] = { -1, -1 };
#endif
static void dng_wk_net_init(void);
static bool dng_wk_net_post(void);
static void dng_wk_signal(void) {
#ifdef _WIN32
    if (!dng_wk_net_post()) SetEvent(dng_wk_event);
#else
    int e = errno;
    ssize_t n = write(dng_wk[1], "", 1);
    (void)n;
    errno = e;
#endif
}
static void dng_wk_init(void) {
    if (dng_wk_up) return;
#ifdef _WIN32
    dng_wk_event = CreateEventW(NULL, FALSE, FALSE, NULL);
    if (!dng_wk_event) dng_panic_cstr("không tạo được event cho vòng lặp async");
#else
    if (pipe(dng_wk) != 0) dng_panic_cstr("không tạo được pipe cho vòng lặp async");
    for (int i = 0; i < 2; i++) {
        fcntl(dng_wk[i], F_SETFD, FD_CLOEXEC);
        fcntl(dng_wk[i], F_SETFL, O_NONBLOCK);
    }
#endif
    dng_wk_net_init();
    dng_lock(&dng_rmx);
    dng_wk_up = true;
    dng_unlock(&dng_rmx);
}
static void dng_wk_drain(void) {
#ifndef _WIN32
    char b[64];
    while (read(dng_wk[0], b, sizeof b) == (ssize_t)sizeof b) {}
#endif
}
static void dng_exec_only(void) {
    if (dng_in_thread) {
        dng_panic_cstr("không gọi được `async fn` / `task.sleep_ms` / socket từ trong thread: executor chỉ chạy trên thread của `main`");
    }
}
static void dng_wake(void* p) {
    if (!dng_in_thread) { dng_task_wake(p); return; }
    dng_task* t = (dng_task*)p;
    dng_lock(&dng_rmx);
    t->rnext = dng_rhead;
    dng_rhead = t;
    if (dng_wk_up) dng_wk_signal();
    dng_unlock(&dng_rmx);
}
static void dng_job_loop(void) {
    dng_in_thread = true;
    dng_lock(&dng_rmx);
    for (;;) {
        while (!dng_job_head) {
            dng_job_idle++;
            dng_cond_wait(&dng_job_cv, &dng_rmx);
            dng_job_idle--;
        }
        dng_job* j = dng_job_head;
        dng_job_head = j->next;
        if (!dng_job_head) dng_job_tail = NULL;
        dng_jobs_queued--;
        dng_unlock(&dng_rmx);
        j->run(j->clo);
        dng_drop_clo(&j->clo);
        dng_free(j);
        dng_lock(&dng_rmx);
        if (--dng_jobs == 0) {
            dng_cond_broadcast(&dng_job_end);
            dng_wk_signal();
        }
    }
}
#ifdef _WIN32
static DWORD WINAPI dng_job_main(LPVOID p) { (void)p; dng_stack_guard_thread(); dng_job_loop(); return 0; }
#else
static void* dng_job_main(void* p) { (void)p; dng_stack_guard_thread(); dng_job_loop(); return NULL; }
#endif
static bool dng_job_thread(void) {
#ifdef _WIN32
    HANDLE h = CreateThread(NULL, 0, dng_job_main, NULL, 0, NULL);
    if (h) CloseHandle(h);
    return h != NULL;
#else
    pthread_attr_t a;
    pthread_t th;
    pthread_attr_init(&a);
    pthread_attr_setdetachstate(&a, PTHREAD_CREATE_DETACHED);
    pthread_attr_setstacksize(&a, (size_t)8 << 20);
    bool ok = pthread_create(&th, &a, dng_job_main, NULL) == 0;
    pthread_attr_destroy(&a);
    return ok;
#endif
}
static void dng_job_start(dng_clo* c, void (*run)(dng_clo*)) {
    dng_exec_only();
    dng_wk_init();
    dng_job* j = (dng_job*)dng_alloc(sizeof *j);
    j->clo = c;
    j->run = run;
    j->next = NULL;
    dng_lock(&dng_rmx);
    if (dng_job_tail) dng_job_tail->next = j; else dng_job_head = j;
    dng_job_tail = j;
    dng_jobs++;
    dng_jobs_queued++;
    bool grow = dng_jobs_queued > dng_job_idle && dng_job_threads < DNG_JOB_THREADS;
    if (grow) dng_job_threads++;
    dng_cond_signal(&dng_job_cv);
    dng_unlock(&dng_rmx);
    if (!grow || dng_job_thread()) return;
    dng_lock(&dng_rmx);
    bool none = --dng_job_threads == 0;
    dng_unlock(&dng_rmx);
    if (none) dng_panic_cstr("không tạo được thread");
}
static void dng_run_job_c(dng_clo* c) { ((void (*)(void**))c->code)(c->env); }
static int dng_stop_hit;
static bool dng_stop_on;
static dng_chan** dng_stop_ws;
static int64_t dng_nstop, dng_capstop;
#ifdef _WIN32
static BOOL WINAPI dng_stop_handler(DWORD ev) {
    if (__atomic_exchange_n(&dng_stop_hit, 1, __ATOMIC_ACQ_REL)) return FALSE;
    dng_wk_signal();
    if (ev != CTRL_C_EVENT && ev != CTRL_BREAK_EVENT) Sleep(INFINITE);
    return TRUE;
}
#else
static void dng_stop_handler(int sig) {
    if (__atomic_exchange_n(&dng_stop_hit, 1, __ATOMIC_ACQ_REL)) {
        signal(sig, SIG_DFL);
        raise(sig);
        return;
    }
    dng_wk_signal();
}
#endif
static void dng_stop_deliver(void) {
    if (dng_nstop == 0 || !__atomic_load_n(&dng_stop_hit, __ATOMIC_ACQUIRE)) return;
    while (dng_nstop > 0) {
        dng_chan* c = dng_stop_ws[--dng_nstop];
        int64_t z = 0;
        dng_chan_send(c, &z);
        dng_drop_tx(&c);
    }
}
static dng_chan* dng_os_stop_wait(void) {
    dng_exec_only();
    if (!dng_stop_on) {
        dng_wk_init();
        dng_stop_on = true;
#ifdef _WIN32
        SetConsoleCtrlHandler(dng_stop_handler, TRUE);
#else
        struct sigaction a;
        memset(&a, 0, sizeof a);
        a.sa_handler = dng_stop_handler;
        a.sa_flags = SA_RESTART;
        sigaction(SIGINT, &a, NULL);
        sigaction(SIGTERM, &a, NULL);
#endif
    }
    dng_chan* c = dng_chan_new(8, NULL);
    if (dng_nstop == dng_capstop) {
        dng_capstop = dng_capstop ? dng_capstop * 2 : 4;
        dng_stop_ws = (dng_chan**)realloc(dng_stop_ws, (size_t)dng_capstop * sizeof *dng_stop_ws);
        if (!dng_stop_ws) dng_panic_oom();
    }
    dng_stop_ws[dng_nstop++] = c;
    dng_stop_deliver();
    return c;
}
static int dng_remote_state(void) {
    dng_lock(&dng_rmx);
    int r = dng_rhead ? 0 : dng_jobs > 0 || dng_nstop > 0 ? 1 : 2;
    dng_unlock(&dng_rmx);
    return r;
}
static void dng_loop_end(void) {
    dng_lock(&dng_rmx);
    while (dng_jobs > 0) dng_cond_wait(&dng_job_end, &dng_rmx);
    dng_unlock(&dng_rmx);
    while (dng_nstop > 0) dng_drop_tx(&dng_stop_ws[--dng_nstop]);
}
static void dng_fine_timer(int64_t ms) {
#ifdef _WIN32
    enum { UNLOADED, COARSE, FINE, MISSING };
    static int state = UNLOADED;
    static unsigned(WINAPI* begin)(unsigned);
    static unsigned(WINAPI* end)(unsigned);
    bool want = ms > 0 && ms < 100;
    if (ms == 0 || state == MISSING || want == (state == FINE)) return;
    if (state == UNLOADED) {
        HMODULE lib = LoadLibraryExA("winmm.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (lib) {
            begin = (void*)GetProcAddress(lib, "timeBeginPeriod");
            end = (void*)GetProcAddress(lib, "timeEndPeriod");
        }
        if (!begin || !end) { state = MISSING; return; }
    }
    (want ? begin : end)(1);
    state = want ? FINE : COARSE;
#else
    (void)ms;
#endif
}
static void dng_io_wait(int64_t ms) {
    if (ms == 0) return;
    dng_fine_timer(ms);
    if (dng_wk_up) {
#ifdef _WIN32
        WaitForSingleObject(dng_wk_event, ms < 0 ? INFINITE : (DWORD)(ms > 0x7ffffff0 ? 0x7ffffff0 : ms));
#else
        struct pollfd f = { dng_wk[0], POLLIN, 0 };
        if (poll(&f, 1, ms < 0 ? -1 : (int)(ms > 0x7fffffff ? 0x7fffffff : ms)) > 0) dng_wk_drain();
#endif
        return;
    }
#ifdef _WIN32
    Sleep((DWORD)(ms > 0x7fffffff ? 0x7fffffff : ms));
#else
    struct timespec ts = { (time_t)(ms / 1000), (long)(ms % 1000) * 1000000L };
    nanosleep(&ts, NULL);
#endif
}
static void dng_remote_drain(void) {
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
static void dng_timer_put(int64_t i, dng_timer t) {
    dng_timers[i] = t;
    t.c->timer = i + 1;
}
static void dng_timer_sift(int64_t i, dng_timer t) {
    while (i > 0 && dng_timer_less(&t, &dng_timers[(i - 1) / 2])) { dng_timer_put(i, dng_timers[(i - 1) / 2]); i = (i - 1) / 2; }
    for (;;) {
        int64_t k = 2 * i + 1;
        if (k >= dng_ntimers) break;
        if (k + 1 < dng_ntimers && dng_timer_less(&dng_timers[k + 1], &dng_timers[k])) k++;
        if (!dng_timer_less(&dng_timers[k], &t)) break;
        dng_timer_put(i, dng_timers[k]);
        i = k;
    }
    dng_timer_put(i, t);
}
static void dng_timer_add(dng_timer t) {
    if (dng_ntimers == dng_captimers) {
        dng_captimers = dng_captimers ? dng_captimers * 2 : 64;
        dng_timers = (dng_timer*)realloc(dng_timers, (size_t)dng_captimers * sizeof(dng_timer));
        if (!dng_timers) dng_panic_oom();
    }
    t.seq = dng_timer_seq++;
    int64_t i = dng_ntimers;
    dng_timers[i] = t;
    dng_ntimers++;
    dng_timer_sift(i, t);
}
static dng_timer dng_timer_take(int64_t i) {
    dng_timer t = dng_timers[i], last = dng_timers[--dng_ntimers];
    if (i < dng_ntimers) dng_timer_sift(i, last);
    t.c->timer = 0;
    return t;
}
static dng_chan* dng_task_sleep(int64_t ms) {
    dng_exec_only();
    dng_chan* c = dng_chan_new(1, NULL);
    if (dng_loop_now < 0) dng_loop_now = dng_now_ms();
    dng_timer t = { dng_deadline(dng_loop_now, ms), 0, c, -1, NULL };
    dng_timer_add(t);
    return c;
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
    while (dng_ntimers > 0) { dng_timer t = dng_timer_take(0); dng_drop_tx(&t.c); } /* stale sleepers */
#ifdef DNG_ALLOC_CHECK
    fprintf(stderr, "dng: live allocations after cancel: %lld\n", (long long)dng_live_allocs);
#endif
}
#ifdef DNG_NET
static int64_t dng_nwaiters;
#if defined(__linux__)
/* epoll: one slot per fd number holds at most one reader and one writer; cost per turn follows the ready sockets, not
   the idle ones (R-05). A second waiter in the same direction wakes the first, which simply retries its call. */
#include <sys/epoll.h>
typedef struct { dng_chan* r; dng_chan* w; bool armed; } dng_slot;
static dng_slot* dng_slots;
static int64_t dng_capslots;
static int dng_epfd = -1;
#elif !defined(_WIN32)
typedef struct { int64_t fd; int ev; dng_chan* c; } dng_waiter; /* ev: 0 = readable, 1 = writable */
static dng_waiter* dng_waiters;
static int64_t dng_capwaiters;
#endif
static void dng_net_poll(int64_t wait_ms);
static void dng_net_expire(dng_timer* t);
static void dng_net_close(int64_t fd);
static void dng_net_ready(dng_chan** c) {
    if (!*c) return;
    if ((*c)->timer) { dng_timer t = dng_timer_take((*c)->timer - 1); dng_drop_tx(&t.c); }
    int64_t z = 0;
    dng_chan_send(*c, &z);
    dng_drop_tx(c);
}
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
#ifndef DNG_NET
static void dng_wk_net_init(void) {}
static bool dng_wk_net_post(void) { return false; }
#endif
static void dng_run_loop(dng_chan* rx) {
    for (;;) {
        dng_stop_deliver();
        dng_run_ready();
        if (dng_chan_has(rx)) { dng_loop_end(); return; }
        int ext = dng_remote_state();
        if (ext == 0) continue;
#ifdef DNG_NET
        int64_t nw = dng_nwaiters;
#else
        int64_t nw = 0;
#endif
        if (dng_ntimers == 0 && nw == 0 && ext == 2) dng_panic_cstr("bế tắc: không còn task nào chạy được nhưng `main` chưa xong");
        int64_t now = dng_now_ms();
        int64_t wait = dng_ntimers > 0 ? (dng_timers[0].at > now ? dng_timers[0].at - now : 0) : -1;
#ifdef DNG_NET
        if (nw > 0 || dng_wk_up) dng_net_poll(wait);
        else
#endif
        dng_io_wait(wait);
        now = dng_now_ms();
        dng_loop_now = now;
        while (dng_ntimers > 0 && dng_timers[0].at <= now) {
            dng_timer t = dng_timer_take(0);
            dng_loop_now = t.at;
#ifdef DNG_NET
            if (t.fd >= 0) dng_net_expire(&t);
#endif
            int64_t z = 1;
            dng_chan_send(t.c, &z);
            dng_drop_tx(&t.c);
            dng_run_ready();
            if (dng_chan_has(rx)) { dng_loop_end(); return; }
        }
    }
}
#endif /* DNG_THREADS */

/* ---------------------------------------------------------------- Rc[T] / Arc[T] / Weak */

typedef struct dng_rc {
    int64_t refs;
    int64_t weaks;
    void (*drop)(void*);
    int busy;
    bool atomic;
    void* owner;
#ifdef DNG_THREADS
    dng_mutex m;
#endif
} dng_rc;
#define DNG_RC_HDR ((sizeof(dng_rc) + 15) & ~(size_t)15)
static inline void* dng_rc_val(dng_rc* c) { return (char*)c + DNG_RC_HDR; }
static dng_rc* dng_rc_new(size_t elsz, void (*drop)(void*), const void* v, bool atomic) {
    dng_rc* c = (dng_rc*)dng_alloc(DNG_RC_HDR + elsz);
    c->refs = 1;
    c->weaks = 1;
    c->drop = drop;
    c->busy = 0;
    c->atomic = atomic;
    c->owner = NULL;
#ifdef DNG_THREADS
    if (atomic) dng_mutex_init(&c->m);
#endif
    if (elsz) memcpy(dng_rc_val(c), v, elsz);
    return c;
}
#ifdef DNG_THREADS
typedef struct dng_rc_wait {
    const void* thread;
    dng_rc* cell;
    struct dng_rc_wait* next;
} dng_rc_wait;
static _Thread_local int dng_rc_held;
static dng_mutex dng_rc_waits_m = DNG_MUTEX_INIT;
static dng_rc_wait* dng_rc_waits;
static bool dng_rc_would_deadlock(dng_rc* c) {
    const void* owner = __atomic_load_n(&c->owner, __ATOMIC_ACQUIRE);
    dng_rc_wait* w = dng_rc_waits;
    while (owner && w) {
        if (w->thread != owner) { w = w->next; continue; }
        owner = __atomic_load_n(&w->cell->owner, __ATOMIC_ACQUIRE);
        if (owner == (void*)&dng_rc_held) return true;
        w = dng_rc_waits;
    }
    return false;
}
static DNG_COLD void dng_rc_lock_nested(dng_rc* c) {
    dng_lock(&dng_rc_waits_m);
    if (dng_rc_would_deadlock(c)) {
        dng_unlock(&dng_rc_waits_m);
        dng_panic_cstr("bế tắc: các thread giữ `Arc` này và chờ `Arc` kia theo vòng; `update` lồng nhau phải theo cùng một thứ tự");
    }
    dng_rc_wait self = { &dng_rc_held, c, dng_rc_waits };
    dng_rc_waits = &self;
    dng_unlock(&dng_rc_waits_m);
    dng_lock(&c->m);
    dng_lock(&dng_rc_waits_m);
    dng_rc_wait** p = &dng_rc_waits;
    while (*p != &self) p = &(*p)->next;
    *p = self.next;
    dng_unlock(&dng_rc_waits_m);
}
#endif
static void dng_rc_enter(dng_rc* c, bool atomic) {
#ifdef DNG_THREADS
    if (!atomic) {
#endif
        if (c->busy) dng_panic_cstr(atomic ? "Arc đang được cập nhật" : "Rc đang được cập nhật");
        c->busy = 1;
#ifdef DNG_THREADS
        return;
    }
    if (__atomic_load_n(&c->owner, __ATOMIC_ACQUIRE) == (void*)&dng_rc_held)
        dng_panic_cstr("Arc đang được cập nhật");
    if (dng_rc_held == 0) dng_lock(&c->m);
    else if (!dng_trylock(&c->m)) dng_rc_lock_nested(c);
    dng_rc_held++;
    __atomic_store_n(&c->owner, (void*)&dng_rc_held, __ATOMIC_RELEASE);
#endif
}
static void dng_rc_leave(dng_rc* c, bool atomic) {
#ifdef DNG_THREADS
    if (atomic) {
        __atomic_store_n(&c->owner, NULL, __ATOMIC_RELEASE);
        dng_unlock(&c->m);
        dng_rc_held--;
        return;
    }
#else
    (void)atomic;
#endif
    c->busy = 0;
}
static inline void dng_rc_release_weak(dng_rc* c, bool atomic) {
    if ((atomic ? DNG_ATOMIC_ADD(&c->weaks, -1) : --c->weaks) != 0) return;
#ifdef DNG_THREADS
    if (atomic) dng_mutex_destroy(&c->m);
#endif
    dng_free(c);
}
static _Thread_local dng_rc* dng_rc_dead;
static _Thread_local bool dng_rc_draining;
static void dng_rc_drain(dng_rc* c) {
    c->owner = dng_rc_dead;
    dng_rc_dead = c;
    if (dng_rc_draining) return;
    dng_rc_draining = true;
    while ((c = dng_rc_dead)) {
        dng_rc_dead = (dng_rc*)c->owner;
        c->drop(dng_rc_val(c));
        dng_rc_release_weak(c, c->atomic);
    }
    dng_rc_draining = false;
}
static inline void dng_rc_release(dng_rc* c, bool atomic, bool nests) {
    int64_t n = atomic ? DNG_ATOMIC_ADD(&c->refs, -1) : --c->refs;
    if (n != 0) return;
    if (nests) { dng_rc_drain(c); return; }
    if (c->drop) c->drop(dng_rc_val(c));
    dng_rc_release_weak(c, atomic);
}
static dng_rc* dng_rc_downgrade(dng_rc* c) {
    if (c->atomic) DNG_ATOMIC_ADD(&c->weaks, 1); else c->weaks++;
    return c;
}
static bool dng_rc_upgrade(dng_rc* c, dng_rc** out) {
    if (!c->atomic) {
        if (c->refs == 0) return false;
        c->refs++;
    } else {
        int64_t n = __atomic_load_n(&c->refs, __ATOMIC_ACQUIRE);
        do {
            if (n == 0) return false;
        } while (!__atomic_compare_exchange_n(&c->refs, &n, n + 1, true, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE));
    }
    *out = c;
    return true;
}
static void dng_drop_rc(dng_rc** p) { dng_rc* c = *p; *p = NULL; if (c) dng_rc_release(c, false, false); }
static void dng_drop_rcn(dng_rc** p) { dng_rc* c = *p; *p = NULL; if (c) dng_rc_release(c, false, true); }
static void dng_drop_arc(dng_rc** p) { dng_rc* c = *p; *p = NULL; if (c) dng_rc_release(c, true, false); }
static void dng_drop_arcn(dng_rc** p) { dng_rc* c = *p; *p = NULL; if (c) dng_rc_release(c, true, true); }
static void dng_drop_weak(dng_rc** p) { dng_rc* c = *p; *p = NULL; if (c) dng_rc_release_weak(c, c->atomic); }
static dng_rc* dng_clone_rc(dng_rc* const* p) { dng_rc* c = *p; if (c) c->refs++; return c; }
static dng_rc* dng_clone_arc(dng_rc* const* p) { dng_rc* c = *p; if (c) DNG_ATOMIC_ADD(&c->refs, 1); return c; }
#define dng_clone_rcn dng_clone_rc
#define dng_clone_arcn dng_clone_arc
static dng_rc* dng_clone_weak(dng_rc* const* p) { return *p ? dng_rc_downgrade(*p) : NULL; }
static void dng_fmt_rc(dng_sb* sb, dng_rc* const* v) { (void)v; dng_sb_lit(sb, "Rc", 2); }
static void dng_fmt_arc(dng_sb* sb, dng_rc* const* v) { (void)v; dng_sb_lit(sb, "Arc", 3); }
#define dng_fmt_rcn dng_fmt_rc
#define dng_fmt_arcn dng_fmt_arc
static void dng_fmt_weak(dng_sb* sb, dng_rc* const* v) { (void)v; dng_sb_lit(sb, "Weak", 4); }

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
typedef struct { uint8_t* data; int64_t len, cap; } dng_u8s;
static void dng_u8s_set(void* list, const char* b, int64_t n) {
    dng_u8s* l = (dng_u8s*)list;
    if (l->cap < n) {
        l->data = (uint8_t*)dng_realloc_n(l->data, n, 1);
        l->cap = n;
    }
    if (n > 0) memcpy(l->data, b, (size_t)n);
    l->len = n;
}
static int64_t dng_bin_text(void* list, dng_str* out) {
    const dng_u8s* l = (const dng_u8s*)list;
    if (l->len > 0 && !dng_utf8_valid(l->data, l->len)) return 0;
    dng_sb sb = { NULL, 0, 0 };
    if (l->len > 0) dng_sb_lit(&sb, (const char*)l->data, l->len);
    dng_set_owned(out, &sb);
    return 1;
}
static void dng_bin_set(void* list, dng_str s) { dng_u8s_set(list, s.ptr, s.len); }
static int64_t dng_fs_stat(dng_str path, int64_t* size, int64_t* modified, dng_str* err) {
    DNG_PC_OR_FAIL(pc, path, err);
    dng_stat_t st;
    errno = 0;
    int rc = dng_stat(pc, &st);
    int e = errno;
    dng_free(pc);
    if (rc != 0) return dng_fs_fail(path, e ? e : EIO, err);
    if (DNG_IS_DIR(st.st_mode)) return dng_fs_fail(path, EISDIR, err);
    *size = (int64_t)st.st_size;
    *modified = (int64_t)st.st_mtime * 1000;
    return 0;
}
static int64_t dng_fs_read_bytes(dng_str path, void* out, dng_str* err) {
    DNG_PC_OR_FAIL(pc, path, err);
    errno = 0;
#ifdef _WIN32
    FILE* f = _wfopen(pc, L"rb");
#else
    FILE* f = fopen(pc, "rb");
#endif
    int e = errno;
    dng_free(pc);
    if (!f) return dng_fs_fail(path, e ? e : EIO, err);
    dng_u8s* l = (dng_u8s*)out;
    l->len = 0;
    for (;;) {
        if (l->cap - l->len < 65536) {
            int64_t cap = l->cap * 2 < l->len + 65536 ? l->len + 65536 : l->cap * 2;
            l->data = (uint8_t*)dng_realloc_n(l->data, cap, 1);
            l->cap = cap;
        }
        size_t n = fread(l->data + l->len, 1, (size_t)(l->cap - l->len), f);
        if (n == 0) break;
        l->len += (int64_t)n;
    }
    bool bad = ferror(f) != 0;
    e = errno;
    fclose(f);
    return bad ? dng_fs_fail(path, e ? e : EIO, err) : 0;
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
static void dng_io_flush(void) {
    fflush(stdout);
    fflush(stderr);
}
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
    if (args.len > 0 && args.ptr[args.len - 1] != 0) return dng_proc_fail(4, cmd, "tham số thiếu NUL kết thúc", msg); /* S1: raw entry point */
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
    if (args.len > 0 && args.ptr[args.len - 1] != 0) return dng_proc_fail(4, cmd, "tham số thiếu NUL kết thúc", msg); /* S1: raw entry point */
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
static int64_t dng_net_connect(int64_t id, int64_t* fd, dng_str* msg) { (void)id; (void)fd; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dng_net_connect_done(int64_t fd, dng_str* msg) { (void)fd; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dng_net_read_bytes(int64_t fd, int64_t max, void* o, dng_str* msg) { (void)fd; (void)max; (void)o; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dng_net_write_bytes(int64_t fd, void* d, int64_t off, int64_t* n, dng_str* msg) { (void)fd; (void)d; (void)off; (void)n; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dng_net_udp_bind(dng_str a, int64_t* fd, dng_str* msg) { (void)a; (void)fd; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dng_net_udp_recv(int64_t fd, int64_t max, void* o, dng_str* from, dng_str* msg) { (void)fd; (void)max; (void)o; (void)from; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dng_net_udp_send(int64_t fd, int64_t id, void* d, dng_str* msg) { (void)fd; (void)id; (void)d; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dng_net_read(int64_t fd, int64_t max, dng_str* o, dng_str* msg) { (void)fd; (void)max; (void)o; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dng_net_write(int64_t fd, dng_str d, int64_t off, int64_t* n, dng_str* msg) { (void)fd; (void)d; (void)off; (void)n; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static void dng_net_close(int64_t fd) { (void)fd; }
static void dng_net_finish(int64_t fd) { (void)fd; }
static void dng_net_abort(int64_t fd) { (void)fd; }
static dng_chan* dng_net_done(void) {
    dng_chan* c = dng_chan_new(8, NULL);
    dng_chan* tx = c;
    dng_net_ready(&tx);
    return c;
}
static void dng_net_expire(dng_timer* t) { (void)t; }
static int64_t dng_net_deadline(int64_t ms) { return dng_deadline(dng_now_ms(), ms); }
static dng_chan* dng_net_wait(int64_t fd, int64_t ev, int64_t at) { (void)fd; (void)ev; (void)at; return dng_net_done(); }
static int64_t dng_net_resolve(dng_str a, int64_t* id, dng_str* msg) { (void)a; (void)id; return dng_net_fail_str(msg, "std.net không có trên wasm32"); }
static dng_chan* dng_net_resolve_wait(int64_t id, int64_t at) { (void)id; (void)at; return dng_net_done(); }
static void dng_net_resolve_free(int64_t id) { (void)id; }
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
typedef struct {
    int64_t refs, done;
    int rc;
    char *host, *port;
    struct addrinfo *res, *cur;
#ifdef _WIN32
    dng_afd_wait* w;
#else
    int rfd, wfd;
#endif
} dng_dns;
static dng_dns** dng_dns_tab;
static int64_t dng_dns_cap;
static void dng_dns_release(dng_dns* d) {
    if (DNG_ATOMIC_ADD(&d->refs, -1) != 0) return;
    if (d->res) freeaddrinfo(d->res);
    free(d->host);
    free(d);
}
static dng_dns* dng_dns_get(int64_t id) { return id >= 0 && id < dng_dns_cap ? dng_dns_tab[id] : NULL; }
static int dng_dns_query(dng_dns* d, int type, int flags) {
    struct addrinfo hints;
    memset(&hints, 0, sizeof hints);
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = type;
    hints.ai_flags = flags;
    return getaddrinfo(*d->host ? d->host : NULL, d->port, &hints, &d->res);
}
static int64_t dng_dns_parse(dng_str addr, dng_dns** out, dng_str* msg) {
    int64_t colon = -1;
    for (int64_t i = 0; i < addr.len; i++) if (addr.ptr[i] == ':') colon = i;
    if (colon < 0 || memchr(addr.ptr, 0, (size_t)addr.len)) { dng_net_text(msg, "địa chỉ phải có dạng host:cổng"); return 5; }
    dng_dns* d = (dng_dns*)calloc(1, sizeof *d);
    char* host = (char*)malloc((size_t)addr.len + 1);
    if (!d || !host) dng_panic_oom();
    const char* h = addr.ptr;
    int64_t hl = colon;
    if (hl >= 2 && h[0] == '[' && h[hl - 1] == ']') { h++; hl -= 2; }
    memcpy(host, h, (size_t)hl);
    host[hl] = 0;
    d->host = host;
    d->port = host + hl + 1;
    memcpy(d->port, addr.ptr + colon + 1, (size_t)(addr.len - colon - 1));
    d->port[addr.len - colon - 1] = 0;
    d->refs = 1;
#ifndef _WIN32
    d->rfd = d->wfd = -1;
#endif
    *out = d;
    return 0;
}
static void dng_dns_work(dng_dns* d) {
    d->rc = dng_dns_query(d, SOCK_STREAM, 0);
    d->cur = d->res;
#ifdef _WIN32
    dng_afd_wait* w = d->w;
    DNG_ATOMIC_ADD(&d->done, 1);
    PostQueuedCompletionStatus(dng_iocp, 0, 0, &w->ov);
#else
    int fd = d->wfd;
    DNG_ATOMIC_ADD(&d->done, 1);
    close(fd);
#endif
    dng_dns_release(d);
}
#ifdef _WIN32
static DWORD WINAPI dng_dns_main(LPVOID p) { dng_dns_work((dng_dns*)p); return 0; }
#else
static void* dng_dns_main(void* p) { dng_dns_work((dng_dns*)p); return NULL; }
#endif
static bool dng_dns_start(dng_dns* d) {
    d->refs = 2;
#ifdef _WIN32
    d->w = (dng_afd_wait*)calloc(1, sizeof *d->w);
    if (!d->w) dng_panic_oom();
    HANDLE h = CreateThread(NULL, 0, dng_dns_main, d, 0, NULL);
    if (h) { CloseHandle(h); dng_nwaiters++; return true; }
    free(d->w);
    d->w = NULL;
#else
    int p[2];
    if (pipe(p) == 0) {
        fcntl(p[0], F_SETFD, FD_CLOEXEC);
        fcntl(p[1], F_SETFD, FD_CLOEXEC);
        d->rfd = p[0];
        d->wfd = p[1];
        pthread_attr_t a;
        pthread_t th;
        pthread_attr_init(&a);
        pthread_attr_setdetachstate(&a, PTHREAD_CREATE_DETACHED);
        pthread_attr_setstacksize(&a, (size_t)1 << 20);
        bool ok = pthread_create(&th, &a, dng_dns_main, d) == 0;
        pthread_attr_destroy(&a);
        if (ok) return true;
        close(p[0]);
        close(p[1]);
    }
#endif
    d->refs = 1;
    return false;
}
/* 0 = addresses ready, 10 = wait with dng_net_resolve_wait, else error code; `id` is freed by dng_net_resolve_free */
static int64_t dng_net_resolve(dng_str addr, int64_t* id, dng_str* msg) {
    dng_net_init();
    dng_dns* d;
    int64_t rc = dng_dns_parse(addr, &d, msg);
    if (rc) return rc;
    if (dng_dns_query(d, SOCK_STREAM, AI_NUMERICHOST) == 0) { d->cur = d->res; d->done = 1; rc = 0; }
    else if (dng_dns_start(d)) rc = 10;
    else { dng_dns_release(d); dng_net_text(msg, "không tạo được luồng phân giải địa chỉ"); return 5; }
    int64_t i = 0;
    while (i < dng_dns_cap && dng_dns_tab[i]) i++;
    if (i == dng_dns_cap) {
        int64_t cap = dng_dns_cap ? dng_dns_cap * 2 : 16;
        dng_dns_tab = (dng_dns**)realloc(dng_dns_tab, (size_t)cap * sizeof *dng_dns_tab);
        if (!dng_dns_tab) dng_panic_oom();
        memset(dng_dns_tab + dng_dns_cap, 0, (size_t)(cap - dng_dns_cap) * sizeof *dng_dns_tab);
        dng_dns_cap = cap;
    }
    dng_dns_tab[i] = d;
    *id = i;
    return rc;
}
#ifdef _WIN32
static void dng_wk_net_init(void) { dng_net_init(); }
static bool dng_wk_net_post(void) { return PostQueuedCompletionStatus(dng_iocp, 0, 0, NULL) != 0; }
static void dng_net_poll(int64_t wait_ms) {
    OVERLAPPED_ENTRY e[64];
    dng_fine_timer(wait_ms);
    ULONG got = 0;
    DWORD t = wait_ms < 0 ? INFINITE : (DWORD)(wait_ms > 0x7ffffff0 ? 0x7ffffff0 : wait_ms);
    if (!GetQueuedCompletionStatusEx(dng_iocp, e, 64, &got, t, FALSE)) return; /* timeout: the loop turns again */
    for (ULONG i = 0; i < got; i++) { /* any event (even error/hangup) lets the task retry its call */
        dng_afd_wait* w = (dng_afd_wait*)e[i].lpOverlapped;
        if (!w) continue;
        dng_net_ready(&w->c);
        free(w);
        dng_nwaiters--;
    }
}
static dng_chan* dng_net_arm(int64_t fd, int64_t ev, void** wait) {
    *wait = NULL;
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
        if (st == 0 || st == 0x103 /* PENDING */) { dng_nwaiters++; *wait = w; return c; } /* a packet follows either way */
        free(w); /* the call failed (e.g. a bad handle): wake now, the task's retry reports the error */
    }
    dng_net_ready(&tx);
    return c;
}
static void dng_net_expire(dng_timer* t) {
    dng_afd_wait* w = (dng_afd_wait*)t->wait;
    HANDLE h = w->info.h[0].h;
    if (h) CancelIoEx(h, (LPOVERLAPPED)&w->iosb);
    dng_drop_tx(&w->c);
}
#elif defined(__linux__)
static void dng_slot_wake(dng_chan** c) {
    if (!*c) return;
    dng_net_ready(c);
    dng_nwaiters--;
}
static void dng_slot_arm(int fd, dng_slot* sl) { /* (re)arm what is still pending; ONESHOT disarms the whole fd after a hit */
    struct epoll_event e;
    memset(&e, 0, sizeof e);
    e.events = EPOLLONESHOT | (sl->r ? EPOLLIN : 0) | (sl->w ? EPOLLOUT : 0);
    e.data.fd = fd;
    if (epoll_ctl(dng_epfd, EPOLL_CTL_MOD, fd, &e) != 0) epoll_ctl(dng_epfd, EPOLL_CTL_ADD, fd, &e);
    sl->armed = true;
}
static bool dng_epoll_up(void) {
    if (dng_epfd < 0) dng_epfd = epoll_create1(EPOLL_CLOEXEC);
    return dng_epfd >= 0;
}
static void dng_wk_net_init(void) {
    struct epoll_event e;
    memset(&e, 0, sizeof e);
    e.events = EPOLLIN;
    e.data.fd = -1;
    if (!dng_epoll_up() || epoll_ctl(dng_epfd, EPOLL_CTL_ADD, dng_wk[0], &e) != 0)
        dng_panic_cstr("không đăng ký được pipe đánh thức với epoll");
}
static bool dng_wk_net_post(void) { return false; }
static void dng_net_poll(int64_t wait_ms) {
    struct epoll_event evs[256];
    int t = wait_ms < 0 ? -1 : (wait_ms > 0x7fffffff ? 0x7fffffff : (int)wait_ms);
    int n = epoll_wait(dng_epfd, evs, 256, t);
    if (n <= 0) return; /* timeout, EINTR or error: the loop turns again */
    for (int i = 0; i < n; i++) { /* any event (even error/hangup) lets the task retry its call */
        int fd = evs[i].data.fd;
        if (fd < 0) { dng_wk_drain(); continue; }
        if (fd >= dng_capslots) continue;
        dng_slot* sl = &dng_slots[fd];
        sl->armed = false;
        uint32_t ev = evs[i].events, bad = EPOLLERR | EPOLLHUP;
        if (ev & (EPOLLIN | bad)) dng_slot_wake(&sl->r);
        if (ev & (EPOLLOUT | bad)) dng_slot_wake(&sl->w);
        if (sl->r || sl->w) dng_slot_arm(fd, sl);
    }
}
static dng_chan* dng_net_arm(int64_t fd, int64_t ev, void** wait) {
    *wait = NULL;
    dng_chan* c = dng_chan_new(8, NULL);
    dng_chan* tx = c;
    if (fd < 0 || fd > 0x3fffffff) { dng_net_ready(&tx); return c; }
    if (!dng_epoll_up()) { dng_net_ready(&tx); return c; }
    if (fd >= dng_capslots) {
        int64_t cap = dng_capslots ? dng_capslots : 64;
        while (cap <= fd) cap *= 2;
        dng_slots = (dng_slot*)realloc(dng_slots, (size_t)cap * sizeof(dng_slot)); /* process-lifetime state */
        if (!dng_slots) dng_panic_oom();
        memset(dng_slots + dng_capslots, 0, (size_t)(cap - dng_capslots) * sizeof(dng_slot));
        dng_capslots = cap;
    }
    dng_slot* sl = &dng_slots[fd];
    dng_chan** mine = ev ? &sl->w : &sl->r;
    dng_slot_wake(mine); /* a previous waiter in this direction retries */
    *mine = tx;
    dng_nwaiters++;
    dng_slot_arm((int)fd, sl);
    return c;
}
static void dng_net_expire(dng_timer* t) {
    dng_slot* sl = &dng_slots[t->fd];
    dng_drop_tx(sl->r == t->c ? &sl->r : &sl->w);
    dng_nwaiters--;
}
#else
static struct pollfd* dng_pfds;
static int64_t dng_cappfds;
static void dng_wk_net_init(void) {}
static bool dng_wk_net_post(void) { return false; }
static void dng_net_poll(int64_t wait_ms) {
    if (dng_cappfds < dng_nwaiters + 1) {
        dng_cappfds = (dng_nwaiters + 1) * 2;
        dng_pfds = (struct pollfd*)realloc(dng_pfds, (size_t)dng_cappfds * sizeof(struct pollfd)); /* process-lifetime state */
        if (!dng_pfds) dng_panic_oom();
    }
    for (int64_t i = 0; i < dng_nwaiters; i++) {
        dng_pfds[i].fd = (dng_sock)dng_waiters[i].fd;
        dng_pfds[i].events = dng_waiters[i].ev ? POLLOUT : POLLIN;
        dng_pfds[i].revents = 0;
    }
    int t = wait_ms < 0 ? -1 : (wait_ms > 0x7fffffff ? 0x7fffffff : (int)wait_ms);
    dng_pfds[dng_nwaiters].fd = dng_wk[0];
    dng_pfds[dng_nwaiters].events = POLLIN;
    dng_pfds[dng_nwaiters].revents = 0;
    if (poll(dng_pfds, (nfds_t)dng_nwaiters + 1, t) <= 0) return; /* timeout, EINTR or error: the loop turns again */
    if (dng_pfds[dng_nwaiters].revents) dng_wk_drain();
    int64_t k = 0; /* wake in registration order; any event (even error/hangup) lets the task retry its call */
    for (int64_t i = 0; i < dng_nwaiters; i++) {
        if (dng_pfds[i].revents) {
            dng_net_ready(&dng_waiters[i].c);
        } else dng_waiters[k++] = dng_waiters[i];
    }
    dng_nwaiters = k;
}
static dng_chan* dng_net_arm(int64_t fd, int64_t ev, void** wait) {
    *wait = NULL;
    dng_chan* c = dng_chan_new(8, NULL);
    dng_chan* tx = c;
    if (fd < 0) { dng_net_ready(&tx); return c; }
    if (dng_nwaiters == dng_capwaiters) {
        dng_capwaiters = dng_capwaiters ? dng_capwaiters * 2 : 64;
        dng_waiters = (dng_waiter*)realloc(dng_waiters, (size_t)dng_capwaiters * sizeof(dng_waiter)); /* process-lifetime state */
        if (!dng_waiters) dng_panic_oom();
    }
    dng_waiter w = { fd, ev ? 1 : 0, tx };
    dng_waiters[dng_nwaiters++] = w;
    return c;
}
static void dng_net_expire(dng_timer* t) {
    int64_t k = 0;
    for (int64_t i = 0; i < dng_nwaiters; i++) {
        if (dng_waiters[i].c == t->c) dng_drop_tx(&dng_waiters[i].c);
        else dng_waiters[k++] = dng_waiters[i];
    }
    dng_nwaiters = k;
}
#endif
static int64_t dng_net_deadline(int64_t ms) { return dng_deadline(dng_now_ms(), ms); }
static dng_chan* dng_net_limit(dng_chan* c, int64_t fd, void* wait, int64_t at) {
    if (at != INT64_MAX && !dng_chan_has(c)) {
        dng_timer t = { at, 0, dng_clone_tx(&c), fd, wait };
        dng_timer_add(t);
    }
    return c;
}
/* Future: 0 = `fd` is readable (ev 0) / writable (ev 1), 1 = the clock passed `at` (dng_net_deadline; INT64_MAX = never) */
static dng_chan* dng_net_wait(int64_t fd, int64_t ev, int64_t at) {
    void* wait;
    dng_chan* c = dng_net_arm(fd, ev, &wait);
    return dng_net_limit(c, fd, wait, at);
}
static dng_chan* dng_net_resolve_wait(int64_t id, int64_t at) {
    dng_dns* d = dng_dns_get(id);
#ifdef _WIN32
    if (d && d->w && DNG_ATOMIC_ADD(&d->done, 0) == 0 && !d->w->c) {
        dng_chan* c = dng_chan_new(8, NULL);
        d->w->c = c;
        return dng_net_limit(c, 0, d->w, at);
    }
    return dng_net_wait(-1, 0, at);
#else
    return dng_net_wait(d ? d->rfd : -1, 0, at);
#endif
}
static void dng_net_resolve_free(int64_t id) {
    dng_dns* d = dng_dns_get(id);
    if (!d) return;
    dng_dns_tab[id] = NULL;
#ifndef _WIN32
    if (d->rfd >= 0) dng_net_close(d->rfd);
#endif
    dng_dns_release(d);
}
static int64_t dng_net_open(dng_str addr, int type, int64_t* fd, dng_str* msg) {
    dng_exec_only();
    dng_net_init();
    dng_dns* d;
    int64_t rc = dng_dns_parse(addr, &d, msg);
    if (rc) return rc;
    if (dng_dns_query(d, type, AI_PASSIVE) != 0) { dng_dns_release(d); dng_net_text(msg, "không phân giải được địa chỉ"); return 5; }
    dng_sock s = DNG_BADSOCK;
    int err = 0;
    for (struct addrinfo* p = d->res; p; p = p->ai_next) {
        s = socket(p->ai_family, p->ai_socktype, p->ai_protocol);
        if (s == DNG_BADSOCK) { err = dng_net_errno(); continue; }
#ifndef _WIN32
        int one = 1;
        if (type == SOCK_STREAM) setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
#endif
        if (bind(s, p->ai_addr, (int)p->ai_addrlen) == 0 && (type == SOCK_DGRAM || listen(s, SOMAXCONN) == 0)) break;
        err = dng_net_errno();
        dng_sock_close(s);
        s = DNG_BADSOCK;
    }
    dng_dns_release(d);
    if (s == DNG_BADSOCK) return dng_net_fail(err, msg);
    int pe = dng_net_prep(s);
    if (pe) { dng_sock_close(s); return dng_net_fail(pe, msg); }
    *fd = (int64_t)s;
    return 0;
}
static int64_t dng_net_listen(dng_str addr, int64_t* fd, dng_str* msg) { return dng_net_open(addr, SOCK_STREAM, fd, msg); }
static void dng_net_addr_text(const struct sockaddr_storage* ss, socklen_t n, dng_str* out) {
    char h[256], sv[32];
    if (getnameinfo((const struct sockaddr*)ss, n, h, sizeof h, sv, sizeof sv, NI_NUMERICHOST | NI_NUMERICSERV) != 0) return;
    char b[320];
    snprintf(b, sizeof b, ss->ss_family == AF_INET6 ? "[%s]:%s" : "%s:%s", h, sv);
    dng_net_text(out, b);
}
static void dng_net_local_addr(int64_t fd, dng_str* out) {
    struct sockaddr_storage ss;
    socklen_t n = (socklen_t)sizeof ss;
    if (getsockname((dng_sock)fd, (struct sockaddr*)&ss, &n) == 0) dng_net_addr_text(&ss, n, out);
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
/* Starts a connect to the next address of lookup `id`: 0 connected, 10 in progress, 12 no address left, else error code */
static int64_t dng_net_connect(int64_t id, int64_t* fd, dng_str* msg) {
    dng_dns* d = dng_dns_get(id);
    if (!d || DNG_ATOMIC_ADD(&d->done, 0) == 0) return 12;
    struct addrinfo* p = d->cur;
    if (!p) return 12;
    d->cur = p->ai_next;
    dng_sock s = socket(p->ai_family, p->ai_socktype, p->ai_protocol);
    if (s == DNG_BADSOCK) return dng_net_fail(dng_net_errno(), msg);
    int e = dng_net_prep(s);
    if (!e) {
        dng_net_nodelay(s);
        if (connect(s, p->ai_addr, (int)p->ai_addrlen) == 0) { *fd = (int64_t)s; return 0; }
        e = dng_net_errno();
        if (dng_net_again(e)) { *fd = (int64_t)s; return 10; }
    }
    dng_sock_close(s);
    return dng_net_fail(e, msg);
}
static int64_t dng_net_connect_done(int64_t fd, dng_str* msg) {
    int e = 0;
    socklen_t n = (socklen_t)sizeof e;
    if (getsockopt((dng_sock)fd, SOL_SOCKET, SO_ERROR, (char*)&e, &n) != 0) e = dng_net_errno();
    return e == 0 ? 0 : dng_net_fail(e, msg);
}
typedef struct { int64_t fd; int n; char b[4]; } dng_utf8_part;
static dng_utf8_part* dng_parts;
static int64_t dng_nparts, dng_capparts;
static int dng_part_take(int64_t fd, char* out) {
    for (int64_t i = 0; i < dng_nparts; i++)
        if (dng_parts[i].fd == fd) {
            int n = dng_parts[i].n;
            memcpy(out, dng_parts[i].b, (size_t)n);
            dng_parts[i] = dng_parts[--dng_nparts];
            return n;
        }
    return 0;
}
static void dng_part_put(int64_t fd, const char* b, int n) {
    if (dng_nparts == dng_capparts) {
        dng_capparts = dng_capparts ? dng_capparts * 2 : 16;
        dng_parts = (dng_utf8_part*)realloc(dng_parts, (size_t)dng_capparts * sizeof *dng_parts);
        if (!dng_parts) dng_panic_oom();
    }
    dng_utf8_part* p = &dng_parts[dng_nparts++];
    p->fd = fd;
    p->n = n;
    memcpy(p->b, b, (size_t)n);
}
static int64_t dng_utf8_cut(const char* b, int64_t n) {
    for (int64_t j = 1; j <= 3 && j <= n; j++) {
        unsigned char c = (unsigned char)b[n - j];
        if ((c & 0xC0) == 0x80) continue;
        int need = c >= 0xF0 ? 4 : c >= 0xE0 ? 3 : c >= 0xC0 ? 2 : 1;
        return need > j ? n - j : n;
    }
    return n;
}
static int64_t dng_net_read(int64_t fd, int64_t max, dng_str* out, dng_str* msg) {
    char buf[65536];
    if (max < 1) max = 1;
    if (max > (int64_t)sizeof buf) max = (int64_t)sizeof buf;
    int held = dng_part_take(fd, buf);
    int64_t room = max > held ? max - held : 1;
    int64_t n = (int64_t)recv((dng_sock)fd, buf + held, (int)room, 0);
    if (n < 0) {
        int e = dng_net_errno();
        if (held) dng_part_put(fd, buf, held);
        return dng_net_again(e) ? 10 : dng_net_fail(e, msg);
    }
    int64_t k = held + n;
    if (n > 0 && max >= 4) {
        k = dng_utf8_cut(buf, held + n);
        if (k < held + n) dng_part_put(fd, buf + k, (int)(held + n - k));
        if (k == 0) return 10;
    }
    dng_sb sb = { NULL, 0, 0 };
    dng_sb_lit(&sb, buf, k);
    dng_set_owned_str(out, dng_proc_text(&sb)); /* bad UTF-8 -> U+FFFD, like std.process output */
    return 0;
}
static int64_t dng_net_read_bytes(int64_t fd, int64_t max, void* out, dng_str* msg) {
    char buf[65536];
    if (max < 1) max = 1;
    if (max > (int64_t)sizeof buf) max = (int64_t)sizeof buf;
    int64_t n = dng_part_take(fd, buf);
    if (n > max) {
        dng_part_put(fd, buf + max, (int)(n - max));
        n = max;
    } else if (n == 0) {
        n = (int64_t)recv((dng_sock)fd, buf, (int)max, 0);
        if (n < 0) {
            int e = dng_net_errno();
            return dng_net_again(e) ? 10 : dng_net_fail(e, msg);
        }
    }
    dng_u8s_set(out, buf, n);
    return 0;
}
static int64_t dng_net_send(int64_t fd, const void* data, int64_t len, int64_t off, int64_t* n, dng_str* msg) {
    if (off < 0 || off > len) { dng_net_text(msg, "độ lệch ghi ngoài bộ đệm"); return 5; } /* S1: raw entry point */
    int64_t left = len - off;
    if (left > 1 << 20) left = 1 << 20;
    int64_t w = (int64_t)send((dng_sock)fd, (const char*)data + off, (int)left, DNG_SEND_FLAGS);
    if (w < 0) {
        int e = dng_net_errno();
        return dng_net_again(e) ? 10 : dng_net_fail(e, msg);
    }
    *n = w;
    return 0;
}
static int64_t dng_net_write(int64_t fd, dng_str data, int64_t off, int64_t* n, dng_str* msg) { return dng_net_send(fd, data.ptr, data.len, off, n, msg); }
static int64_t dng_net_write_bytes(int64_t fd, void* data, int64_t off, int64_t* n, dng_str* msg) {
    const dng_u8s* l = (const dng_u8s*)data;
    return dng_net_send(fd, l->data, l->len, off, n, msg);
}
static int64_t dng_net_udp_bind(dng_str addr, int64_t* fd, dng_str* msg) { return dng_net_open(addr, SOCK_DGRAM, fd, msg); }
static int64_t dng_net_udp_recv(int64_t fd, int64_t max, void* out, dng_str* from, dng_str* msg) {
    char buf[65536];
    struct sockaddr_storage ss;
    socklen_t sn = (socklen_t)sizeof ss;
    int64_t n = (int64_t)recvfrom((dng_sock)fd, buf, sizeof buf, 0, (struct sockaddr*)&ss, &sn);
    if (n < 0) {
        int e = dng_net_errno();
#ifdef _WIN32
        if (e == WSAECONNRESET || e == WSAENETRESET) return 10;
#endif
        return dng_net_again(e) ? 10 : dng_net_fail(e, msg);
    }
    if (n > max) { dng_net_text(msg, "gói UDP lớn hơn giới hạn `max`"); return 5; }
    dng_net_addr_text(&ss, sn, from);
    dng_u8s_set(out, buf, n);
    return 0;
}
static int64_t dng_net_udp_send(int64_t fd, int64_t id, void* data, dng_str* msg) {
    const dng_u8s* l = (const dng_u8s*)data;
    dng_dns* d = dng_dns_get(id);
    if (l->len > 65507) { dng_net_text(msg, "gói UDP dài hơn 65507 byte"); return 5; }
    struct sockaddr_storage me;
    socklen_t mn = (socklen_t)sizeof me;
    if (getsockname((dng_sock)fd, (struct sockaddr*)&me, &mn) != 0) return dng_net_fail(dng_net_errno(), msg);
    if (d && DNG_ATOMIC_ADD(&d->done, 0) != 0)
        for (struct addrinfo* p = d->res; p; p = p->ai_next) {
            if (p->ai_family != (int)me.ss_family) continue;
            int64_t w = (int64_t)sendto((dng_sock)fd, l->len ? (const char*)l->data : "", (int)l->len, DNG_SEND_FLAGS, p->ai_addr, (socklen_t)p->ai_addrlen);
            if (w >= 0) return 0;
            int e = dng_net_errno();
            return dng_net_again(e) ? 10 : dng_net_fail(e, msg);
        }
    dng_net_text(msg, "không phân giải được địa chỉ");
    return 5;
}
static void dng_net_abort(int64_t fd) {
    if (fd < 0) return;
    shutdown((dng_sock)fd, 2);
#ifdef _WIN32
    CancelIoEx(dng_net_base((dng_sock)fd), NULL);
#endif
}
static void dng_net_finish(int64_t fd) {
    if (fd >= 0) shutdown((dng_sock)fd, 1);
}
static void dng_net_close(int64_t fd) {
    dng_exec_only();
    if (fd < 0) return;
    char part[4];
    dng_part_take(fd, part);
#if defined(__linux__)
    if (dng_epfd >= 0 && fd < dng_capslots) { /* tasks waiting on this fd wake up and see the error on retry */
        dng_slot* sl = &dng_slots[fd];
        epoll_ctl(dng_epfd, EPOLL_CTL_DEL, (int)fd, NULL);
        sl->armed = false;
        dng_slot_wake(&sl->r);
        dng_slot_wake(&sl->w);
    }
#elif !defined(_WIN32)
    int64_t k = 0; /* tasks waiting on this fd wake up and see the error on retry */
    for (int64_t i = 0; i < dng_nwaiters; i++) {
        if (dng_waiters[i].fd == fd) {
            dng_net_ready(&dng_waiters[i].c);
        } else dng_waiters[k++] = dng_waiters[i];
    }
    dng_nwaiters = k;
#endif
    dng_sock_close((dng_sock)fd); /* Windows: pending polls complete on their own (LOCAL_CLOSE) */
}
#endif
#endif

/* ---------------------------------------------------------------- std.net TLS client */
/* A TLS stream is a connected `std.net` socket plus a state record kept here (looked up by the fd). Same
   contract as the TCP calls: 0 ok, 10 wants the socket readable, 11 wants it writable, 6 TLS error (message in
   `msg`), 1-5 as for TCP. The Dungeon side loops and awaits `dng_net_wait`. Windows: Schannel (SSPI), TLS 1.2+,
   the certificate is validated by this code (CertGetCertificateChain + CERT_CHAIN_POLICY_SSL with the host name)
   against the OS store, or only against the given PEM CA(s) through a chain engine with an exclusive root.
   shortcut: no revocation checking (a CRL/OCSP fetch would block the event loop) and CA-issuer (AIA) downloads are
   cache-only; upgrade with an async fetch. shortcut: static musl and wasm have no TLS (dlopen is a stub there). */
#ifdef DNG_NET
#if defined(__wasm__) || (defined(__linux__) && !defined(__GLIBC__))
static int64_t dng_tls_unsupported(dng_str* msg) {
    const char* t = "TLS chưa hỗ trợ trên nền tảng này (musl tĩnh / wasm; trên Linux dùng --target linux-x64-gnu)";
    dng_set_owned_str(msg, dng_str_copy_n(t, (int64_t)strlen(t)));
    return 6;
}
static int64_t dng_tls_start(int64_t fd, dng_str name, dng_str ca, int64_t use_ca, dng_str* msg) { (void)fd; (void)name; (void)ca; (void)use_ca; return dng_tls_unsupported(msg); }
static int64_t dng_tls_config(dng_str cert, dng_str key, int64_t* id, dng_str* msg) { (void)cert; (void)key; (void)id; return dng_tls_unsupported(msg); }
static int64_t dng_tls_accept(int64_t fd, int64_t id, dng_str* msg) { (void)fd; (void)id; return dng_tls_unsupported(msg); }
static int64_t dng_tls_handshake(int64_t fd, dng_str* msg) { (void)fd; return dng_tls_unsupported(msg); }
static int64_t dng_tls_read_bytes(int64_t fd, int64_t max, void* o, dng_str* msg) { (void)fd; (void)max; (void)o; return dng_tls_unsupported(msg); }
static int64_t dng_tls_write_bytes(int64_t fd, void* d, int64_t off, int64_t* n, dng_str* msg) { (void)fd; (void)d; (void)off; (void)n; return dng_tls_unsupported(msg); }
static int64_t dng_tls_read(int64_t fd, int64_t max, dng_str* o, dng_str* msg) { (void)fd; (void)max; (void)o; return dng_tls_unsupported(msg); }
static int64_t dng_tls_write(int64_t fd, dng_str d, int64_t off, int64_t* n, dng_str* msg) { (void)fd; (void)d; (void)off; (void)n; return dng_tls_unsupported(msg); }
static int64_t dng_tls_flush(int64_t fd, dng_str* msg) { (void)fd; return dng_tls_unsupported(msg); }
static void dng_tls_close(int64_t fd) { dng_net_close(fd); }
#elif !defined(_WIN32)
/* POSIX with a dynamic libc (glibc, macOS, BSD): OpenSSL/LibreSSL 1.1+ opened with dlopen at run time, so building
   needs no OpenSSL headers or libraries and a program that never calls `tls_connect` never needs libssl. The
   certificate chain and the host name are verified by OpenSSL during the handshake (SSL_VERIFY_PEER + SSL_set1_host)
   against the system trust store, or only against the given PEM CA(s). TLS 1.2+. The socket is the non-blocking
   `std.net` one, so WANT_READ / WANT_WRITE map straight to 10 / 11.
   shortcut: no revocation checking; an IP-literal host name is matched as a DNS name (use a name); a close without
   close_notify reads as a clean end of stream (same as Windows). Not available on static musl (dlopen is a stub
   there): build with `--target linux-x64-gnu`. Only tested with glibc/OpenSSL 3; macOS is untested. */
#include <dlfcn.h>
typedef struct {
    void* (*client_method)(void); void* (*ctx_new)(void*); void (*ctx_free)(void*); long (*ctx_ctrl)(void*, int, long, void*);
    int (*ctx_default_paths)(void*); void* (*ctx_store)(void*); void* (*ssl_new)(void*); void (*ssl_free)(void*);
    int (*set_fd)(void*, int); long (*ssl_ctrl)(void*, int, long, void*); int (*set1_host)(void*, const char*);
    void (*set_verify)(void*, int, void*); int (*connect)(void*); int (*read)(void*, void*, int); int (*write)(void*, const void*, int);
    int (*shutdown)(void*); int (*get_error)(const void*, int); long (*verify_result)(const void*);
    unsigned long (*err_get)(void); void (*err_str)(unsigned long, char*, size_t); void (*err_clear)(void);
    void* (*bio_mem)(const void*, int); int (*bio_free)(void*); void* (*pem_x509)(void*, void*, void*, void*);
    int (*store_add)(void*, void*); void (*x509_free)(void*); const char* (*verify_str)(long);
    void* (*server_method)(void); int (*use_cert)(void*, void*); int (*use_key)(void*, void*); int (*check_key)(const void*); int (*accept)(void*);
    void* (*pem_key)(void*, void*, int (*)(char*, int, int, void*), void*); void (*key_free)(void*);
} dng_tls_api;
static dng_tls_api dng_tlsa;
static int dng_tls_loaded; /* 0 not tried, 1 ready, -1 no usable libssl */
static void* dng_tls_open(const char* const* names) {
    for (; *names; names++) { void* h = dlopen(*names, RTLD_NOW | RTLD_LOCAL); if (h) return h; }
    return NULL;
}
static int dng_tls_load(void) {
    if (dng_tls_loaded) return dng_tls_loaded > 0;
    static const char* const ssl_names[] = { "libssl.so.3", "libssl.so.1.1", "libssl.3.dylib", "/opt/homebrew/lib/libssl.3.dylib",
        "/usr/local/opt/openssl@3/lib/libssl.3.dylib", "libssl.so", NULL };
    static const char* const cr_names[] = { "libcrypto.so.3", "libcrypto.so.1.1", "libcrypto.3.dylib", "/opt/homebrew/lib/libcrypto.3.dylib",
        "/usr/local/opt/openssl@3/lib/libcrypto.3.dylib", "libcrypto.so", NULL };
    void* s = dng_tls_open(ssl_names);
    void* c = dng_tls_open(cr_names);
    dng_tls_loaded = -1;
    if (!s || !c) return 0;
    dng_tls_api* a = &dng_tlsa;
#define DNG_SYM(h, f, name) if (!(*(void**)&a->f = dlsym(h, name))) return 0
    DNG_SYM(s, client_method, "TLS_client_method"); DNG_SYM(s, ctx_new, "SSL_CTX_new"); DNG_SYM(s, ctx_free, "SSL_CTX_free");
    DNG_SYM(s, ctx_ctrl, "SSL_CTX_ctrl"); DNG_SYM(s, ctx_default_paths, "SSL_CTX_set_default_verify_paths");
    DNG_SYM(s, ctx_store, "SSL_CTX_get_cert_store"); DNG_SYM(s, ssl_new, "SSL_new"); DNG_SYM(s, ssl_free, "SSL_free");
    DNG_SYM(s, set_fd, "SSL_set_fd"); DNG_SYM(s, ssl_ctrl, "SSL_ctrl"); DNG_SYM(s, set1_host, "SSL_set1_host");
    DNG_SYM(s, set_verify, "SSL_set_verify"); DNG_SYM(s, connect, "SSL_connect"); DNG_SYM(s, read, "SSL_read");
    DNG_SYM(s, write, "SSL_write"); DNG_SYM(s, shutdown, "SSL_shutdown"); DNG_SYM(s, get_error, "SSL_get_error");
    DNG_SYM(s, verify_result, "SSL_get_verify_result");
    DNG_SYM(s, server_method, "TLS_server_method"); DNG_SYM(s, use_cert, "SSL_CTX_use_certificate"); DNG_SYM(s, use_key, "SSL_CTX_use_PrivateKey");
    DNG_SYM(s, check_key, "SSL_CTX_check_private_key"); DNG_SYM(s, accept, "SSL_accept");
    DNG_SYM(c, pem_key, "PEM_read_bio_PrivateKey"); DNG_SYM(c, key_free, "EVP_PKEY_free");
    DNG_SYM(c, err_get, "ERR_get_error"); DNG_SYM(c, err_str, "ERR_error_string_n"); DNG_SYM(c, err_clear, "ERR_clear_error");
    DNG_SYM(c, bio_mem, "BIO_new_mem_buf"); DNG_SYM(c, bio_free, "BIO_free"); DNG_SYM(c, pem_x509, "PEM_read_bio_X509");
    DNG_SYM(c, store_add, "X509_STORE_add_cert"); DNG_SYM(c, x509_free, "X509_free"); DNG_SYM(c, verify_str, "X509_verify_cert_error_string");
#undef DNG_SYM
    dng_tls_loaded = 1;
    return 1;
}
typedef struct { int64_t fd; void *ctx, *ssl; int hs, eof, server; unsigned char* pl; size_t pl_len, pl_off, pl_cap; } dng_tls;
static dng_tls** dng_tls_tab; /* shortcut: linear lookup by fd, like the Windows side; use a map beyond hundreds of streams */
static size_t dng_tls_ntab;
static int64_t dng_tls_msg(dng_str* msg, const char* t) {
    dng_set_owned_str(msg, dng_str_copy_n(t, (int64_t)strlen(t)));
    return 6;
}
static dng_tls* dng_tls_find(int64_t fd) {
    for (size_t i = 0; i < dng_tls_ntab; i++) if (dng_tls_tab[i]->fd == fd) return dng_tls_tab[i];
    return NULL;
}
static void dng_tls_add(dng_tls* t) {
    dng_tls_tab = (dng_tls**)realloc(dng_tls_tab, (dng_tls_ntab + 1) * sizeof *dng_tls_tab);
    if (!dng_tls_tab) dng_panic_oom();
    dng_tls_tab[dng_tls_ntab++] = t;
}
static void dng_tls_free(dng_tls* t) {
    if (t->ssl) dng_tlsa.ssl_free(t->ssl);
    if (t->ctx) dng_tlsa.ctx_free(t->ctx);
    free(t->pl);
    free(t);
}
/* OpenSSL's verdict for a failed call -> 10/11 (retry when the socket is ready), 3 (end of stream), 6 (error) */
static int64_t dng_tls_status(dng_tls* t, int rc, dng_str* msg) {
    int e = dng_tlsa.get_error(t->ssl, rc);
    if (e == 2) return 10;
    if (e == 3) return 11;
    if (e == 6) return 3; /* ZERO_RETURN: close_notify */
    unsigned long q = dng_tlsa.err_get();
    if (e == 5 && q == 0 && rc == 0) return 3; /* SYSCALL, no error queued: the peer closed without close_notify */
    char b[320], d[200];
    d[0] = 0;
    if (q) dng_tlsa.err_str(q, d, sizeof d);
    else snprintf(d, sizeof d, "mã %d, errno %d", e, errno);
    long v = dng_tlsa.verify_result(t->ssl);
    if (v) snprintf(b, sizeof b, "%s (%s)", d, dng_tlsa.verify_str(v));
    else snprintf(b, sizeof b, "%s", d);
    return dng_tls_msg(msg, b);
}
static int64_t dng_tls_start(int64_t fd, dng_str name, dng_str ca, int64_t use_ca, dng_str* msg) {
    if (!dng_tls_load()) return dng_tls_msg(msg, "không nạp được OpenSSL (cần libssl/libcrypto 1.1+; trên Linux musl tĩnh dùng --target linux-x64-gnu)");
    if (name.len == 0 || name.len > 253 || memchr(name.ptr, 0, (size_t)name.len)) return dng_tls_msg(msg, "tên máy chủ TLS không hợp lệ");
    if (use_ca && (ca.len <= 0 || ca.len > 0x7fffffff)) return dng_tls_msg(msg, "không đọc được chứng chỉ CA (PEM)");
    char nm[254];
    memcpy(nm, name.ptr, (size_t)name.len);
    nm[name.len] = 0;
    signal(SIGPIPE, SIG_IGN); /* SSL_write on a closed peer must fail with an error, not kill the process */
    dng_tls* t = (dng_tls*)calloc(1, sizeof *t);
    if (!t) dng_panic_oom();
    t->fd = fd;
    t->hs = 1;
    dng_tlsa.err_clear();
    t->ctx = dng_tlsa.ctx_new(dng_tlsa.client_method());
    if (!t->ctx) { dng_tls_free(t); return dng_tls_msg(msg, "SSL_CTX_new thất bại"); }
    dng_tlsa.ctx_ctrl(t->ctx, 123, 0x0303, NULL); /* SSL_CTRL_SET_MIN_PROTO_VERSION: TLS 1.2 */
    dng_tlsa.ctx_ctrl(t->ctx, 33, 3, NULL);       /* SSL_CTRL_MODE: partial writes, moving write buffer */
    if (use_ca) {
        void* bio = dng_tlsa.bio_mem(ca.ptr, (int)ca.len);
        int count = 0;
        void* x;
        while (bio && (x = dng_tlsa.pem_x509(bio, NULL, NULL, NULL)) != NULL) {
            if (dng_tlsa.store_add(dng_tlsa.ctx_store(t->ctx), x) == 1) count++;
            dng_tlsa.x509_free(x);
        }
        if (bio) dng_tlsa.bio_free(bio);
        dng_tlsa.err_clear(); /* the loop ends on the "no start line" error at the end of the PEM text */
        if (count == 0) { dng_tls_free(t); return dng_tls_msg(msg, "không đọc được chứng chỉ CA (PEM)"); }
    } else if (dng_tlsa.ctx_default_paths(t->ctx) != 1) {
        dng_tls_free(t);
        return dng_tls_msg(msg, "không nạp được kho chứng chỉ gốc của hệ thống");
    }
    t->ssl = dng_tlsa.ssl_new(t->ctx);
    if (!t->ssl) { dng_tls_free(t); return dng_tls_msg(msg, "SSL_new thất bại"); }
    dng_tlsa.set_verify(t->ssl, 1, NULL); /* SSL_VERIFY_PEER */
    dng_tlsa.set1_host(t->ssl, nm);
    dng_tlsa.ssl_ctrl(t->ssl, 55, 0, nm); /* SSL_CTRL_SET_TLSEXT_HOSTNAME: SNI */
    if (dng_tlsa.set_fd(t->ssl, (int)fd) != 1) { dng_tls_free(t); return dng_tls_msg(msg, "SSL_set_fd thất bại"); }
    dng_tls_add(t);
    return 0;
}
static void** dng_tls_cfgs;
static int64_t dng_tls_ncfg;
static int dng_tls_no_password(char* b, int n, int w, void* u) { (void)b; (void)n; (void)w; (void)u; return 0; }
static int64_t dng_tls_config(dng_str cert, dng_str key, int64_t* id, dng_str* msg) {
    dng_exec_only();
    if (!dng_tls_load()) return dng_tls_msg(msg, "không nạp được OpenSSL (cần libssl/libcrypto 1.1+; trên Linux musl tĩnh dùng --target linux-x64-gnu)");
    if (cert.len <= 0 || cert.len > 0x7fffffff) return dng_tls_msg(msg, "không đọc được chứng chỉ máy chủ (PEM)");
    if (key.len <= 0 || key.len > 0x7fffffff) return dng_tls_msg(msg, "không đọc được khóa riêng (PEM, không mật khẩu)");
    signal(SIGPIPE, SIG_IGN);
    dng_tlsa.err_clear();
    void* ctx = dng_tlsa.ctx_new(dng_tlsa.server_method());
    if (!ctx) return dng_tls_msg(msg, "SSL_CTX_new thất bại");
    dng_tlsa.ctx_ctrl(ctx, 123, 0x0303, NULL); /* SSL_CTRL_SET_MIN_PROTO_VERSION: TLS 1.2 */
    dng_tlsa.ctx_ctrl(ctx, 33, 3, NULL);       /* SSL_CTRL_MODE: partial writes, moving write buffer */
    void* bio = dng_tlsa.bio_mem(cert.ptr, (int)cert.len);
    int count = 0;
    bool ok = true;
    void* x;
    while (bio && ok && (x = dng_tlsa.pem_x509(bio, NULL, NULL, NULL)) != NULL) {
        if (count++ == 0) {
            ok = dng_tlsa.use_cert(ctx, x) == 1;
            dng_tlsa.x509_free(x);
        } else if (dng_tlsa.ctx_ctrl(ctx, 14, 0, x) != 1) { /* SSL_CTRL_EXTRA_CHAIN_CERT takes ownership */
            ok = false;
            dng_tlsa.x509_free(x);
        }
    }
    if (bio) dng_tlsa.bio_free(bio);
    const char* why = count == 0 || !ok ? "không đọc được chứng chỉ máy chủ (PEM)" : NULL;
    if (!why) {
        bio = dng_tlsa.bio_mem(key.ptr, (int)key.len);
        void* k = bio ? dng_tlsa.pem_key(bio, NULL, dng_tls_no_password, NULL) : NULL;
        if (bio) dng_tlsa.bio_free(bio);
        if (!k) why = "không đọc được khóa riêng (PEM, không mật khẩu)";
        else {
            if (dng_tlsa.use_key(ctx, k) != 1 || dng_tlsa.check_key(ctx) != 1) why = "khóa riêng không khớp chứng chỉ";
            dng_tlsa.key_free(k);
        }
    }
    dng_tlsa.err_clear();
    if (why) { dng_tlsa.ctx_free(ctx); return dng_tls_msg(msg, why); }
    dng_tls_cfgs = (void**)realloc(dng_tls_cfgs, (size_t)(dng_tls_ncfg + 1) * sizeof *dng_tls_cfgs);
    if (!dng_tls_cfgs) dng_panic_oom();
    dng_tls_cfgs[dng_tls_ncfg] = ctx;
    *id = dng_tls_ncfg++;
    return 0;
}
static int64_t dng_tls_accept(int64_t fd, int64_t id, dng_str* msg) {
    if (id < 0 || id >= dng_tls_ncfg) return dng_tls_msg(msg, "cấu hình TLS không hợp lệ");
    if (dng_tls_find(fd)) return dng_tls_msg(msg, "kết nối này đã dùng TLS");
    dng_tls* t = (dng_tls*)calloc(1, sizeof *t);
    if (!t) dng_panic_oom();
    t->fd = fd;
    t->hs = t->server = 1;
    dng_tlsa.err_clear();
    t->ssl = dng_tlsa.ssl_new(dng_tls_cfgs[id]);
    if (!t->ssl || dng_tlsa.set_fd(t->ssl, (int)fd) != 1) { dng_tls_free(t); return dng_tls_msg(msg, "SSL_new thất bại"); }
    dng_tls_add(t);
    return 0;
}
static int64_t dng_tls_handshake(int64_t fd, dng_str* msg) {
    dng_tls* t = dng_tls_find(fd);
    if (!t) return dng_tls_msg(msg, "luồng TLS chưa khởi tạo");
    if (!t->hs) return 0;
    dng_tlsa.err_clear();
    int rc = t->server ? dng_tlsa.accept(t->ssl) : dng_tlsa.connect(t->ssl);
    if (rc == 1) { t->hs = 0; return 0; }
    int64_t r = dng_tls_status(t, rc, msg);
    return r == 3 ? dng_tls_msg(msg, "bên kia đóng kết nối trong lúc bắt tay TLS") : r;
}
static int64_t dng_tls_take(int64_t fd, int64_t max, dng_str* out, void* bytes, dng_str* msg) {
    dng_tls* t = dng_tls_find(fd);
    if (!t) return dng_tls_msg(msg, "luồng TLS đã đóng");
    if (max < 1) max = 1;
    if (max > 65536) max = 65536;
    for (;;) {
        if (t->hs) {
            int64_t r = dng_tls_handshake(fd, msg);
            if (r) return r;
        }
        size_t avail = t->pl_len - t->pl_off;
        if (avail > 0 || t->eof) {
            size_t n = avail < (size_t)max ? avail : (size_t)max, k = n;
            const unsigned char* p = t->pl + t->pl_off;
            for (size_t j = 1; !bytes && j <= 3 && j <= n; j++) { /* whole characters only (see dng_net_read) */
                unsigned char b = p[n - j];
                if ((b & 0xC0) == 0x80) continue;
                size_t need = b >= 0xF0 ? 4 : b >= 0xE0 ? 3 : b >= 0xC0 ? 2 : 1;
                if (need > j) k = n - j;
                break;
            }
            if (k == 0 && n > 0) {
                if (n < (size_t)max && !t->eof) goto more; /* only a character's first bytes: wait for the rest */
                k = n;
            }
            if (bytes) dng_u8s_set(bytes, (const char*)p, (int64_t)k);
            else {
                dng_sb sb = { NULL, 0, 0 };
                dng_sb_lit(&sb, (const char*)p, (int64_t)k);
                dng_set_owned_str(out, dng_proc_text(&sb));
            }
            t->pl_off += k;
            if (t->pl_off == t->pl_len) t->pl_off = t->pl_len = 0;
            return 0;
        }
    more:
        if (t->pl_cap - t->pl_len < (size_t)max) {
            t->pl_cap = t->pl_len + (size_t)max;
            t->pl = (unsigned char*)realloc(t->pl, t->pl_cap);
            if (!t->pl) dng_panic_oom();
        }
        dng_tlsa.err_clear();
        int n = dng_tlsa.read(t->ssl, t->pl + t->pl_len, (int)max);
        if (n > 0) { t->pl_len += (size_t)n; continue; }
        int64_t r = dng_tls_status(t, n, msg);
        if (r == 3) { t->eof = 1; continue; }
        return r;
    }
}
static int64_t dng_tls_put(int64_t fd, const char* data, int64_t len, int64_t off, int64_t* n, dng_str* msg) {
    if (off < 0 || off > len) return dng_tls_msg(msg, "độ lệch ghi ngoài bộ đệm");
    dng_tls* t = dng_tls_find(fd);
    if (!t) return dng_tls_msg(msg, "luồng TLS đã đóng");
    if (t->hs) {
        int64_t r = dng_tls_handshake(fd, msg);
        if (r) return r;
    }
    int64_t chunk = len - off;
    if (chunk > 16384) chunk = 16384; /* one record; a retry after 10/11 passes the same length, as SSL_write requires */
    if (chunk == 0) { *n = 0; return 0; }
    dng_tlsa.err_clear();
    int rc = dng_tlsa.write(t->ssl, data + off, (int)chunk);
    if (rc > 0) { *n = rc; return 0; }
    int64_t r = dng_tls_status(t, rc, msg);
    return r == 3 ? dng_tls_msg(msg, "kết nối TLS đã đóng") : r;
}
static int64_t dng_tls_flush(int64_t fd, dng_str* msg) {
    if (!dng_tls_find(fd)) return dng_tls_msg(msg, "luồng TLS đã đóng");
    return 0; /* OpenSSL keeps no queue of its own beyond the retried SSL_write */
}
static void dng_tls_close(int64_t fd) {
    dng_exec_only();
    dng_tls* t = dng_tls_find(fd);
    if (t) {
        if (!t->hs) { dng_tlsa.err_clear(); dng_tlsa.shutdown(t->ssl); } /* best-effort close_notify, never blocks */
        for (size_t i = 0; i < dng_tls_ntab; i++)
            if (dng_tls_tab[i] == t) { dng_tls_tab[i] = dng_tls_tab[--dng_tls_ntab]; break; }
        dng_tls_free(t);
    }
    dng_net_close(fd);
}
#else
/* SCH_CREDENTIALS (Windows 10 1809+, selects TLS 1.3) is hidden behind an NTDDI check in mingw's schannel.h: own copies */
typedef struct { DWORD cAlpnIds; void* rgstrAlpnIds; DWORD grbitDisabledProtocols; DWORD cDisabledCrypto; void* pDisabledCrypto; DWORD dwFlags; } dng_tls_params;
typedef struct { DWORD dwVersion; DWORD dwCredFormat; DWORD cCreds; PCCERT_CONTEXT* paCred; HCERTSTORE hRootStore; DWORD cMappers; void** aphMappers; DWORD dwSessionLifespan; DWORD dwFlags; DWORD cTlsParameters; dng_tls_params* pTlsParameters; } dng_sch_credentials;
#ifndef SP_PROT_TLS1_3_CLIENT
#define SP_PROT_TLS1_3_CLIENT 0x00002000
#endif
#ifndef SCH_USE_STRONG_CRYPTO
#define SCH_USE_STRONG_CRYPTO 0x00400000
#endif
typedef struct {
    int64_t fd;
    CredHandle cred;
    CtxtHandle ctx;
    int has_cred, has_ctx;
    int hs, first, verified, eof, need_in, cred_retry, server;
    WCHAR* name;
    HCERTSTORE ca; /* NULL = the OS trust store */
    SecPkgContext_StreamSizes sz;
    unsigned char *in, *out, *pl; /* ciphertext received / ciphertext to send / plaintext not yet read */
    size_t in_len, in_cap, out_len, out_off, out_cap, pl_len, pl_off, pl_cap;
} dng_tls;
static dng_tls** dng_tls_tab; /* shortcut: linear lookup by fd; fine for the few TLS streams of one process, use a map beyond hundreds */
static size_t dng_tls_ntab;
/* secur32 / crypt32 are loaded on the first TLS use (LoadLibraryEx from System32 only), not linked: the C
   program has no dead-code elimination, so a link-time dependency would burden every `std.net` program. The
   header prototypes stay; each call below goes through a pointer of the same name prefixed `dng_f_`. */
#define DNG_TLS_FNS(X)     X(secur32, AcquireCredentialsHandleW) X(secur32, FreeCredentialsHandle) X(secur32, InitializeSecurityContextW)     X(secur32, DeleteSecurityContext) X(secur32, EncryptMessage) X(secur32, DecryptMessage)     X(secur32, QueryContextAttributesW) X(secur32, ApplyControlToken) X(secur32, FreeContextBuffer)     X(crypt32, CertOpenStore) X(crypt32, CertCloseStore) X(crypt32, CertAddEncodedCertificateToStore)     X(crypt32, CertCreateCertificateChainEngine) X(crypt32, CertFreeCertificateChainEngine)     X(crypt32, CertGetCertificateChain) X(crypt32, CertFreeCertificateChain)     X(crypt32, CertVerifyCertificateChainPolicy) X(crypt32, CertFreeCertificateContext) X(crypt32, CryptStringToBinaryA) X(secur32, AcceptSecurityContext) X(crypt32, CertCreateCertificateContext) X(crypt32, CertSetCertificateContextProperty) X(crypt32, CryptFindCertificateKeyProvInfo)
#define DNG_TLS_DECL(lib, name) static void* dng_f_##name;
DNG_TLS_FNS(DNG_TLS_DECL)
#define AcquireCredentialsHandleW ((SECURITY_STATUS(SEC_ENTRY*)(SEC_WCHAR*, SEC_WCHAR*, unsigned long, void*, void*, SEC_GET_KEY_FN, void*, PCredHandle, PTimeStamp))dng_f_AcquireCredentialsHandleW)
#define FreeCredentialsHandle ((SECURITY_STATUS(SEC_ENTRY*)(PCredHandle))dng_f_FreeCredentialsHandle)
#define InitializeSecurityContextW ((SECURITY_STATUS(SEC_ENTRY*)(PCredHandle, PCtxtHandle, SEC_WCHAR*, unsigned long, unsigned long, unsigned long, PSecBufferDesc, unsigned long, PCtxtHandle, PSecBufferDesc, unsigned long*, PTimeStamp))dng_f_InitializeSecurityContextW)
#define DeleteSecurityContext ((SECURITY_STATUS(SEC_ENTRY*)(PCtxtHandle))dng_f_DeleteSecurityContext)
#define EncryptMessage ((SECURITY_STATUS(SEC_ENTRY*)(PCtxtHandle, unsigned long, PSecBufferDesc, unsigned long))dng_f_EncryptMessage)
#define DecryptMessage ((SECURITY_STATUS(SEC_ENTRY*)(PCtxtHandle, PSecBufferDesc, unsigned long, unsigned long*))dng_f_DecryptMessage)
#define QueryContextAttributesW ((SECURITY_STATUS(SEC_ENTRY*)(PCtxtHandle, unsigned long, void*))dng_f_QueryContextAttributesW)
#define ApplyControlToken ((SECURITY_STATUS(SEC_ENTRY*)(PCtxtHandle, PSecBufferDesc))dng_f_ApplyControlToken)
#define FreeContextBuffer ((SECURITY_STATUS(SEC_ENTRY*)(void*))dng_f_FreeContextBuffer)
#define CertOpenStore ((HCERTSTORE(WINAPI*)(LPCSTR, DWORD, HCRYPTPROV_LEGACY, DWORD, const void*))dng_f_CertOpenStore)
#define CertCloseStore ((BOOL(WINAPI*)(HCERTSTORE, DWORD))dng_f_CertCloseStore)
#define CertAddEncodedCertificateToStore ((BOOL(WINAPI*)(HCERTSTORE, DWORD, const BYTE*, DWORD, DWORD, PCCERT_CONTEXT*))dng_f_CertAddEncodedCertificateToStore)
#define CertCreateCertificateChainEngine ((BOOL(WINAPI*)(PCERT_CHAIN_ENGINE_CONFIG, HCERTCHAINENGINE*))dng_f_CertCreateCertificateChainEngine)
#define CertFreeCertificateChainEngine ((void(WINAPI*)(HCERTCHAINENGINE))dng_f_CertFreeCertificateChainEngine)
#define CertGetCertificateChain ((BOOL(WINAPI*)(HCERTCHAINENGINE, PCCERT_CONTEXT, LPFILETIME, HCERTSTORE, PCERT_CHAIN_PARA, DWORD, LPVOID, PCCERT_CHAIN_CONTEXT*))dng_f_CertGetCertificateChain)
#define CertFreeCertificateChain ((void(WINAPI*)(PCCERT_CHAIN_CONTEXT))dng_f_CertFreeCertificateChain)
#define CertVerifyCertificateChainPolicy ((BOOL(WINAPI*)(LPCSTR, PCCERT_CHAIN_CONTEXT, PCERT_CHAIN_POLICY_PARA, PCERT_CHAIN_POLICY_STATUS))dng_f_CertVerifyCertificateChainPolicy)
#define CertFreeCertificateContext ((BOOL(WINAPI*)(PCCERT_CONTEXT))dng_f_CertFreeCertificateContext)
#define CryptStringToBinaryA ((BOOL(WINAPI*)(LPCSTR, DWORD, DWORD, BYTE*, DWORD*, DWORD*, DWORD*))dng_f_CryptStringToBinaryA)
#define AcceptSecurityContext ((SECURITY_STATUS(SEC_ENTRY*)(PCredHandle, PCtxtHandle, PSecBufferDesc, unsigned long, unsigned long, PCtxtHandle, PSecBufferDesc, unsigned long*, PTimeStamp))dng_f_AcceptSecurityContext)
#define CertCreateCertificateContext ((PCCERT_CONTEXT(WINAPI*)(DWORD, const BYTE*, DWORD))dng_f_CertCreateCertificateContext)
#define CertSetCertificateContextProperty ((BOOL(WINAPI*)(PCCERT_CONTEXT, DWORD, DWORD, const void*))dng_f_CertSetCertificateContextProperty)
#define CryptFindCertificateKeyProvInfo ((BOOL(WINAPI*)(PCCERT_CONTEXT, DWORD, void*))dng_f_CryptFindCertificateKeyProvInfo)
static int dng_tls_loaded; /* 1 = every function resolved, -1 = failed */
static int dng_tls_load(void) {
    if (dng_tls_loaded) return dng_tls_loaded > 0;
    dng_tls_loaded = -1;
    HMODULE secur32 = LoadLibraryExA("secur32.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    HMODULE crypt32 = LoadLibraryExA("crypt32.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!secur32 || !crypt32) return 0;
#define DNG_TLS_LOAD(lib, name) if (!(dng_f_##name = (void*)GetProcAddress(lib, #name))) return 0;
    DNG_TLS_FNS(DNG_TLS_LOAD)
    dng_tls_loaded = 1;
    return 1;
}
#define DNG_TLS_ERR_CAP 4096

static int64_t dng_tls_msg(dng_str* msg, const char* t) {
    dng_set_owned_str(msg, dng_str_copy_n(t, (int64_t)strlen(t)));
    return 6;
}
static int64_t dng_tls_err(dng_str* msg, const char* fmt, unsigned long code) {
    char b[200];
    snprintf(b, sizeof b, fmt, code);
    dng_set_owned_str(msg, dng_str_copy_n(b, (int64_t)strlen(b)));
    return 6;
}
static dng_tls* dng_tls_find(int64_t fd) {
    for (size_t i = 0; i < dng_tls_ntab; i++)
        if (dng_tls_tab[i]->fd == fd) return dng_tls_tab[i];
    return NULL;
}
static void dng_tls_grow(unsigned char** p, size_t* cap, size_t need) {
    if (*cap >= need) return;
    size_t c = *cap ? *cap : 4096;
    while (c < need) c *= 2;
    unsigned char* q = (unsigned char*)realloc(*p, c);
    if (!q) dng_panic_oom();
    *p = q;
    *cap = c;
}
/* 0 = got bytes, 10 = would block, 3 = peer closed, else a TCP error code */
static int64_t dng_tls_recv(dng_tls* t, dng_str* msg) {
    dng_tls_grow(&t->in, &t->in_cap, t->in_len + 16384);
    int n = recv((dng_sock)t->fd, (char*)t->in + t->in_len, 16384, 0);
    if (n > 0) { t->in_len += (size_t)n; t->need_in = 0; return 0; }
    if (n == 0) return 3;
    int e = dng_net_errno();
    return dng_net_again(e) ? 10 : dng_net_fail(e, msg);
}
/* sends the pending ciphertext: 0 all sent, 11 would block */
static int64_t dng_tls_flush_out(dng_tls* t, dng_str* msg) {
    while (t->out_off < t->out_len) {
        size_t left = t->out_len - t->out_off;
        int w = send((dng_sock)t->fd, (const char*)t->out + t->out_off, (int)(left > (1u << 20) ? (1u << 20) : left), 0);
        if (w < 0) {
            int e = dng_net_errno();
            return dng_net_again(e) ? 11 : dng_net_fail(e, msg);
        }
        t->out_off += (size_t)w;
    }
    t->out_off = t->out_len = 0;
    return 0;
}
static void dng_tls_queue(dng_tls* t, const void* p, size_t n) {
    dng_tls_grow(&t->out, &t->out_cap, t->out_len + n);
    memcpy(t->out + t->out_len, p, n);
    t->out_len += n;
}
static const char* dng_tls_status_text(unsigned long s) {
    switch (s) {
    case 0x80090331: return "không thương lượng được phiên bản/bộ mã TLS (cần TLS 1.2 trở lên)";
    case 0x80090325: return "chứng chỉ không được tin cậy";
    case 0x80090322: return "tên máy chủ không khớp chứng chỉ";
    case 0x80090308: return "dữ liệu TLS không hợp lệ";
    case 0x80090326: return "máy chủ gửi cảnh báo TLS nghiêm trọng";
    default: return "";
    }
}
static int64_t dng_tls_fail_sec(dng_str* msg, const char* what, SECURITY_STATUS s) {
    char b[240];
    snprintf(b, sizeof b, "%s thất bại (0x%08lX) %s", what, (unsigned long)s, dng_tls_status_text((unsigned long)s));
    dng_set_owned_str(msg, dng_str_copy_n(b, (int64_t)strlen(b)));
    return 6;
}
static int64_t dng_tls_verify(dng_tls* t, dng_str* msg) {
    PCCERT_CONTEXT cert = NULL;
    if (QueryContextAttributesW(&t->ctx, SECPKG_ATTR_REMOTE_CERT_CONTEXT, &cert) != SEC_E_OK || !cert)
        return dng_tls_msg(msg, "máy chủ không gửi chứng chỉ");
    HCERTCHAINENGINE eng = NULL; /* NULL = the current user's default engine (OS store) */
    int64_t rc = 6;
    PCCERT_CHAIN_CONTEXT chain = NULL;
    if (t->ca) {
        CERT_CHAIN_ENGINE_CONFIG cfg;
        memset(&cfg, 0, sizeof cfg);
        cfg.cbSize = sizeof cfg;
        cfg.hExclusiveRoot = t->ca;
        if (!CertCreateCertificateChainEngine(&cfg, &eng)) {
            rc = dng_tls_err(msg, "không tạo được bộ kiểm tra chuỗi chứng chỉ (%lu)", GetLastError());
            goto done;
        }
    }
    static char* usage[] = { (char*)szOID_PKIX_KP_SERVER_AUTH };
    CERT_CHAIN_PARA cp;
    memset(&cp, 0, sizeof cp);
    cp.cbSize = sizeof cp;
    cp.RequestedUsage.dwType = USAGE_MATCH_TYPE_AND;
    cp.RequestedUsage.Usage.cUsageIdentifier = 1;
    cp.RequestedUsage.Usage.rgpszUsageIdentifier = usage;
    if (!CertGetCertificateChain(eng, cert, NULL, cert->hCertStore, &cp, CERT_CHAIN_CACHE_END_CERT | CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL, NULL, &chain)) {
        rc = dng_tls_err(msg, "không dựng được chuỗi chứng chỉ (%lu)", GetLastError());
        goto done;
    }
    SSL_EXTRA_CERT_CHAIN_POLICY_PARA sp;
    memset(&sp, 0, sizeof sp);
    sp.cbSize = sizeof sp;
    sp.dwAuthType = AUTHTYPE_SERVER;
    sp.pwszServerName = t->name;
    CERT_CHAIN_POLICY_PARA pp;
    memset(&pp, 0, sizeof pp);
    pp.cbSize = sizeof pp;
    pp.pvExtraPolicyPara = &sp;
    CERT_CHAIN_POLICY_STATUS ps;
    memset(&ps, 0, sizeof ps);
    ps.cbSize = sizeof ps;
    if (!CertVerifyCertificateChainPolicy(CERT_CHAIN_POLICY_SSL, chain, &pp, &ps)) {
        rc = dng_tls_err(msg, "không kiểm tra được chứng chỉ máy chủ (%lu)", GetLastError());
        goto done;
    }
    if (ps.dwError == 0) { rc = 0; goto done; }
    switch (ps.dwError) {
    case 0x800B010F: rc = dng_tls_err(msg, "tên máy chủ không khớp chứng chỉ (0x%08lX)", ps.dwError); break;
    case 0x800B0109: rc = dng_tls_err(msg, "chứng chỉ máy chủ không được tin cậy: CA lạ (0x%08lX)", ps.dwError); break;
    case 0x800B0101: rc = dng_tls_err(msg, "chứng chỉ máy chủ đã hết hạn (0x%08lX)", ps.dwError); break;
    case 0x800B0100: case 0x800B0004: rc = dng_tls_err(msg, "chứng chỉ máy chủ không dùng được cho TLS (0x%08lX)", ps.dwError); break;
    default: rc = dng_tls_err(msg, "chứng chỉ máy chủ không hợp lệ (0x%08lX)", ps.dwError); break;
    }
done:
    if (chain) CertFreeCertificateChain(chain);
    if (eng) CertFreeCertificateChainEngine(eng);
    CertFreeCertificateContext(cert);
    return rc;
}
#define DNG_TLS_ISC_FLAGS (ISC_REQ_SEQUENCE_DETECT | ISC_REQ_REPLAY_DETECT | ISC_REQ_CONFIDENTIALITY | ISC_RET_EXTENDED_ERROR | ISC_REQ_ALLOCATE_MEMORY | ISC_REQ_STREAM | ISC_REQ_MANUAL_CRED_VALIDATION)
static SECURITY_STATUS dng_tls_step(dng_tls* t, SecBufferDesc* in, SecBufferDesc* out) {
    DWORD attrs = 0;
    PCtxtHandle ctx = t->has_ctx ? &t->ctx : NULL;
    SECURITY_STATUS s;
    if (t->server) {
        s = AcceptSecurityContext(&t->cred, ctx, in, ASC_REQ_SEQUENCE_DETECT | ASC_REQ_REPLAY_DETECT | ASC_REQ_CONFIDENTIALITY | ASC_REQ_EXTENDED_ERROR | ASC_REQ_ALLOCATE_MEMORY | ASC_REQ_STREAM,
                                  0, &t->ctx, out, &attrs, NULL);
    } else {
        s = InitializeSecurityContextW(&t->cred, ctx, t->name, DNG_TLS_ISC_FLAGS, 0, 0, t->first ? NULL : in, 0, ctx ? NULL : &t->ctx, out, &attrs, NULL);
    }
    if (s == SEC_E_OK || s == SEC_I_CONTINUE_NEEDED) t->has_ctx = 1;
    return s;
}
/* One step of the handshake (also used for post-handshake messages, e.g. TLS 1.3 tickets): 0 = done. */
static int64_t dng_tls_hs(dng_tls* t, dng_str* msg) {
    for (;;) {
        int64_t r = dng_tls_flush_out(t, msg);
        if (r) return r;
        if (!t->hs) return 0;
        if (!t->first && (t->in_len == 0 || t->need_in)) {
            r = dng_tls_recv(t, msg);
            if (r == 3) return dng_tls_msg(msg, "bên kia đóng kết nối trong lúc bắt tay TLS");
            if (r) return r;
        }
        SecBuffer ib[2] = { { (ULONG)t->in_len, SECBUFFER_TOKEN, t->in }, { 0, SECBUFFER_EMPTY, NULL } };
        SecBufferDesc id = { SECBUFFER_VERSION, 2, ib };
        SecBuffer ob[3] = { { 0, SECBUFFER_TOKEN, NULL }, { 0, SECBUFFER_ALERT, NULL }, { 0, SECBUFFER_EMPTY, NULL } };
        SecBufferDesc od = { SECBUFFER_VERSION, 3, ob };
        SECURITY_STATUS s = dng_tls_step(t, &id, &od);
        for (int i = 0; i < 3; i++) {
            if (!ob[i].pvBuffer) continue;
            if (ob[i].BufferType == SECBUFFER_TOKEN && ob[i].cbBuffer && s >= 0) dng_tls_queue(t, ob[i].pvBuffer, ob[i].cbBuffer);
            FreeContextBuffer(ob[i].pvBuffer);
        }
        if (s == SEC_E_INCOMPLETE_MESSAGE) { t->need_in = 1; continue; }
        if (s == SEC_I_INCOMPLETE_CREDENTIALS) { /* the server asks for a client certificate; we have none: carry on without */
            if (t->cred_retry++ < 3) continue;
            return dng_tls_msg(msg, "máy chủ yêu cầu chứng chỉ máy khách (chưa hỗ trợ)");
        }
        if (s != SEC_E_OK && s != SEC_I_CONTINUE_NEEDED) return dng_tls_fail_sec(msg, "bắt tay TLS", s);
        size_t used = t->first ? 0 : t->in_len;
        if (!t->first && ib[1].BufferType == SECBUFFER_EXTRA) used = t->in_len - ib[1].cbBuffer;
        t->first = 0;
        if (used) {
            memmove(t->in, t->in + used, t->in_len - used);
            t->in_len -= used;
        }
        if (s == SEC_I_CONTINUE_NEEDED) {
            if (used == 0 && t->in_len) t->need_in = 1; /* nothing consumed: wait for more bytes */
            continue;
        }
        if (!t->verified) {
            r = dng_tls_verify(t, msg);
            if (r) return r;
            t->verified = 1;
        }
        if (QueryContextAttributesW(&t->ctx, SECPKG_ATTR_STREAM_SIZES, &t->sz) != SEC_E_OK) return dng_tls_msg(msg, "không lấy được kích thước bản ghi TLS");
        t->hs = 0;
    }
}
static void dng_tls_add(dng_tls* t) {
    dng_tls_tab = (dng_tls**)realloc(dng_tls_tab, (dng_tls_ntab + 1) * sizeof *dng_tls_tab);
    if (!dng_tls_tab) dng_panic_oom();
    dng_tls_tab[dng_tls_ntab++] = t;
}
static void dng_tls_free(dng_tls* t) {
    if (t->has_ctx) DeleteSecurityContext(&t->ctx);
    if (t->has_cred) FreeCredentialsHandle(&t->cred);
    if (t->ca) CertCloseStore(t->ca, 0);
    free(t->name);
    free(t->in);
    free(t->out);
    free(t->pl);
    free(t);
}
static void dng_tls_forget(dng_tls* t) {
    for (size_t i = 0; i < dng_tls_ntab; i++)
        if (dng_tls_tab[i] == t) { dng_tls_tab[i] = dng_tls_tab[--dng_tls_ntab]; break; }
}
static const char* dng_tls_find_text(const char* p, const char* end, const char* what) {
    size_t n = strlen(what);
    for (; (size_t)(end - p) >= n; p++) if (memcmp(p, what, n) == 0) return p;
    return NULL;
}
/* DER of the next PEM block of `label` at *p (then moved past it); NULL = none left, or malformed (*bad set) */
static unsigned char* dng_tls_pem_next(const char** p, const char* end, const char* label, DWORD* len, bool* bad) {
    char mark[80];
    snprintf(mark, sizeof mark, "-----BEGIN %s-----", label);
    const char* b = dng_tls_find_text(*p, end, mark);
    if (!b) return NULL;
    snprintf(mark, sizeof mark, "-----END %s-----", label);
    const char* e = dng_tls_find_text(b, end, mark);
    unsigned char* der = NULL;
    if (e) {
        e += strlen(mark);
        if (CryptStringToBinaryA(b, (DWORD)(e - b), CRYPT_STRING_BASE64HEADER, NULL, len, NULL, NULL) && *len > 0 && (der = (unsigned char*)malloc(*len)) != NULL &&
            CryptStringToBinaryA(b, (DWORD)(e - b), CRYPT_STRING_BASE64HEADER, der, len, NULL, NULL)) {
            *p = e;
            return der;
        }
    }
    free(der);
    *bad = true;
    return NULL;
}
/* PEM text -> in-memory store with every CERTIFICATE block; NULL when there is none or one is malformed */
static HCERTSTORE dng_tls_pem_store(const char* p, size_t n) {
    HCERTSTORE st = CertOpenStore(CERT_STORE_PROV_MEMORY, 0, 0, 0, NULL);
    if (!st) return NULL;
    const char* end = p + n;
    int count = 0;
    bool bad = false;
    DWORD len = 0;
    unsigned char* der;
    while (!bad && (der = dng_tls_pem_next(&p, end, "CERTIFICATE", &len, &bad)) != NULL) {
        if (!CertAddEncodedCertificateToStore(st, X509_ASN_ENCODING, der, len, CERT_STORE_ADD_ALWAYS, NULL)) bad = true;
        free(der);
        count++;
    }
    if (count == 0 || bad) { CertCloseStore(st, 0); return NULL; }
    return st;
}
static SECURITY_STATUS dng_tls_cred(bool server, PCCERT_CONTEXT cert, CredHandle* out) {
    TimeStamp ts;
    dng_sch_credentials sc;
    dng_tls_params tp;
    memset(&sc, 0, sizeof sc);
    memset(&tp, 0, sizeof tp);
    tp.grbitDisabledProtocols = server ? SP_PROT_SSL2_SERVER | SP_PROT_SSL3_SERVER | SP_PROT_TLS1_0_SERVER | SP_PROT_TLS1_1_SERVER
                                       : SP_PROT_SSL2_CLIENT | SP_PROT_SSL3_CLIENT | SP_PROT_TLS1_0_CLIENT | SP_PROT_TLS1_1_CLIENT; /* TLS 1.2+ only */
    sc.dwVersion = 5; /* SCH_CREDENTIALS_VERSION */
    sc.dwFlags = SCH_USE_STRONG_CRYPTO | (server ? 0 : SCH_CRED_NO_DEFAULT_CREDS | SCH_CRED_MANUAL_CRED_VALIDATION);
    sc.cCreds = cert ? 1 : 0;
    sc.paCred = cert ? &cert : NULL;
    sc.cTlsParameters = 1;
    sc.pTlsParameters = &tp;
    unsigned long dir = server ? SECPKG_CRED_INBOUND : SECPKG_CRED_OUTBOUND;
    SECURITY_STATUS s = AcquireCredentialsHandleW(NULL, (SEC_WCHAR*)UNISP_NAME_W, dir, NULL, &sc, NULL, NULL, out, &ts);
    if (s == SEC_E_OK) return s;
    SCHANNEL_CRED lc; /* before Windows 10 1809 / Server 2019: the legacy structure, TLS 1.2 only */
    memset(&lc, 0, sizeof lc);
    lc.dwVersion = SCHANNEL_CRED_VERSION;
    lc.grbitEnabledProtocols = server ? SP_PROT_TLS1_2_SERVER : SP_PROT_TLS1_2_CLIENT;
    lc.dwFlags = sc.dwFlags;
    lc.cCreds = sc.cCreds;
    lc.paCred = sc.paCred;
    return AcquireCredentialsHandleW(NULL, (SEC_WCHAR*)UNISP_NAME_W, dir, NULL, &lc, NULL, NULL, out, &ts);
}
static CredHandle* dng_tls_cfgs;
static int64_t dng_tls_ncfg;
static int64_t dng_tls_config(dng_str cert, dng_str key, int64_t* id, dng_str* msg) {
    dng_exec_only();
    if (!dng_tls_load()) return dng_tls_msg(msg, "không nạp được secur32/crypt32 (Schannel)");
    HMODULE nc = LoadLibraryExA("ncrypt.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!nc) return dng_tls_msg(msg, "không nạp được ncrypt.dll");
    SECURITY_STATUS(WINAPI* open_prov)(NCRYPT_PROV_HANDLE*, LPCWSTR, DWORD) = (void*)GetProcAddress(nc, "NCryptOpenStorageProvider");
    SECURITY_STATUS(WINAPI* import_key)(NCRYPT_PROV_HANDLE, NCRYPT_KEY_HANDLE, LPCWSTR, NCryptBufferDesc*, NCRYPT_KEY_HANDLE*, PBYTE, DWORD, DWORD) = (void*)GetProcAddress(nc, "NCryptImportKey");
    SECURITY_STATUS(WINAPI* delete_key)(NCRYPT_KEY_HANDLE, DWORD) = (void*)GetProcAddress(nc, "NCryptDeleteKey");
    SECURITY_STATUS(WINAPI* free_obj)(NCRYPT_HANDLE) = (void*)GetProcAddress(nc, "NCryptFreeObject");
    if (!open_prov || !import_key || !delete_key || !free_obj) return dng_tls_msg(msg, "không nạp được ncrypt.dll");
    bool bad = false;
    DWORD cn = 0, kn = 0;
    const char *cp = cert.ptr, *kp = key.ptr;
    unsigned char* cd = cert.len > 0 ? dng_tls_pem_next(&cp, cert.ptr + cert.len, "CERTIFICATE", &cn, &bad) : NULL;
    PCCERT_CONTEXT cc = cd ? CertCreateCertificateContext(X509_ASN_ENCODING, cd, cn) : NULL;
    free(cd);
    if (!cc) return dng_tls_msg(msg, "không đọc được chứng chỉ máy chủ (PEM)");
    unsigned char* kd = key.len > 0 ? dng_tls_pem_next(&kp, key.ptr + key.len, "PRIVATE KEY", &kn, &bad) : NULL;
    if (!kd) {
        CertFreeCertificateContext(cc);
        return dng_tls_msg(msg, "không đọc được khóa riêng: cần PEM dạng PKCS#8 (BEGIN PRIVATE KEY), không mật khẩu");
    }
    NCRYPT_PROV_HANDLE prov = 0;
    NCRYPT_KEY_HANDLE k = 0;
    int64_t rc = 0;
    static wchar_t ksp[] = L"Microsoft Software Key Storage Provider";
    SECURITY_STATUS s = open_prov(&prov, ksp, 0);
    if (s == 0) {
        unsigned char rnd[16];
        wchar_t name[48] = L"dng-tls-";
        dng_os_random(rnd, sizeof rnd);
        for (int i = 0; i < 16; i++) {
            name[8 + 2 * i] = L"0123456789abcdef"[rnd[i] >> 4];
            name[9 + 2 * i] = L"0123456789abcdef"[rnd[i] & 15];
        }
        name[40] = 0;
        NCryptBuffer nb = { sizeof(wchar_t) * 41, 45 /* NCRYPTBUFFER_PKCS_KEY_NAME */, name };
        NCryptBufferDesc nd = { 0, 1, &nb };
        s = import_key(prov, 0, L"PKCS8_PRIVATEKEY", &nd, &k, kd, kn, 0x40 /* NCRYPT_SILENT_FLAG */);
        if (s == 0) {
            CRYPT_KEY_PROV_INFO pi;
            memset(&pi, 0, sizeof pi);
            pi.pwszContainerName = name;
            pi.pwszProvName = ksp;
            CredHandle cred;
            if (!CertSetCertificateContextProperty(cc, CERT_KEY_PROV_INFO_PROP_ID, 0, &pi) ||
                !CryptFindCertificateKeyProvInfo(cc, CRYPT_FIND_SILENT_KEYSET_FLAG, NULL)) rc = dng_tls_msg(msg, "khóa riêng không khớp chứng chỉ");
            else if ((s = dng_tls_cred(true, cc, &cred)) != SEC_E_OK) rc = dng_tls_fail_sec(msg, "AcquireCredentialsHandle", s);
            else {
                dng_tls_cfgs = (CredHandle*)realloc(dng_tls_cfgs, (size_t)(dng_tls_ncfg + 1) * sizeof *dng_tls_cfgs);
                if (!dng_tls_cfgs) dng_panic_oom();
                dng_tls_cfgs[dng_tls_ncfg] = cred;
                *id = dng_tls_ncfg++;
            }
            delete_key(k, 0);
        }
        free_obj(prov);
    }
    if (rc == 0 && s != 0) rc = dng_tls_fail_sec(msg, "nạp khóa riêng", s);
    SecureZeroMemory(kd, kn);
    free(kd);
    CertFreeCertificateContext(cc);
    return rc;
}
static int64_t dng_tls_accept(int64_t fd, int64_t id, dng_str* msg) {
    if (id < 0 || id >= dng_tls_ncfg) return dng_tls_msg(msg, "cấu hình TLS không hợp lệ");
    if (dng_tls_find(fd)) return dng_tls_msg(msg, "kết nối này đã dùng TLS");
    dng_tls* t = (dng_tls*)calloc(1, sizeof *t);
    if (!t) dng_panic_oom();
    t->fd = fd;
    t->hs = t->server = t->verified = 1;
    t->cred = dng_tls_cfgs[id];
    dng_tls_add(t);
    return 0;
}
static int64_t dng_tls_start(int64_t fd, dng_str name, dng_str ca, int64_t use_ca, dng_str* msg) {
    if (!dng_tls_load()) return dng_tls_msg(msg, "không nạp được secur32/crypt32 (Schannel)");
    if (name.len == 0 || name.len > 253 || memchr(name.ptr, 0, (size_t)name.len)) return dng_tls_msg(msg, "tên máy chủ TLS không hợp lệ");
    dng_tls* t = (dng_tls*)calloc(1, sizeof *t);
    if (!t) dng_panic_oom();
    t->fd = fd;
    t->hs = 1;
    t->first = 1;
    int wn = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, name.ptr, (int)name.len, NULL, 0);
    if (wn <= 0) { free(t); return dng_tls_msg(msg, "tên máy chủ TLS không phải UTF-8 hợp lệ"); }
    t->name = (WCHAR*)calloc((size_t)wn + 1, sizeof(WCHAR));
    if (!t->name) dng_panic_oom();
    MultiByteToWideChar(CP_UTF8, 0, name.ptr, (int)name.len, t->name, wn);
    if (use_ca) {
        t->ca = dng_tls_pem_store(ca.ptr, (size_t)ca.len);
        if (!t->ca) { dng_tls_free(t); return dng_tls_msg(msg, "không đọc được chứng chỉ CA (PEM)"); }
    }
    SECURITY_STATUS s = dng_tls_cred(false, NULL, &t->cred);
    if (s != SEC_E_OK) { dng_tls_free(t); return dng_tls_fail_sec(msg, "AcquireCredentialsHandle", s); }
    t->has_cred = 1;
    dng_tls_add(t);
    return 0;
}
static int64_t dng_tls_handshake(int64_t fd, dng_str* msg) {
    dng_tls* t = dng_tls_find(fd);
    if (!t) return dng_tls_msg(msg, "luồng TLS chưa khởi tạo");
    return dng_tls_hs(t, msg);
}
static int64_t dng_tls_take(int64_t fd, int64_t max, dng_str* out, void* bytes, dng_str* msg) {
    dng_tls* t = dng_tls_find(fd);
    if (!t) return dng_tls_msg(msg, "luồng TLS đã đóng");
    if (max < 1) max = 1;
    if (max > 65536) max = 65536;
    for (;;) {
        if (t->hs) {
            int64_t r = dng_tls_hs(t, msg);
            if (r) return r;
        }
        size_t avail = t->pl_len - t->pl_off;
        if (avail > 0 || t->eof) {
            size_t n = avail < (size_t)max ? avail : (size_t)max, k = n;
            const unsigned char* p = t->pl + t->pl_off;
            for (size_t j = 1; !bytes && j <= 3 && j <= n; j++) { /* whole characters only (see dng_net_read) */
                unsigned char b = p[n - j];
                if ((b & 0xC0) == 0x80) continue;
                size_t need = b >= 0xF0 ? 4 : b >= 0xE0 ? 3 : b >= 0xC0 ? 2 : 1;
                if (need > j) k = n - j;
                break;
            }
            if (k == 0 && n > 0) {
                if (n < (size_t)max && !t->eof) goto more; /* only a character's first bytes: wait for the rest */
                k = n; /* max smaller than the character, or end of stream: hand out what there is */
            }
            if (bytes) dng_u8s_set(bytes, (const char*)p, (int64_t)k);
            else {
                dng_sb sb = { NULL, 0, 0 };
                dng_sb_lit(&sb, (const char*)p, (int64_t)k);
                dng_set_owned_str(out, dng_proc_text(&sb));
            }
            t->pl_off += k;
            if (t->pl_off == t->pl_len) t->pl_off = t->pl_len = 0;
            return 0;
        }
    more:
        if (t->in_len > 0 && !t->need_in) {
            SecBuffer b[4] = { { (ULONG)t->in_len, SECBUFFER_DATA, t->in }, { 0, SECBUFFER_EMPTY, NULL }, { 0, SECBUFFER_EMPTY, NULL }, { 0, SECBUFFER_EMPTY, NULL } };
            SecBufferDesc d = { SECBUFFER_VERSION, 4, b };
            SECURITY_STATUS s = DecryptMessage(&t->ctx, &d, 0, NULL);
            if (s == SEC_E_INCOMPLETE_MESSAGE) { t->need_in = 1; continue; }
            if (s != SEC_E_OK && s != SEC_I_RENEGOTIATE && s != SEC_I_CONTEXT_EXPIRED) return dng_tls_fail_sec(msg, "giải mã TLS", s);
            size_t extra = 0;
            for (int i = 1; i < 4; i++) { /* [0] is the header on success but still the raw record on CONTEXT_EXPIRED */
                if (b[i].BufferType == SECBUFFER_DATA && b[i].cbBuffer) {
                    dng_tls_grow(&t->pl, &t->pl_cap, t->pl_len + b[i].cbBuffer);
                    memcpy(t->pl + t->pl_len, b[i].pvBuffer, b[i].cbBuffer);
                    t->pl_len += b[i].cbBuffer;
                } else if (b[i].BufferType == SECBUFFER_EXTRA) extra = b[i].cbBuffer;
            }
            memmove(t->in, t->in + t->in_len - extra, extra);
            t->in_len = extra;
            if (s == SEC_I_CONTEXT_EXPIRED) { t->eof = 1; t->in_len = 0; }
            if (s == SEC_I_RENEGOTIATE) { /* TLS 1.3 post-handshake message (ticket, key update) or TLS 1.2 renegotiation: run it through the handshake */
                t->hs = 1;
                t->need_in = 0;
            }
            continue;
        }
        int64_t r = dng_tls_recv(t, msg);
        if (r == 3) { t->eof = 1; continue; } /* shortcut: a close without close_notify reads as a clean end of stream (truncation is not detected); upgrade when a protocol needs it */
        if (r) return r;
    }
}
static int64_t dng_tls_put(int64_t fd, const char* data, int64_t len, int64_t off, int64_t* n, dng_str* msg) {
    if (off < 0 || off > len) return dng_tls_msg(msg, "độ lệch ghi ngoài bộ đệm");
    dng_tls* t = dng_tls_find(fd);
    if (!t) return dng_tls_msg(msg, "luồng TLS đã đóng");
    if (t->hs) {
        int64_t r = dng_tls_hs(t, msg);
        if (r) return r;
    }
    int64_t r = dng_tls_flush_out(t, msg);
    if (r) return r;
    size_t chunk = (size_t)(len - off);
    if (chunk > t->sz.cbMaximumMessage) chunk = t->sz.cbMaximumMessage;
    size_t hdr = t->sz.cbHeader, trl = t->sz.cbTrailer;
    dng_tls_grow(&t->out, &t->out_cap, hdr + chunk + trl);
    if (chunk) memcpy(t->out + hdr, data + off, chunk);
    SecBuffer b[4] = { { (ULONG)hdr, SECBUFFER_STREAM_HEADER, t->out }, { (ULONG)chunk, SECBUFFER_DATA, t->out + hdr },
                       { (ULONG)trl, SECBUFFER_STREAM_TRAILER, t->out + hdr + chunk }, { 0, SECBUFFER_EMPTY, NULL } };
    SecBufferDesc d = { SECBUFFER_VERSION, 4, b };
    SECURITY_STATUS s = EncryptMessage(&t->ctx, 0, &d, 0);
    if (s != SEC_E_OK) return dng_tls_fail_sec(msg, "mã hóa TLS", s);
    t->out_off = 0;
    t->out_len = (size_t)b[0].cbBuffer + b[1].cbBuffer + b[2].cbBuffer;
    *n = (int64_t)chunk;
    r = dng_tls_flush_out(t, msg);
    return r == 11 ? 0 : r; /* the record is queued; the next call (or dng_tls_flush) sends the rest */
}
static int64_t dng_tls_flush(int64_t fd, dng_str* msg) {
    dng_tls* t = dng_tls_find(fd);
    if (!t) return dng_tls_msg(msg, "luồng TLS đã đóng");
    return dng_tls_flush_out(t, msg);
}
static void dng_tls_close(int64_t fd) {
    dng_exec_only();
    dng_tls* t = dng_tls_find(fd);
    if (t) {
        while (t->out_off < t->out_len) { /* best effort: whatever is still queued goes out first */
            int w = send((dng_sock)fd, (const char*)t->out + t->out_off, (int)(t->out_len - t->out_off), 0);
            if (w <= 0) break;
            t->out_off += (size_t)w;
        }
        if (t->has_ctx && t->verified && !t->hs && t->out_off == t->out_len) { /* best-effort close_notify */
            DWORD type = SCHANNEL_SHUTDOWN;
            SecBuffer cb = { sizeof type, SECBUFFER_TOKEN, &type };
            SecBufferDesc cd = { SECBUFFER_VERSION, 1, &cb };
            if (ApplyControlToken(&t->ctx, &cd) == SEC_E_OK) {
                SecBuffer ob[2] = { { 0, SECBUFFER_TOKEN, NULL }, { 0, SECBUFFER_EMPTY, NULL } };
                SecBufferDesc od = { SECBUFFER_VERSION, 2, ob };
                SECURITY_STATUS s = dng_tls_step(t, NULL, &od);
                if (ob[0].pvBuffer) {
                    if (s >= 0 && ob[0].cbBuffer) send((dng_sock)fd, (const char*)ob[0].pvBuffer, (int)ob[0].cbBuffer, 0);
                    FreeContextBuffer(ob[0].pvBuffer);
                }
            }
        }
        dng_tls_forget(t);
        dng_tls_free(t);
    }
    dng_net_close(fd);
}
#endif
#if !(defined(__wasm__) || (defined(__linux__) && !defined(__GLIBC__)))
static int64_t dng_tls_read(int64_t fd, int64_t max, dng_str* out, dng_str* msg) { return dng_tls_take(fd, max, out, NULL, msg); }
static int64_t dng_tls_read_bytes(int64_t fd, int64_t max, void* out, dng_str* msg) { return dng_tls_take(fd, max, NULL, out, msg); }
static int64_t dng_tls_write(int64_t fd, dng_str data, int64_t off, int64_t* n, dng_str* msg) { return dng_tls_put(fd, data.ptr, data.len, off, n, msg); }
static int64_t dng_tls_write_bytes(int64_t fd, void* data, int64_t off, int64_t* n, dng_str* msg) {
    const dng_u8s* l = (const dng_u8s*)data;
    return dng_tls_put(fd, (const char*)l->data, l->len, off, n, msg);
}
#endif
#endif
