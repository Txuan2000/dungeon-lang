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
#ifndef NOGDI
#define NOGDI
#endif
#ifndef NOUSER
#define NOUSER
#endif
#include <windows.h>
#include <ntsecapi.h> /* RtlGenRandom */
#ifdef DG_NET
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
#ifdef DG_ALLOC_CHECK
/* Test-only: count live allocations; main() reports leaks / double frees. */
static int64_t dg_live_allocs = 0;
#endif
static _Thread_local int dg_cabi_depth; /* c_abi calls in flight on this thread */
static _Thread_local int dg_cb_pend;
static _Thread_local int64_t dg_cb_len;
static _Thread_local char dg_cb_msg[1024];
#ifdef DG_PYEXT
/* @export_python: while a wrapper's jump buffer is set on this thread, a panic longjmps back to it. */
static _Thread_local jmp_buf* dg_py_jmp;
static _Thread_local dg_frame* dg_py_base;
static _Thread_local char dg_py_msg[5120];
#endif

/* Source locations are static "file:line:col" C strings passed (as the last argument, `L`) only to the code that
   can panic, so the happy path stores nothing. `dg_loc_p` is the exception: set just before the non-inlined runtime
   calls (extern_c fns, channel recv, spawn, allocation) whose deep panics have no `L`; read by `dg_panic_bytes`. */
static _Thread_local const char* dg_loc_p;
static _Thread_local const char* dg_cb_loc;

#ifdef DG_BT
#define DG_BT_N 64
#define DG_BT_MAXLINES 20
typedef struct { const char* fn; const char* site; const char* c_call; } dg_bt_ent;
static _Thread_local dg_bt_ent dg_bt_stk[DG_BT_N];
static _Thread_local int64_t dg_bt_n;
static _Thread_local const char* dg_bt_site_v;
static _Thread_local char dg_cb_bt[4096]; /* backtrace of a panic caught in a C callback, printed when it is re-raised */
static _Thread_local int dg_bt_reraise;
static _Thread_local int64_t dg_bt_base;
static _Thread_local void* dg_bt_task;
static _Thread_local const char* dg_bt_origin;
#ifdef DG_THREADS
static void dg_bt_waiters(char* b, size_t cap, size_t* n, int64_t lines);
#endif
static inline void dg_bt_push(const char* fn) {
    dg_bt_ent* e = &dg_bt_stk[dg_bt_n & (DG_BT_N - 1)];
    e->fn = fn;
    e->site = dg_bt_site_v;
    e->c_call = NULL;
    dg_bt_site_v = NULL;
    dg_bt_n++;
}
#define DG_BT_ENTER(fn) dg_bt_push(fn)
#define DG_BT_LEAVE() (dg_bt_n--)
#define DG_BT_SITE(L) dg_bt_site_v = (L),
#define DG_BT_SAVE() int64_t dg_bt_sv = dg_bt_n
#define DG_BT_RESTORE() (dg_bt_n = dg_bt_sv)
#define DG_BT_CALLBACK() (dg_bt_site_v = dg_bt_n > 0 ? dg_bt_stk[(dg_bt_n - 1) & (DG_BT_N - 1)].c_call : NULL)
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
static void dg_bt_fmt(char* b, size_t cap, const char* L, const char* top) {
    size_t n = 0;
    int64_t d = dg_bt_n, lo = d - dg_bt_base > DG_BT_N ? d - DG_BT_N : dg_bt_base, j = d - 1, used = 0, lines = 0;
    char t[64];
    while (j >= lo && lines < DG_BT_MAXLINES) {
        const char* loc = j == d - 1 ? L : DG_BT_E(j + 1).site;
        int64_t k = j;
        if (j != d - 1)
            while (k - 1 >= lo && dg_bt_same(DG_BT_E(k - 1).fn, DG_BT_E(j).fn) && dg_bt_same(DG_BT_E(k).site, loc)) k--;
        dg_bt_cats(b, cap, &n, j == d - 1 ? top : "  gọi từ ");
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
    if (d - dg_bt_base > used) {
        int m = snprintf(t, sizeof t, "  … %lld khung nữa\n", (long long)(d - dg_bt_base - used));
        dg_bt_cat(b, cap, &n, t, (size_t)m);
    }
#ifdef DG_THREADS
    dg_bt_waiters(b, cap, &n, DG_BT_MAXLINES - lines);
#endif
    if (dg_bt_origin) dg_bt_cats(b, cap, &n, dg_bt_origin);
    b[n] = 0;
}
static size_t dg_bt_overflow(char* b, size_t cap) {
    const char* at = dg_bt_site_v;
    if (!at && dg_bt_n > 0) at = DG_BT_E(--dg_bt_n).site;
    bool cut = dg_bt_n - dg_bt_base > DG_BT_N - 2;
    if (cut) dg_bt_base = dg_bt_n - (DG_BT_N - 2);
    size_t n = 0;
    if (at) { dg_bt_cats(b, cap, &n, "  tại "); dg_bt_cats(b, cap, &n, at); dg_bt_cats(b, cap, &n, "\n"); }
    dg_bt_fmt(b + n, cap - n, at, "  trong ");
    n += strlen(b + n);
    if (cut) dg_bt_cats(b, cap, &n, "  (chỉ giữ các khung gần nhất)\n");
    return n;
}
#else
#define DG_BT_ENTER(fn) ((void)0)
#define DG_BT_LEAVE() ((void)0)
#define DG_BT_SITE(L)
#define DG_BT_SAVE()
#define DG_BT_RESTORE() ((void)0)
#define DG_BT_CALLBACK() ((void)0)
#endif

#ifdef DG_THREADS
static void dg_task_cancel_on_panic(void);
static void dg_task_catch(const char* L, const char* msg, int64_t len);
#endif
#if defined(DG_PYEXT) && defined(DG_BT)
static size_t dg_utf8_whole(const char* s, size_t n) {
    size_t i = n;
    while (i > 0 && ((unsigned char)s[i - 1] & 0xC0) == 0x80) i--;
    if (i == 0) return 0;
    unsigned char lead = (unsigned char)s[i - 1];
    size_t need = lead >= 0xF0 ? 4 : lead >= 0xE0 ? 3 : lead >= 0xC0 ? 2 : 1;
    return n - (i - 1) < need ? i - 1 : n;
}
#endif
static DG_COLD void dg_panic_print(const char* L, const char* msg, int64_t len) {
    fflush(stdout);
    fputs("panic: ", stderr);
    if (len > 0) fwrite(msg, 1, (size_t)len, stderr);
    fputc('\n', stderr);
    if (L && *L) { fputs("  t\xE1\xBA\xA1i ", stderr); fputs(L, stderr); fputc('\n', stderr); }
#ifdef DG_BT
    {
        char bt[4096];
        if (dg_bt_reraise) fputs(dg_cb_bt, stderr);
        else { dg_bt_fmt(bt, sizeof bt, L, "  trong "); fputs(bt, stderr); }
    }
#endif
    fflush(stderr);
}
static _Noreturn DG_COLD void dg_panic_at(const char* L, const char* msg, int64_t len) {
#ifndef DG_NO_CB_CATCH
    if (dg_cb_jmp) {
        dg_cb_loc = L;
#ifdef DG_BT
        if (dg_bt_reraise) dg_bt_reraise = 0; else dg_bt_fmt(dg_cb_bt, sizeof dg_cb_bt, L, "  trong ");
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
        size_t k = len > 0 ? (size_t)len : 0, cap = 240;
        if (k > cap) { k = cap; while (k > 0 && ((unsigned char)msg[k] & 0xC0) == 0x80) k--; } /* cut on a UTF-8 boundary */
        memcpy(dg_py_msg, "panic: ", 7);
        if (k) memcpy(dg_py_msg + 7, msg, k);
        dg_py_msg[7 + k] = 0;
        size_t used = 7 + k;
        if (L && *L && strlen(L) < 500) used += (size_t)snprintf(dg_py_msg + used, 600, "\n  t\xE1\xBA\xA1i %s", L);
#ifdef DG_BT
        dg_py_msg[used++] = '\n';
        dg_bt_fmt(dg_py_msg + used, sizeof dg_py_msg - used, L, "  trong ");
        used += strlen(dg_py_msg + used);
        dg_py_msg[dg_utf8_whole(dg_py_msg, used - 1)] = 0;
#endif
        fflush(stdout);
        dg_fr_unwind(dg_py_base);
        longjmp(*dg_py_jmp, 1);
    }
#endif
#ifdef DG_THREADS
    dg_task_catch(L, msg, len);
#endif
    static _Thread_local bool here;
    if (here) _Exit(101);
    here = true;
    static int panicking = 0;
    /* Only the first panicking thread reports and exits; others wait to be killed by exit(). */
    if (__atomic_exchange_n(&panicking, 1, __ATOMIC_ACQ_REL)) for (;;) {}
    dg_panic_print(L, msg, len);
#ifdef DG_THREADS
    dg_task_cancel_on_panic(); /* async: drop the frames of the group's other children before exiting */
#endif
    exit(101);
}
static _Noreturn DG_COLD void dg_panic_bytes(const char* msg, int64_t len) { dg_panic_at(dg_loc_p, msg, len); }
static inline void dg_cabi_in(void) {
    dg_cabi_depth++;
#ifdef DG_BT
    if (dg_bt_n > 0) dg_bt_stk[(dg_bt_n - 1) & (DG_BT_N - 1)].c_call = dg_bt_site_v;
    dg_bt_site_v = NULL;
#endif
}
static DG_COLD void dg_cb_reraise(void) {
    char buf[sizeof dg_cb_msg];
    int64_t n = dg_cb_len;
    memcpy(buf, dg_cb_msg, (size_t)n);
    dg_cb_pend = 0;
#ifdef DG_ALLOC_REPORT
    fprintf(stderr, "dg: live allocations after callback panic: %lld\n", (long long)dg_live_allocs);
#endif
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
static void (*dg_exit_hook)(void);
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
#ifdef DG_BT
    char bt[4096];
    WriteFile(GetStdHandle((unsigned long)-12), bt, (unsigned long)dg_bt_overflow(bt, sizeof bt), &n, NULL);
#endif
    if (dg_exit_hook) dg_exit_hook();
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
#include <sys/resource.h>
static void (*dg_exit_hook)(void);
static __thread char* dg_so_lo; /* lowest address of this thread's stack */
static void dg_so_handler(int sig, siginfo_t* si, void* uc) {
    (void)uc;
    char* a = (char*)si->si_addr;
    if (dg_so_lo && a >= dg_so_lo - ((size_t)1 << 20) && a < dg_so_lo + ((size_t)128 << 10)) {
        fflush(stdout);
        ssize_t r = write(2, DG_SO_MSG, sizeof DG_SO_MSG - 1);
#ifdef DG_BT
        char bt[4096];
        r = write(2, bt, dg_bt_overflow(bt, sizeof bt));
#endif
        (void)r;
        if (dg_exit_hook) dg_exit_hook();
        _exit(101);
    }
    signal(sig, SIG_DFL); /* a real wild access: return and fault again with the default action */
}
static __thread _Alignas(16) char dg_so_altstack[(size_t)64 << 10]; /* static TLS: nothing to free */
static __thread stack_t dg_so_prev; /* what was registered before ours (a sanitizer's own, or none) */
static __thread int dg_so_installed; /* ours is registered and dg_so_prev is valid */
static void dg_stack_guard_thread(void) {
    if (dg_so_installed) return;
    stack_t ss;
    ss.ss_sp = dg_so_altstack;
    ss.ss_size = sizeof dg_so_altstack;
    ss.ss_flags = 0;
    dg_so_installed = sigaltstack(&ss, &dg_so_prev) == 0; /* on failure the guard is simply off for this thread */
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
/* worker threads only, as a pthread cleanup handler (normal return, pthread_exit, cancellation): a runtime that owns the
   previous altstack (ASan) unmaps whatever is registered when the thread dies, so hand it back; if that fails, disable ours */
static void dg_stack_guard_thread_end(void* unused) {
    (void)unused;
    if (!dg_so_installed) return;
    dg_so_installed = 0;
    if (sigaltstack(&dg_so_prev, NULL) != 0) {
        stack_t off;
        memset(&off, 0, sizeof off);
        off.ss_flags = SS_DISABLE;
        sigaltstack(&off, NULL);
    }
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
#if defined(__linux__)
    /* main thread: musl's pthread_getattr_np reports only the stack mapped so far (~124 KiB), not what may still grow,
       so the real fault lies ~8 MiB below `dg_so_lo` and was taken for a wild access (SIGSEGV, 139, not panic + 101).
       The limit is the rlimit: lower `dg_so_lo` to top - rlimit (a no-op on glibc, which already reports that). */
    pthread_attr_t at;
    void* lo = NULL;
    size_t len = 0;
    struct rlimit rl;
    if (pthread_getattr_np(pthread_self(), &at) == 0) {
        pthread_attr_getstack(&at, &lo, &len);
        pthread_attr_destroy(&at);
        if (lo && getrlimit(RLIMIT_STACK, &rl) == 0 && rl.rlim_cur != RLIM_INFINITY && (size_t)rl.rlim_cur > len &&
            (uintptr_t)lo + len > (uintptr_t)rl.rlim_cur)
            dg_so_lo = (char*)lo + len - (size_t)rl.rlim_cur;
    }
#endif
}
#else
static void dg_stack_guard_thread(void) {}
static void dg_stack_guard_thread_end(void* unused) { (void)unused; }
static void dg_stack_guard_init(void) {}
#endif
static _Noreturn DG_COLD void dg_panic_overflow(const char* L) { dg_panic_cstr_at(L, "tràn số nguyên"); }
static _Noreturn DG_COLD void dg_panic_div0(const char* L) { dg_panic_cstr_at(L, "chia cho 0"); }
static _Noreturn DG_COLD void dg_panic_cast(const char* L) { dg_panic_cstr_at(L, "chuyển kiểu không vừa"); }
static _Noreturn DG_COLD void dg_panic_oom(void) { dg_panic_cstr("hết bộ nhớ"); }

/* ---------------------------------------------------------------- memory */

#ifdef DG_ALLOC_CHECK
#define DG_COUNT(d) ((void)DG_ATOMIC_ADD(&dg_live_allocs, (d)))
#else
#define DG_COUNT(d) ((void)0)
#endif

#ifdef DG_ALLOC_BUDGET
static int64_t dg_alloc_left = DG_ALLOC_BUDGET;
#define DG_ALLOC_LIMIT(n) do { if (DG_ATOMIC_ADD(&dg_alloc_left, -(int64_t)(n)) < 0) dg_panic_oom(); } while (0)
#else
#define DG_ALLOC_LIMIT(n) ((void)0)
#endif

static void* dg_alloc(size_t n) {
    DG_ALLOC_LIMIT(n);
    void* p = malloc(n ? n : 1);
    if (!p) dg_panic_oom();
    DG_COUNT(1);
    return p;
}
static void* dg_realloc(void* p, size_t n) {
    DG_ALLOC_LIMIT(n);
    void* q = realloc(p, n ? n : 1);
    if (!q) dg_panic_oom();
    if (!p) DG_COUNT(1);
    return q;
}
static void dg_free(void* p) {
    if (p) { DG_COUNT(-1); free(p); }
}
static void* dg_reserve(void* data, int64_t* cap, int64_t len, int64_t more, size_t elsz) {
    int64_t max = (int64_t)((uint64_t)PTRDIFF_MAX / (elsz ? elsz : 1));
    if (more > max - len) dg_panic_oom();
    int64_t nc = *cap > max / 2 ? max : *cap * 2;
    if (nc < len + more) nc = len + more;
    *cap = nc;
    return dg_realloc(data, (size_t)nc * elsz);
}
static void* dg_grow(void* data, int64_t* cap, size_t elsz) {
    return dg_reserve(data, cap, *cap, *cap ? 1 : 4, elsz);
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
    if (extra <= sb->cap - sb->len) return;
    if (extra > (INT64_MAX >> 1) - sb->len) dg_panic_oom();
    int64_t need = sb->len + extra;
    int64_t nc = need <= 16 ? 16 : INT64_C(1) << (64 - __builtin_clzll((uint64_t)need - 1));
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
    char msg[128];
    int len = snprintf(msg, sizeof msg, "chỉ số ngoài phạm vi: %lld (độ dài %lld)", (long long)i, (long long)n);
    dg_panic_at(L, msg, len);
}
static inline int64_t dg_idx(int64_t i, int64_t n, const char* L) {
    if (i < 0 || i >= n) dg_panic_index(i, n, L);
    return i;
}
#ifndef DG_NO_CB_CATCH
static void dg_fr_drop_sb(void** sb) { dg_free(((dg_sb*)sb)->mem); }
#endif
static _Noreturn DG_COLD void dg_panic_sb(const char* L, dg_sb* sb) {
#ifndef DG_NO_CB_CATCH
    dg_frame message = { dg_fr_top, dg_fr_drop_sb, (void**)sb };
    dg_fr_top = &message;
#endif
    dg_panic_at(L, (const char*)(sb->mem + 2), sb->len);
}
static _Noreturn DG_COLD void dg_panic_boundary(int64_t i, const char* L) {
    char msg[128];
    int len = snprintf(msg, sizeof msg, "chỉ số không nằm ở ranh giới ký tự: %lld", (long long)i);
    dg_panic_at(L, msg, len);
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
static dg_str dg_str_concat(dg_str a, dg_str b, const char* L) {
    if (a.rc && a.rc != b.rc && a.ptr == (const char*)(a.rc + 2) && __atomic_load_n(a.rc, __ATOMIC_ACQUIRE) == 1
        && a.len + b.len <= a.rc[1]) {
        if (b.len > 0) memcpy((char*)a.ptr + a.len, b.ptr, (size_t)b.len);
        DG_ATOMIC_ADD(a.rc, 1);
        a.len += b.len;
        return a;
    }
    dg_loc_p = L;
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
static const int32_t* dg_uc_table(int which, size_t* n) { /* 0 letters, 1 upper, 2 lower */
/* unicode tables: scripts/gen_unicode.py */
static const int32_t dg_uc_alpha[][2] = {
    {65, 90}, {97, 122}, {170, 170}, {181, 181}, {186, 186}, {192, 214}, {216, 246}, {248, 705}, {710, 721}, {736, 740}, {748, 748}, {750, 750},
    {837, 837}, {867, 884}, {886, 887}, {890, 893}, {895, 895}, {902, 902}, {904, 906}, {908, 908}, {910, 929}, {931, 1013}, {1015, 1153},
    {1162, 1327}, {1329, 1366}, {1369, 1369}, {1376, 1416}, {1456, 1469}, {1471, 1471}, {1473, 1474}, {1476, 1477}, {1479, 1479}, {1488, 1514},
    {1519, 1522}, {1552, 1562}, {1568, 1623}, {1625, 1631}, {1646, 1747}, {1749, 1756}, {1761, 1768}, {1773, 1775}, {1786, 1788}, {1791, 1791},
    {1808, 1855}, {1869, 1969}, {1994, 2026}, {2036, 2037}, {2042, 2042}, {2048, 2071}, {2074, 2092}, {2112, 2136}, {2144, 2154}, {2160, 2183},
    {2185, 2191}, {2199, 2199}, {2208, 2249}, {2260, 2271}, {2275, 2281}, {2288, 2363}, {2365, 2380}, {2382, 2384}, {2389, 2403}, {2417, 2435},
    {2437, 2444}, {2447, 2448}, {2451, 2472}, {2474, 2480}, {2482, 2482}, {2486, 2489}, {2493, 2500}, {2503, 2504}, {2507, 2508}, {2510, 2510},
    {2519, 2519}, {2524, 2525}, {2527, 2531}, {2544, 2545}, {2556, 2556}, {2561, 2563}, {2565, 2570}, {2575, 2576}, {2579, 2600}, {2602, 2608},
    {2610, 2611}, {2613, 2614}, {2616, 2617}, {2622, 2626}, {2631, 2632}, {2635, 2636}, {2641, 2641}, {2649, 2652}, {2654, 2654}, {2672, 2677},
    {2689, 2691}, {2693, 2701}, {2703, 2705}, {2707, 2728}, {2730, 2736}, {2738, 2739}, {2741, 2745}, {2749, 2757}, {2759, 2761}, {2763, 2764},
    {2768, 2768}, {2784, 2787}, {2809, 2812}, {2817, 2819}, {2821, 2828}, {2831, 2832}, {2835, 2856}, {2858, 2864}, {2866, 2867}, {2869, 2873},
    {2877, 2884}, {2887, 2888}, {2891, 2892}, {2902, 2903}, {2908, 2909}, {2911, 2915}, {2929, 2929}, {2946, 2947}, {2949, 2954}, {2958, 2960},
    {2962, 2965}, {2969, 2970}, {2972, 2972}, {2974, 2975}, {2979, 2980}, {2984, 2986}, {2990, 3001}, {3006, 3010}, {3014, 3016}, {3018, 3020},
    {3024, 3024}, {3031, 3031}, {3072, 3084}, {3086, 3088}, {3090, 3112}, {3114, 3129}, {3133, 3140}, {3142, 3144}, {3146, 3148}, {3157, 3158},
    {3160, 3162}, {3164, 3165}, {3168, 3171}, {3200, 3203}, {3205, 3212}, {3214, 3216}, {3218, 3240}, {3242, 3251}, {3253, 3257}, {3261, 3268},
    {3270, 3272}, {3274, 3276}, {3285, 3286}, {3292, 3294}, {3296, 3299}, {3313, 3315}, {3328, 3340}, {3342, 3344}, {3346, 3386}, {3389, 3396},
    {3398, 3400}, {3402, 3404}, {3406, 3406}, {3412, 3415}, {3423, 3427}, {3450, 3455}, {3457, 3459}, {3461, 3478}, {3482, 3505}, {3507, 3515},
    {3517, 3517}, {3520, 3526}, {3535, 3540}, {3542, 3542}, {3544, 3551}, {3570, 3571}, {3585, 3642}, {3648, 3654}, {3661, 3661}, {3713, 3714},
    {3716, 3716}, {3718, 3722}, {3724, 3747}, {3749, 3749}, {3751, 3769}, {3771, 3773}, {3776, 3780}, {3782, 3782}, {3789, 3789}, {3804, 3807},
    {3840, 3840}, {3904, 3911}, {3913, 3948}, {3953, 3971}, {3976, 3991}, {3993, 4028}, {4096, 4150}, {4152, 4152}, {4155, 4159}, {4176, 4239},
    {4250, 4253}, {4256, 4293}, {4295, 4295}, {4301, 4301}, {4304, 4346}, {4348, 4680}, {4682, 4685}, {4688, 4694}, {4696, 4696}, {4698, 4701},
    {4704, 4744}, {4746, 4749}, {4752, 4784}, {4786, 4789}, {4792, 4798}, {4800, 4800}, {4802, 4805}, {4808, 4822}, {4824, 4880}, {4882, 4885},
    {4888, 4954}, {4992, 5007}, {5024, 5109}, {5112, 5117}, {5121, 5740}, {5743, 5759}, {5761, 5786}, {5792, 5866}, {5870, 5880}, {5888, 5907},
    {5919, 5939}, {5952, 5971}, {5984, 5996}, {5998, 6000}, {6002, 6003}, {6016, 6067}, {6070, 6088}, {6103, 6103}, {6108, 6108}, {6176, 6264},
    {6272, 6314}, {6320, 6389}, {6400, 6430}, {6432, 6443}, {6448, 6456}, {6480, 6509}, {6512, 6516}, {6528, 6571}, {6576, 6601}, {6656, 6683},
    {6688, 6750}, {6753, 6772}, {6823, 6823}, {6847, 6848}, {6860, 6862}, {6912, 6963}, {6965, 6979}, {6981, 6988}, {7040, 7081}, {7084, 7087},
    {7098, 7141}, {7143, 7153}, {7168, 7222}, {7245, 7247}, {7258, 7293}, {7296, 7306}, {7312, 7354}, {7357, 7359}, {7401, 7404}, {7406, 7411},
    {7413, 7414}, {7418, 7418}, {7424, 7615}, {7635, 7668}, {7680, 7957}, {7960, 7965}, {7968, 8005}, {8008, 8013}, {8016, 8023}, {8025, 8025},
    {8027, 8027}, {8029, 8029}, {8031, 8061}, {8064, 8116}, {8118, 8124}, {8126, 8126}, {8130, 8132}, {8134, 8140}, {8144, 8147}, {8150, 8155},
    {8160, 8172}, {8178, 8180}, {8182, 8188}, {8305, 8305}, {8319, 8319}, {8336, 8348}, {8450, 8450}, {8455, 8455}, {8458, 8467}, {8469, 8469},
    {8473, 8477}, {8484, 8484}, {8486, 8486}, {8488, 8488}, {8490, 8493}, {8495, 8505}, {8508, 8511}, {8517, 8521}, {8526, 8526}, {8544, 8584},
    {9398, 9449}, {11264, 11492}, {11499, 11502}, {11506, 11507}, {11520, 11557}, {11559, 11559}, {11565, 11565}, {11568, 11623}, {11631, 11631},
    {11648, 11670}, {11680, 11686}, {11688, 11694}, {11696, 11702}, {11704, 11710}, {11712, 11718}, {11720, 11726}, {11728, 11734}, {11736, 11742},
    {11744, 11775}, {11823, 11823}, {12293, 12295}, {12321, 12329}, {12337, 12341}, {12344, 12348}, {12353, 12438}, {12445, 12447}, {12449, 12538},
    {12540, 12543}, {12549, 12591}, {12593, 12686}, {12704, 12735}, {12784, 12799}, {13312, 19903}, {19968, 42124}, {42192, 42237}, {42240, 42508},
    {42512, 42527}, {42538, 42539}, {42560, 42606}, {42612, 42619}, {42623, 42735}, {42775, 42783}, {42786, 42888}, {42891, 42972}, {42993, 43013},
    {43015, 43047}, {43072, 43123}, {43136, 43203}, {43205, 43205}, {43250, 43255}, {43259, 43259}, {43261, 43263}, {43274, 43306}, {43312, 43346},
    {43360, 43388}, {43392, 43442}, {43444, 43455}, {43471, 43471}, {43488, 43503}, {43514, 43518}, {43520, 43574}, {43584, 43597}, {43616, 43638},
    {43642, 43710}, {43712, 43712}, {43714, 43714}, {43739, 43741}, {43744, 43759}, {43762, 43765}, {43777, 43782}, {43785, 43790}, {43793, 43798},
    {43808, 43814}, {43816, 43822}, {43824, 43866}, {43868, 43881}, {43888, 44010}, {44032, 55203}, {55216, 55238}, {55243, 55291}, {63744, 64109},
    {64112, 64217}, {64256, 64262}, {64275, 64279}, {64285, 64296}, {64298, 64310}, {64312, 64316}, {64318, 64318}, {64320, 64321}, {64323, 64324},
    {64326, 64433}, {64467, 64829}, {64848, 64911}, {64914, 64967}, {65008, 65019}, {65136, 65140}, {65142, 65276}, {65313, 65338}, {65345, 65370},
    {65382, 65470}, {65474, 65479}, {65482, 65487}, {65490, 65495}, {65498, 65500}, {65536, 65547}, {65549, 65574}, {65576, 65594}, {65596, 65597},
    {65599, 65613}, {65616, 65629}, {65664, 65786}, {65856, 65908}, {66176, 66204}, {66208, 66256}, {66304, 66335}, {66349, 66378}, {66384, 66426},
    {66432, 66461}, {66464, 66499}, {66504, 66511}, {66513, 66517}, {66560, 66717}, {66736, 66771}, {66776, 66811}, {66816, 66855}, {66864, 66915},
    {66928, 66938}, {66940, 66954}, {66956, 66962}, {66964, 66965}, {66967, 66977}, {66979, 66993}, {66995, 67001}, {67003, 67004}, {67008, 67059},
    {67072, 67382}, {67392, 67413}, {67424, 67431}, {67456, 67461}, {67463, 67504}, {67506, 67514}, {67584, 67589}, {67592, 67592}, {67594, 67637},
    {67639, 67640}, {67644, 67644}, {67647, 67669}, {67680, 67702}, {67712, 67742}, {67808, 67826}, {67828, 67829}, {67840, 67861}, {67872, 67897},
    {67904, 67929}, {67968, 68023}, {68030, 68031}, {68096, 68099}, {68101, 68102}, {68108, 68115}, {68117, 68119}, {68121, 68149}, {68192, 68220},
    {68224, 68252}, {68288, 68295}, {68297, 68324}, {68352, 68405}, {68416, 68437}, {68448, 68466}, {68480, 68497}, {68608, 68680}, {68736, 68786},
    {68800, 68850}, {68864, 68903}, {68938, 68965}, {68969, 68969}, {68975, 68997}, {69248, 69289}, {69291, 69292}, {69296, 69297}, {69314, 69319},
    {69370, 69372}, {69376, 69404}, {69415, 69415}, {69424, 69445}, {69488, 69505}, {69552, 69572}, {69600, 69622}, {69632, 69701}, {69745, 69749},
    {69760, 69816}, {69826, 69826}, {69840, 69864}, {69888, 69938}, {69956, 69959}, {69968, 70002}, {70006, 70006}, {70016, 70079}, {70081, 70084},
    {70094, 70095}, {70106, 70106}, {70108, 70108}, {70144, 70161}, {70163, 70196}, {70199, 70199}, {70206, 70209}, {70272, 70278}, {70280, 70280},
    {70282, 70285}, {70287, 70301}, {70303, 70312}, {70320, 70376}, {70400, 70403}, {70405, 70412}, {70415, 70416}, {70419, 70440}, {70442, 70448},
    {70450, 70451}, {70453, 70457}, {70461, 70468}, {70471, 70472}, {70475, 70476}, {70480, 70480}, {70487, 70487}, {70493, 70499}, {70528, 70537},
    {70539, 70539}, {70542, 70542}, {70544, 70581}, {70583, 70592}, {70594, 70594}, {70597, 70597}, {70599, 70602}, {70604, 70605}, {70609, 70609},
    {70611, 70611}, {70656, 70721}, {70723, 70725}, {70727, 70730}, {70751, 70753}, {70784, 70849}, {70852, 70853}, {70855, 70855}, {71040, 71093},
    {71096, 71102}, {71128, 71133}, {71168, 71230}, {71232, 71232}, {71236, 71236}, {71296, 71349}, {71352, 71352}, {71424, 71450}, {71453, 71466},
    {71488, 71494}, {71680, 71736}, {71840, 71903}, {71935, 71942}, {71945, 71945}, {71948, 71955}, {71957, 71958}, {71960, 71989}, {71991, 71992},
    {71995, 71996}, {71999, 72002}, {72096, 72103}, {72106, 72151}, {72154, 72159}, {72161, 72161}, {72163, 72164}, {72192, 72242}, {72245, 72254},
    {72272, 72343}, {72349, 72349}, {72368, 72440}, {72544, 72551}, {72640, 72672}, {72704, 72712}, {72714, 72758}, {72760, 72766}, {72768, 72768},
    {72818, 72847}, {72850, 72871}, {72873, 72886}, {72960, 72966}, {72968, 72969}, {72971, 73014}, {73018, 73018}, {73020, 73021}, {73023, 73025},
    {73027, 73027}, {73030, 73031}, {73056, 73061}, {73063, 73064}, {73066, 73102}, {73104, 73105}, {73107, 73110}, {73112, 73112}, {73136, 73179},
    {73440, 73462}, {73472, 73488}, {73490, 73530}, {73534, 73536}, {73648, 73648}, {73728, 74649}, {74752, 74862}, {74880, 75075}, {77712, 77808},
    {77824, 78895}, {78913, 78918}, {78944, 82938}, {82944, 83526}, {90368, 90414}, {92160, 92728}, {92736, 92766}, {92784, 92862}, {92880, 92909},
    {92928, 92975}, {92992, 92995}, {93027, 93047}, {93053, 93071}, {93504, 93548}, {93760, 93823}, {93856, 93880}, {93883, 93907}, {93952, 94026},
    {94031, 94087}, {94095, 94111}, {94176, 94177}, {94179, 94179}, {94192, 94198}, {94208, 101589}, {101631, 101662}, {101760, 101874},
    {110576, 110579}, {110581, 110587}, {110589, 110590}, {110592, 110882}, {110898, 110898}, {110928, 110930}, {110933, 110933}, {110948, 110951},
    {110960, 111355}, {113664, 113770}, {113776, 113788}, {113792, 113800}, {113808, 113817}, {113822, 113822}, {119808, 119892}, {119894, 119964},
    {119966, 119967}, {119970, 119970}, {119973, 119974}, {119977, 119980}, {119982, 119993}, {119995, 119995}, {119997, 120003}, {120005, 120069},
    {120071, 120074}, {120077, 120084}, {120086, 120092}, {120094, 120121}, {120123, 120126}, {120128, 120132}, {120134, 120134}, {120138, 120144},
    {120146, 120485}, {120488, 120512}, {120514, 120538}, {120540, 120570}, {120572, 120596}, {120598, 120628}, {120630, 120654}, {120656, 120686},
    {120688, 120712}, {120714, 120744}, {120746, 120770}, {120772, 120779}, {122624, 122654}, {122661, 122666}, {122880, 122886}, {122888, 122904},
    {122907, 122913}, {122915, 122916}, {122918, 122922}, {122928, 122989}, {123023, 123023}, {123136, 123180}, {123191, 123197}, {123214, 123214},
    {123536, 123565}, {123584, 123627}, {124112, 124139}, {124368, 124397}, {124400, 124400}, {124608, 124638}, {124640, 124661}, {124670, 124671},
    {124896, 124902}, {124904, 124907}, {124909, 124910}, {124912, 124926}, {124928, 125124}, {125184, 125251}, {125255, 125255}, {125259, 125259},
    {126464, 126467}, {126469, 126495}, {126497, 126498}, {126500, 126500}, {126503, 126503}, {126505, 126514}, {126516, 126519}, {126521, 126521},
    {126523, 126523}, {126530, 126530}, {126535, 126535}, {126537, 126537}, {126539, 126539}, {126541, 126543}, {126545, 126546}, {126548, 126548},
    {126551, 126551}, {126553, 126553}, {126555, 126555}, {126557, 126557}, {126559, 126559}, {126561, 126562}, {126564, 126564}, {126567, 126570},
    {126572, 126578}, {126580, 126583}, {126585, 126588}, {126590, 126590}, {126592, 126601}, {126603, 126619}, {126625, 126627}, {126629, 126633},
    {126635, 126651}, {127280, 127305}, {127312, 127337}, {127344, 127369}, {131072, 173791}, {173824, 178205}, {178208, 183981}, {183984, 191456},
    {191472, 192093}, {194560, 195101}, {196608, 201546}, {201552, 210041},
};
static const int32_t dg_uc_upper[][4] = {
    {97, 122, 1, -32}, {181, 181, 1, 743}, {224, 246, 1, -32}, {248, 254, 1, -32}, {255, 255, 1, 121}, {257, 303, 2, -1}, {305, 305, 1, -232},
    {307, 311, 2, -1}, {314, 328, 2, -1}, {331, 375, 2, -1}, {378, 382, 2, -1}, {383, 383, 1, -300}, {384, 384, 1, 195}, {387, 389, 2, -1},
    {392, 392, 1, -1}, {396, 396, 1, -1}, {402, 402, 1, -1}, {405, 405, 1, 97}, {409, 409, 1, -1}, {410, 410, 1, 163}, {411, 411, 1, 42561},
    {414, 414, 1, 130}, {417, 421, 2, -1}, {424, 424, 1, -1}, {429, 429, 1, -1}, {432, 432, 1, -1}, {436, 438, 2, -1}, {441, 441, 1, -1},
    {445, 445, 1, -1}, {447, 447, 1, 56}, {453, 453, 1, -1}, {454, 454, 1, -2}, {456, 456, 1, -1}, {457, 457, 1, -2}, {459, 459, 1, -1},
    {460, 460, 1, -2}, {462, 476, 2, -1}, {477, 477, 1, -79}, {479, 495, 2, -1}, {498, 498, 1, -1}, {499, 499, 1, -2}, {501, 501, 1, -1},
    {505, 543, 2, -1}, {547, 563, 2, -1}, {572, 572, 1, -1}, {575, 576, 1, 10815}, {578, 578, 1, -1}, {583, 591, 2, -1}, {592, 592, 1, 10783},
    {593, 593, 1, 10780}, {594, 594, 1, 10782}, {595, 595, 1, -210}, {596, 596, 1, -206}, {598, 599, 1, -205}, {601, 601, 1, -202},
    {603, 603, 1, -203}, {604, 604, 1, 42319}, {608, 608, 1, -205}, {609, 609, 1, 42315}, {611, 611, 1, -207}, {612, 612, 1, 42343},
    {613, 613, 1, 42280}, {614, 614, 1, 42308}, {616, 616, 1, -209}, {617, 617, 1, -211}, {618, 618, 1, 42308}, {619, 619, 1, 10743},
    {620, 620, 1, 42305}, {623, 623, 1, -211}, {625, 625, 1, 10749}, {626, 626, 1, -213}, {629, 629, 1, -214}, {637, 637, 1, 10727},
    {640, 640, 1, -218}, {642, 642, 1, 42307}, {643, 643, 1, -218}, {647, 647, 1, 42282}, {648, 648, 1, -218}, {649, 649, 1, -69},
    {650, 651, 1, -217}, {652, 652, 1, -71}, {658, 658, 1, -219}, {669, 669, 1, 42261}, {670, 670, 1, 42258}, {837, 837, 1, 84}, {881, 883, 2, -1},
    {887, 887, 1, -1}, {891, 893, 1, 130}, {940, 940, 1, -38}, {941, 943, 1, -37}, {945, 961, 1, -32}, {962, 962, 1, -31}, {963, 971, 1, -32},
    {972, 972, 1, -64}, {973, 974, 1, -63}, {976, 976, 1, -62}, {977, 977, 1, -57}, {981, 981, 1, -47}, {982, 982, 1, -54}, {983, 983, 1, -8},
    {985, 1007, 2, -1}, {1008, 1008, 1, -86}, {1009, 1009, 1, -80}, {1010, 1010, 1, 7}, {1011, 1011, 1, -116}, {1013, 1013, 1, -96},
    {1016, 1016, 1, -1}, {1019, 1019, 1, -1}, {1072, 1103, 1, -32}, {1104, 1119, 1, -80}, {1121, 1153, 2, -1}, {1163, 1215, 2, -1},
    {1218, 1230, 2, -1}, {1231, 1231, 1, -15}, {1233, 1327, 2, -1}, {1377, 1414, 1, -48}, {4304, 4346, 1, 3008}, {4349, 4351, 1, 3008},
    {5112, 5117, 1, -8}, {7296, 7296, 1, -6254}, {7297, 7297, 1, -6253}, {7298, 7298, 1, -6244}, {7299, 7300, 1, -6242}, {7301, 7301, 1, -6243},
    {7302, 7302, 1, -6236}, {7303, 7303, 1, -6181}, {7304, 7304, 1, 35266}, {7306, 7306, 1, -1}, {7545, 7545, 1, 35332}, {7549, 7549, 1, 3814},
    {7566, 7566, 1, 35384}, {7681, 7829, 2, -1}, {7835, 7835, 1, -59}, {7841, 7935, 2, -1}, {7936, 7943, 1, 8}, {7952, 7957, 1, 8},
    {7968, 7975, 1, 8}, {7984, 7991, 1, 8}, {8000, 8005, 1, 8}, {8017, 8023, 2, 8}, {8032, 8039, 1, 8}, {8048, 8049, 1, 74}, {8050, 8053, 1, 86},
    {8054, 8055, 1, 100}, {8056, 8057, 1, 128}, {8058, 8059, 1, 112}, {8060, 8061, 1, 126}, {8064, 8071, 1, 8}, {8080, 8087, 1, 8},
    {8096, 8103, 1, 8}, {8112, 8113, 1, 8}, {8115, 8115, 1, 9}, {8126, 8126, 1, -7205}, {8131, 8131, 1, 9}, {8144, 8145, 1, 8}, {8160, 8161, 1, 8},
    {8165, 8165, 1, 7}, {8179, 8179, 1, 9}, {8526, 8526, 1, -28}, {8560, 8575, 1, -16}, {8580, 8580, 1, -1}, {9424, 9449, 1, -26},
    {11312, 11359, 1, -48}, {11361, 11361, 1, -1}, {11365, 11365, 1, -10795}, {11366, 11366, 1, -10792}, {11368, 11372, 2, -1}, {11379, 11379, 1, -1},
    {11382, 11382, 1, -1}, {11393, 11491, 2, -1}, {11500, 11502, 2, -1}, {11507, 11507, 1, -1}, {11520, 11557, 1, -7264}, {11559, 11559, 1, -7264},
    {11565, 11565, 1, -7264}, {42561, 42605, 2, -1}, {42625, 42651, 2, -1}, {42787, 42799, 2, -1}, {42803, 42863, 2, -1}, {42874, 42876, 2, -1},
    {42879, 42887, 2, -1}, {42892, 42892, 1, -1}, {42897, 42899, 2, -1}, {42900, 42900, 1, 48}, {42903, 42921, 2, -1}, {42933, 42947, 2, -1},
    {42952, 42954, 2, -1}, {42957, 42971, 2, -1}, {42998, 42998, 1, -1}, {43859, 43859, 1, -928}, {43888, 43967, 1, -38864}, {65345, 65370, 1, -32},
    {66600, 66639, 1, -40}, {66776, 66811, 1, -40}, {66967, 66977, 1, -39}, {66979, 66993, 1, -39}, {66995, 67001, 1, -39}, {67003, 67004, 1, -39},
    {68800, 68850, 1, -64}, {68976, 68997, 1, -32}, {71872, 71903, 1, -32}, {93792, 93823, 1, -32}, {93883, 93907, 1, -27}, {125218, 125251, 1, -34},
};
static const int32_t dg_uc_lower[][4] = {
    {65, 90, 1, 32}, {192, 214, 1, 32}, {216, 222, 1, 32}, {256, 302, 2, 1}, {304, 304, 1, -199}, {306, 310, 2, 1}, {313, 327, 2, 1},
    {330, 374, 2, 1}, {376, 376, 1, -121}, {377, 381, 2, 1}, {385, 385, 1, 210}, {386, 388, 2, 1}, {390, 390, 1, 206}, {391, 391, 1, 1},
    {393, 394, 1, 205}, {395, 395, 1, 1}, {398, 398, 1, 79}, {399, 399, 1, 202}, {400, 400, 1, 203}, {401, 401, 1, 1}, {403, 403, 1, 205},
    {404, 404, 1, 207}, {406, 406, 1, 211}, {407, 407, 1, 209}, {408, 408, 1, 1}, {412, 412, 1, 211}, {413, 413, 1, 213}, {415, 415, 1, 214},
    {416, 420, 2, 1}, {422, 422, 1, 218}, {423, 423, 1, 1}, {425, 425, 1, 218}, {428, 428, 1, 1}, {430, 430, 1, 218}, {431, 431, 1, 1},
    {433, 434, 1, 217}, {435, 437, 2, 1}, {439, 439, 1, 219}, {440, 440, 1, 1}, {444, 444, 1, 1}, {452, 452, 1, 2}, {453, 453, 1, 1},
    {455, 455, 1, 2}, {456, 456, 1, 1}, {458, 458, 1, 2}, {459, 475, 2, 1}, {478, 494, 2, 1}, {497, 497, 1, 2}, {498, 500, 2, 1}, {502, 502, 1, -97},
    {503, 503, 1, -56}, {504, 542, 2, 1}, {544, 544, 1, -130}, {546, 562, 2, 1}, {570, 570, 1, 10795}, {571, 571, 1, 1}, {573, 573, 1, -163},
    {574, 574, 1, 10792}, {577, 577, 1, 1}, {579, 579, 1, -195}, {580, 580, 1, 69}, {581, 581, 1, 71}, {582, 590, 2, 1}, {880, 882, 2, 1},
    {886, 886, 1, 1}, {895, 895, 1, 116}, {902, 902, 1, 38}, {904, 906, 1, 37}, {908, 908, 1, 64}, {910, 911, 1, 63}, {913, 929, 1, 32},
    {931, 939, 1, 32}, {975, 975, 1, 8}, {984, 1006, 2, 1}, {1012, 1012, 1, -60}, {1015, 1015, 1, 1}, {1017, 1017, 1, -7}, {1018, 1018, 1, 1},
    {1021, 1023, 1, -130}, {1024, 1039, 1, 80}, {1040, 1071, 1, 32}, {1120, 1152, 2, 1}, {1162, 1214, 2, 1}, {1216, 1216, 1, 15}, {1217, 1229, 2, 1},
    {1232, 1326, 2, 1}, {1329, 1366, 1, 48}, {4256, 4293, 1, 7264}, {4295, 4295, 1, 7264}, {4301, 4301, 1, 7264}, {5024, 5103, 1, 38864},
    {5104, 5109, 1, 8}, {7305, 7305, 1, 1}, {7312, 7354, 1, -3008}, {7357, 7359, 1, -3008}, {7680, 7828, 2, 1}, {7838, 7838, 1, -7615},
    {7840, 7934, 2, 1}, {7944, 7951, 1, -8}, {7960, 7965, 1, -8}, {7976, 7983, 1, -8}, {7992, 7999, 1, -8}, {8008, 8013, 1, -8}, {8025, 8031, 2, -8},
    {8040, 8047, 1, -8}, {8072, 8079, 1, -8}, {8088, 8095, 1, -8}, {8104, 8111, 1, -8}, {8120, 8121, 1, -8}, {8122, 8123, 1, -74},
    {8124, 8124, 1, -9}, {8136, 8139, 1, -86}, {8140, 8140, 1, -9}, {8152, 8153, 1, -8}, {8154, 8155, 1, -100}, {8168, 8169, 1, -8},
    {8170, 8171, 1, -112}, {8172, 8172, 1, -7}, {8184, 8185, 1, -128}, {8186, 8187, 1, -126}, {8188, 8188, 1, -9}, {8486, 8486, 1, -7517},
    {8490, 8490, 1, -8383}, {8491, 8491, 1, -8262}, {8498, 8498, 1, 28}, {8544, 8559, 1, 16}, {8579, 8579, 1, 1}, {9398, 9423, 1, 26},
    {11264, 11311, 1, 48}, {11360, 11360, 1, 1}, {11362, 11362, 1, -10743}, {11363, 11363, 1, -3814}, {11364, 11364, 1, -10727}, {11367, 11371, 2, 1},
    {11373, 11373, 1, -10780}, {11374, 11374, 1, -10749}, {11375, 11375, 1, -10783}, {11376, 11376, 1, -10782}, {11378, 11378, 1, 1},
    {11381, 11381, 1, 1}, {11390, 11391, 1, -10815}, {11392, 11490, 2, 1}, {11499, 11501, 2, 1}, {11506, 11506, 1, 1}, {42560, 42604, 2, 1},
    {42624, 42650, 2, 1}, {42786, 42798, 2, 1}, {42802, 42862, 2, 1}, {42873, 42875, 2, 1}, {42877, 42877, 1, -35332}, {42878, 42886, 2, 1},
    {42891, 42891, 1, 1}, {42893, 42893, 1, -42280}, {42896, 42898, 2, 1}, {42902, 42920, 2, 1}, {42922, 42922, 1, -42308}, {42923, 42923, 1, -42319},
    {42924, 42924, 1, -42315}, {42925, 42925, 1, -42305}, {42926, 42926, 1, -42308}, {42928, 42928, 1, -42258}, {42929, 42929, 1, -42282},
    {42930, 42930, 1, -42261}, {42931, 42931, 1, 928}, {42932, 42946, 2, 1}, {42948, 42948, 1, -48}, {42949, 42949, 1, -42307},
    {42950, 42950, 1, -35384}, {42951, 42953, 2, 1}, {42955, 42955, 1, -42343}, {42956, 42970, 2, 1}, {42972, 42972, 1, -42561}, {42997, 42997, 1, 1},
    {65313, 65338, 1, 32}, {66560, 66599, 1, 40}, {66736, 66771, 1, 40}, {66928, 66938, 1, 39}, {66940, 66954, 1, 39}, {66956, 66962, 1, 39},
    {66964, 66965, 1, 39}, {68736, 68786, 1, 64}, {68944, 68965, 1, 32}, {71840, 71871, 1, 32}, {93760, 93791, 1, 32}, {93856, 93880, 1, 27},
    {125184, 125217, 1, 34},
};
/* end of unicode tables */
    if (which == 0) { *n = sizeof dg_uc_alpha / sizeof dg_uc_alpha[0]; return &dg_uc_alpha[0][0]; }
    if (which == 1) { *n = sizeof dg_uc_upper / sizeof dg_uc_upper[0]; return &dg_uc_upper[0][0]; }
    *n = sizeof dg_uc_lower / sizeof dg_uc_lower[0];
    return &dg_uc_lower[0][0];
}
/* Index of the first row whose last code point is >= c, or `n`. */
static size_t dg_uc_row(const int32_t* rows, size_t n, size_t width, uint32_t c) {
    size_t lo = 0, hi = n;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        if ((uint32_t)rows[mid * width + 1] < c) lo = mid + 1; else hi = mid;
    }
    return lo;
}
static bool dg_char_is_alpha(uint32_t c) {
    if (c < 0x80) return (c | 0x20) >= 'a' && (c | 0x20) <= 'z';
    size_t n;
    const int32_t* t = dg_uc_table(0, &n);
    size_t r = dg_uc_row(t, n, 2, c);
    return r < n && c >= (uint32_t)t[r * 2];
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
#if defined(__linux__)
#include <sys/random.h>
#elif defined(__wasi__)
#include <wasi/api.h>
#endif
#define DG_DWORDS(n) (((n) + 63) >> 6)
#define DG_DDEAD(d, i) ((d)->dead && ((d)->dead[(i) >> 6] >> ((i) & 63) & 1))
static uint64_t dg_hash_k0;
static uint64_t dg_hash_k1;
static int dg_hash_ready;
static DG_COLD void dg_hash_seed(void) {
    int none = 0;
    if (!__atomic_compare_exchange_n(&dg_hash_ready, &none, 1, false, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) {
        while (__atomic_load_n(&dg_hash_ready, __ATOMIC_ACQUIRE) != 2) {}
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
        k[1] = (uint64_t)(uintptr_t)&dg_hash_ready * UINT64_C(0xBF58476D1CE4E5B9) ^ (uint64_t)time(NULL) << 20;
    }
    dg_hash_k0 = k[0];
    dg_hash_k1 = k[1] | 1;
    __atomic_store_n(&dg_hash_ready, 2, __ATOMIC_RELEASE);
}
static inline void dg_hash_init(void) {
    if (__atomic_load_n(&dg_hash_ready, __ATOMIC_ACQUIRE) != 2) dg_hash_seed();
}
static inline uint64_t dg_hash_int(uint64_t x) {
    unsigned __int128 p = (unsigned __int128)(x ^ dg_hash_k0) * dg_hash_k1;
    return (uint64_t)p ^ (uint64_t)(p >> 64);
}
#define DG_ROTL(x, b) (((x) << (b)) | ((x) >> (64 - (b))))
#define DG_SIP_ROUND do { \
    v0 += v1; v1 = DG_ROTL(v1, 13); v1 ^= v0; v0 = DG_ROTL(v0, 32); \
    v2 += v3; v3 = DG_ROTL(v3, 16); v3 ^= v2; \
    v0 += v3; v3 = DG_ROTL(v3, 21); v3 ^= v0; \
    v2 += v1; v1 = DG_ROTL(v1, 17); v1 ^= v2; v2 = DG_ROTL(v2, 32); \
} while (0)
static uint64_t dg_siphash13(const unsigned char* p, int64_t n, uint64_t k0, uint64_t k1) {
    uint64_t v0 = k0 ^ UINT64_C(0x736f6d6570736575), v1 = k1 ^ UINT64_C(0x646f72616e646f6d);
    uint64_t v2 = k0 ^ UINT64_C(0x6c7967656e657261), v3 = k1 ^ UINT64_C(0x7465646279746573);
    uint64_t last = (uint64_t)n << 56, m;
    for (; n >= 8; p += 8, n -= 8) {
        memcpy(&m, p, 8);
        v3 ^= m; DG_SIP_ROUND; v0 ^= m;
    }
    for (int64_t i = 0; i < n; i++) last |= (uint64_t)p[i] << (8 * i);
    v3 ^= last; DG_SIP_ROUND; v0 ^= last;
    v2 ^= 0xff;
    DG_SIP_ROUND; DG_SIP_ROUND; DG_SIP_ROUND;
    return v0 ^ v1 ^ v2 ^ v3;
}
static uint64_t dg_hash_str(dg_str s) {
    return dg_siphash13((const unsigned char*)s.ptr, s.len, dg_hash_k0, dg_hash_k1);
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

#ifdef _WIN32
#define DG_LOCK_OUT() _lock_file(stdout)
#define DG_UNLOCK_OUT() _unlock_file(stdout)
#elif defined(__wasm__)
#define DG_LOCK_OUT() ((void)0)
#define DG_UNLOCK_OUT() ((void)0)
#else
#define DG_LOCK_OUT() flockfile(stdout)
#define DG_UNLOCK_OUT() funlockfile(stdout)
#endif
static void dg_print_str(dg_str s) {
    DG_LOCK_OUT();
    if (s.len > 0) fwrite(s.ptr, 1, (size_t)s.len, stdout);
    fputc('\n', stdout);
    DG_UNLOCK_OUT();
}
static _Noreturn void dg_panic_str(dg_str s, const char* L) { dg_panic_at(L, s.ptr, s.len); }

/* ---------------------------------------------------------------- C FFI */

static inline void* dg_nonnull(void* p, const char* L) {
    if (!p) dg_panic_cstr_at(L, "con trỏ null");
    return p;
}
static void dg_c_sees_all(dg_str s, const char* L) {
    if (s.len > 0 && memchr(s.ptr, 0, (size_t)s.len)) dg_panic_cstr_at(L, "chuỗi truyền cho C có byte 0: C chỉ thấy phần trước nó; dữ liệu nhị phân thì truyền `ptr[u8]` kèm độ dài");
}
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

#if !defined(_WIN32) && !defined(__wasm__)
#include <errno.h>
#include <pthread.h>
#include <signal.h>
enum { DG_GROUPS = 1024, DG_GROUP_STARTING = -1, DG_GROUP_HIT = -100 };
static int dg_groups[DG_GROUPS];
static int dg_group_die;
static void (*dg_group_quiet)(int);
static struct sigaction dg_group_old[4];
static pthread_once_t dg_group_once = PTHREAD_ONCE_INIT;
static bool dg_groups_forward(int sig) {
    int e = errno;
    bool starting = false;
    for (int i = 0; i < DG_GROUPS; i++) {
        int v = __atomic_load_n(&dg_groups[i], __ATOMIC_ACQUIRE);
        if (v == DG_GROUP_STARTING && __atomic_compare_exchange_n(&dg_groups[i], &v, DG_GROUP_HIT - sig, false, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) v = DG_GROUP_HIT;
        if (v > 0) kill(-v, sig);
        else if (v <= DG_GROUP_HIT) starting = true;
    }
    errno = e;
    return starting;
}
static void dg_die_by(int sig) {
    if (dg_exit_hook) dg_exit_hook();
    signal(sig, SIG_DFL);
    raise(sig);
}
static void dg_groups_die(int sig) {
    __atomic_store_n(&dg_group_die, sig, __ATOMIC_RELEASE);
    if (!dg_groups_forward(sig)) dg_die_by(sig);
}
static int dg_group_index(int sig) { return sig == SIGINT ? 0 : sig == SIGQUIT ? 1 : sig == SIGHUP ? 2 : 3; }
static void dg_group_signal(int sig, siginfo_t* info, void* ctx) {
    struct sigaction* old = &dg_group_old[dg_group_index(sig)];
    if (old->sa_handler == SIG_DFL) { dg_groups_die(sig); return; }
    dg_groups_forward(sig);
    if (old->sa_flags & SA_SIGINFO) old->sa_sigaction(sig, info, ctx);
    else old->sa_handler(sig);
}
static void dg_group_install(void) {
    int sigs[4] = { SIGINT, SIGQUIT, SIGHUP, SIGTERM };
    for (int i = 0; i < 4; i++) {
        struct sigaction* old = &dg_group_old[i];
        if (sigaction(sigs[i], NULL, old) != 0) continue;
        if (old->sa_handler == SIG_IGN || (dg_group_quiet && old->sa_handler == dg_group_quiet)) continue;
        struct sigaction a;
        memset(&a, 0, sizeof a);
        a.sa_sigaction = dg_group_signal;
        a.sa_flags = SA_RESTART | SA_SIGINFO;
        sigaction(sigs[i], &a, NULL);
    }
}
static int dg_group_reserve(void) {
    pthread_once(&dg_group_once, dg_group_install);
    for (int i = 0; i < DG_GROUPS; i++) {
        int none = 0;
        if (__atomic_compare_exchange_n(&dg_groups[i], &none, DG_GROUP_STARTING, false, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED)) return i;
    }
    return -1;
}
static void dg_group_set(int slot, int pid) {
    if (slot < 0) return;
    int was = __atomic_exchange_n(&dg_groups[slot], pid, __ATOMIC_ACQ_REL);
    if (was > DG_GROUP_HIT) return;
    if (pid > 0) kill(-pid, DG_GROUP_HIT - was);
    int die = __atomic_load_n(&dg_group_die, __ATOMIC_ACQUIRE);
    if (die) dg_die_by(die);
}
#endif

/* ---------------------------------------------------------------- std.thread (DG_THREADS) */

#ifdef DG_THREADS
#ifdef __wasm__
typedef char dg_mutex;
typedef char dg_cond;
typedef char dg_os_thread;
#define DG_MUTEX_INIT 0
#define DG_COND_INIT 0
static void dg_mutex_init(dg_mutex* m) { (void)m; }
static void dg_mutex_destroy(dg_mutex* m) { (void)m; }
static void dg_lock(dg_mutex* m) { (void)m; }
static bool dg_trylock(dg_mutex* m) { (void)m; return true; }
static void dg_unlock(dg_mutex* m) { (void)m; }
static void dg_cond_init(dg_cond* c) { (void)c; }
static void dg_cond_destroy(dg_cond* c) { (void)c; }
static void dg_cond_wait(dg_cond* c, dg_mutex* m) { (void)c; (void)m; dg_panic_cstr("bế tắc: wasm32 chỉ có một thread"); }
static void dg_cond_broadcast(dg_cond* c) { (void)c; }
static void dg_cond_signal(dg_cond* c) { (void)c; }
#elif defined(_WIN32)
typedef SRWLOCK dg_mutex;
typedef CONDITION_VARIABLE dg_cond;
typedef HANDLE dg_os_thread;
#define DG_MUTEX_INIT SRWLOCK_INIT
#define DG_COND_INIT CONDITION_VARIABLE_INIT
static void dg_mutex_init(dg_mutex* m) { InitializeSRWLock(m); }
static void dg_mutex_destroy(dg_mutex* m) { (void)m; }
static void dg_lock(dg_mutex* m) { AcquireSRWLockExclusive(m); }
static bool dg_trylock(dg_mutex* m) { return TryAcquireSRWLockExclusive(m) != 0; }
static void dg_unlock(dg_mutex* m) { ReleaseSRWLockExclusive(m); }
static void dg_cond_init(dg_cond* c) { InitializeConditionVariable(c); }
static void dg_cond_destroy(dg_cond* c) { (void)c; }
static void dg_cond_wait(dg_cond* c, dg_mutex* m) { SleepConditionVariableSRW(c, m, INFINITE, 0); }
static void dg_cond_broadcast(dg_cond* c) { WakeAllConditionVariable(c); }
static void dg_cond_signal(dg_cond* c) { WakeConditionVariable(c); }
#else
#include <pthread.h>
typedef pthread_mutex_t dg_mutex;
typedef pthread_cond_t dg_cond;
typedef pthread_t dg_os_thread;
#define DG_MUTEX_INIT PTHREAD_MUTEX_INITIALIZER
#define DG_COND_INIT PTHREAD_COND_INITIALIZER
static void dg_mutex_init(dg_mutex* m) { pthread_mutex_init(m, NULL); }
static void dg_mutex_destroy(dg_mutex* m) { pthread_mutex_destroy(m); }
static void dg_lock(dg_mutex* m) { pthread_mutex_lock(m); }
static bool dg_trylock(dg_mutex* m) { return pthread_mutex_trylock(m) == 0; }
static void dg_unlock(dg_mutex* m) { pthread_mutex_unlock(m); }
static void dg_cond_init(dg_cond* c) { pthread_cond_init(c, NULL); }
static void dg_cond_destroy(dg_cond* c) { pthread_cond_destroy(c); }
static void dg_cond_wait(dg_cond* c, dg_mutex* m) { pthread_cond_wait(c, m); }
static void dg_cond_broadcast(dg_cond* c) { pthread_cond_broadcast(c); }
static void dg_cond_signal(dg_cond* c) { pthread_cond_signal(c); }
#endif

#ifdef DG_PYEXT
#define DG_EXEC_OWN
#else
#define DG_EXEC_OWN _Thread_local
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
    char* origin;
    struct dg_thread* next;
} dg_thread;
typedef struct dg_scope {
    dg_thread* threads;
#ifndef DG_NO_CB_CATCH
    dg_frame fr;
#endif
} dg_scope;

#ifdef DG_BT
static char* dg_bt_snapshot(const char* L) {
    dg_bt_site_v = NULL;
    char b[4096];
    dg_bt_fmt(b, sizeof b, L, "  tạo từ ");
    size_t n = strlen(b) + 1;
    char* s = (char*)dg_alloc(n);
    memcpy(s, b, n);
    return s;
}
#endif
static void dg_thread_origin(const char* origin) {
#ifdef DG_BT
    dg_bt_origin = origin;
#else
    (void)origin;
#endif
}
#ifdef __wasm__
static bool dg_os_start(dg_thread* t) { (void)t; return false; }
static void dg_os_join(dg_thread* t) { (void)t; }
#elif defined(_WIN32)
static DWORD WINAPI dg_thread_main(LPVOID t) { dg_thread_origin(((dg_thread*)t)->origin); dg_stack_guard_thread(); ((dg_thread*)t)->run((dg_thread*)t); return 0; }
static bool dg_os_start(dg_thread* t) { t->os = CreateThread(NULL, 0, dg_thread_main, t, 0, NULL); return t->os != NULL; }
static void dg_os_join(dg_thread* t) { WaitForSingleObject(t->os, INFINITE); CloseHandle(t->os); }
#else
static void* dg_thread_main(void* t) {
    dg_thread_origin(((dg_thread*)t)->origin);
    dg_stack_guard_thread();
    pthread_cleanup_push(dg_stack_guard_thread_end, NULL);
    ((dg_thread*)t)->run((dg_thread*)t);
    pthread_cleanup_pop(1);
    return NULL;
}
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
static dg_thread* dg_scope_start(dg_scope* s, dg_fn f, dg_clo* clo, size_t ressz, void (*run)(dg_thread*), void (*drop)(void*)) {
    dg_thread* t = (dg_thread*)dg_alloc(sizeof *t);
    memset(t, 0, sizeof *t);
    t->f = f;
    t->clo = clo;
    t->f.env = NULL;
    if (f.envn > 0) {
        t->f.env = (void**)dg_realloc_n(NULL, f.envn, sizeof(void*));
        memcpy(t->f.env, f.env, (size_t)f.envn * sizeof(void*));
    }
    t->res = dg_alloc(ressz);
    memset(t->res, 0, ressz);
    t->run = run;
    t->drop = drop;
#ifdef DG_BT
    t->origin = dg_bt_snapshot(dg_bt_site_v ? dg_bt_site_v : dg_loc_p);
#endif
    t->next = s->threads;
    s->threads = t;
    if (!dg_os_start(t)) {
        t->joined = true;
        dg_panic_cstr("không tạo được thread");
    }
    return t;
}
static dg_thread* dg_scope_spawn(dg_scope* s, dg_fn f, size_t ressz, void (*run)(dg_thread*), void (*drop)(void*)) {
    return dg_scope_start(s, f, NULL, ressz, run, drop);
}
static dg_thread* dg_scope_spawn_clo(dg_scope* s, dg_clo* c, size_t ressz, void (*run)(dg_thread*), void (*drop)(void*)) {
    dg_fn f = { c->code, c->env, c->envn };
    return dg_scope_start(s, f, c, ressz, run, drop);
}
static void* dg_thread_join(dg_thread* t) {
    if (!t->joined) { dg_os_join(t); t->joined = true; }
    return t->res;
}
static void dg_scope_join(dg_scope* s) {
    for (dg_thread* t = s->threads; t; t = t->next) dg_thread_join(t);
    while (s->threads) {
        dg_thread* t = s->threads;
        s->threads = t->next;
        if (t->drop) t->drop(t->res);
        dg_free(t->res);
        dg_free(t->f.env);
        if (t->clo) dg_drop_clo(&t->clo);
        dg_free(t->origin);
        dg_free(t);
    }
}
#ifndef DG_NO_CB_CATCH
static void dg_scope_abandon(void** s) { dg_scope_join((dg_scope*)s); }
#endif
static void dg_scope_begin(dg_scope* s) {
    s->threads = NULL;
#ifndef DG_NO_CB_CATCH
    s->fr = (dg_frame){ dg_fr_top, dg_scope_abandon, (void**)s };
    dg_fr_top = &s->fr;
#endif
}
static void dg_scope_end(dg_scope* s) {
#ifndef DG_NO_CB_CATCH
    dg_fr_top = s->fr.prev;
#endif
    dg_scope_join(s);
}
static void dg_fmt_jh(dg_sb* sb, dg_thread* const* v) { (void)v; dg_sb_lit(sb, "thread.JoinHandle", 17); }

/* Unbounded FIFO of `elsz`-byte values (ring buffer); shared by every Sender/Receiver end. */
static void dg_task_wake(void* t);
static void dg_wake(void* t);
static void dg_group_done(void* g);
static void dg_group_release(void* g);
struct dg_inbox;
static void dg_jobs_add(struct dg_inbox* in, int64_t jobs, int64_t threads);
static _Thread_local bool dg_job_parks;
static _Thread_local struct dg_inbox* dg_job_in;
typedef struct dg_chan {
    dg_mutex m;
    dg_cond c;
    int64_t refs; /* atomic: every Sender and Receiver end */
    int64_t senders; /* live Sender ends; guarded by m */
    int64_t parked;
    struct dg_inbox* parked_in;
    int64_t exec;
    char* buf;
    int64_t head, len, cap;
    void* waiter; /* async: task to wake on send */
    void* group;  /* async: group notified on send */
    void* task;   /* async: the unfinished task that will send the value (cancellation) */
    int64_t timer; /* async: position + 1 in the timer heap, 0 = no timer */
    struct dg_chan* net_next;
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
static bool dg_task_stopped(const void* t);
static void dg_chan_send(dg_chan* c, const void* v) {
    dg_lock(&c->m);
    if (c->task && dg_task_stopped(c->task)) {
        c->task = NULL;
        dg_unlock(&c->m);
        return;
    }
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
    if (wk) dg_wake(wk);
    dg_unlock(&c->m);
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
static bool dg_chan_next(dg_chan* c, void* out) {
    bool parks = dg_job_parks, parked = false;
    dg_job_parks = false;
    dg_lock(&c->m);
    if (parks && c->len == 0 && c->senders > 0) {
        parked = true;
        c->parked++;
        c->parked_in = dg_job_in;
        dg_jobs_add(dg_job_in, -1, 0);
    }
    while (c->len == 0 && c->senders > 0) dg_cond_wait(&c->c, &c->m);
    bool ok = c->len > 0;
    if (ok) dg_chan_take(c, out);
    if (ok && parked && c->parked > 0) c->parked--;
    else if (ok && parks) dg_jobs_add(dg_job_in, -1, 0);
    dg_unlock(&c->m);
    return ok;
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
    if (c->group) dg_group_release(c->group);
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
        if (c->parked > 0) dg_jobs_add(c->parked_in, c->parked, 0);
        c->parked = 0;
        wk = c->waiter; /* an async waiter retries and reports the closed channel (dg_task_wait) */
        c->waiter = NULL;
    }
    if (wk) dg_wake(wk);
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
    struct dg_exec* home;
    bool (*poll)(dg_clo*); /* per backend calling convention */
    struct dg_task* next;  /* ready queue link */
    struct dg_task* rnext; /* remote wake list link (see dg_wake) */
    bool queued;
    bool eager;             /* running its first poll, inside the caller's call stack */
    bool cancelled;         /* resumed only to unwind: `dg_task_cancelled()` */
    uint8_t mark;           /* 1 = running when the panic hit, 2 = cancelled */
    struct dg_group* grp;
    struct dg_task *gprev, *gnext, *parent;
    struct dg_task *aprev, *anext;
    struct dg_group* groups;
    struct dg_guard* guard;
    dg_chan* waiting;      /* future this task is suspended on */
#ifdef DG_BT
    const char* bt_fn;
#endif
    const char* at;
} dg_task;
typedef struct dg_guard {
    int64_t refs;
    struct dg_guard* outer;
    dg_task* root;
} dg_guard;
typedef struct dg_group {
    int64_t refs;
    int64_t pending;
    dg_task* waiter;
    dg_task* owner;
    struct dg_group* up;
    dg_task* children;
} dg_group;
typedef struct { int64_t at, seq; dg_chan* c; int64_t fd; void* wait; } dg_timer;
typedef struct dg_parked { int64_t key; dg_chan* c; struct dg_parked *prev, *next; } dg_parked;

typedef struct dg_exec {
    dg_task *cur, *suspended, *ready, *ready_last;
    dg_chan* main_rx;
    bool on, main, closing, catch_next, apart_next;
    struct dg_inbox* in;
    int64_t id, end_key;
    uint32_t seat;
    dg_timer* timers;
    int64_t ntimers, captimers, timer_seq;
    int64_t now;
    int64_t turned;
} dg_exec;
static _Thread_local dg_exec dg_x = { .now = -1, .turned = -1 };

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
static void dg_task_wake(void* p) {
    dg_task* t = (dg_task*)p;
    if (!t || t->queued) return;
    dg_exec* x = t->home;
    if (x->closing) return;
    t->queued = true;
    t->next = NULL;
    if (x->ready_last) x->ready_last->next = t; else x->ready = t;
    x->ready_last = t;
}
typedef struct dg_job {
    dg_clo* clo;
    void (*run)(dg_clo*);
    dg_chan* (*loop)(dg_clo*);
    struct dg_inbox* home;
    int64_t end_key;
    bool caught;
    char* origin;
    struct dg_job* next;
} dg_job;
static dg_mutex dg_rmx = DG_MUTEX_INIT;
static dg_cond dg_job_cv = DG_COND_INIT;
static dg_cond dg_job_end = DG_COND_INIT;
static dg_job *dg_job_head, *dg_job_tail;
static int64_t dg_jobs_queued, dg_job_threads, dg_job_idle, dg_job_limit = 64;
static int64_t dg_execs_stuck, dg_jobs_busy, dg_execs = 1;
static int64_t dg_exec_last = 1;
static uint32_t dg_seat_last = 1;
#if !defined(_WIN32) && !defined(__wasm__)
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#endif
typedef struct dg_inbox {
    dg_task* woken;
    int64_t jobs, refs, sources;
    int64_t* posted;
    int64_t nposted, capposted;
    bool up, stuck;
    int sent;
#ifdef _WIN32
    HANDLE event, port;
#elif !defined(__wasm__)
    int pipe[2];
#endif
} dg_inbox;
static dg_inbox dg_main_in = { .refs = 1 };
static void dg_wk_net_init(dg_inbox* in);
static void dg_exec_main(void) {
    dg_x.on = dg_x.main = true;
    dg_x.in = &dg_main_in;
    dg_x.id = dg_x.seat = 1;
}
static void dg_wk_signal(dg_inbox* in) {
    if (__atomic_exchange_n(&in->sent, 1, __ATOMIC_ACQ_REL)) return;
#ifdef _WIN32
    bool sent = in->port ? PostQueuedCompletionStatus(in->port, 0, 0, NULL) : SetEvent(in->event);
#elif !defined(__wasm__)
    int e = errno;
    bool sent = write(in->pipe[1], "", 1) == 1;
    errno = e;
#else
    bool sent = true;
#endif
    if (!sent) __atomic_store_n(&in->sent, 0, __ATOMIC_RELEASE);
}
static void dg_wk_poke(dg_inbox* in) {
    if (in->stuck) { in->stuck = false; dg_execs_stuck--; }
    if (in->up) dg_wk_signal(in);
}
static void dg_wk_init(dg_inbox* in) {
#ifdef __wasm__
    return;
#endif
    if (in->up) return;
#ifdef _WIN32
    dg_wk_net_init(in);
    if (!in->port) in->event = CreateEventW(NULL, FALSE, FALSE, NULL);
    if (!in->port && !in->event) dg_panic_cstr("không tạo được event cho vòng lặp async");
#elif !defined(__wasm__)
    if (pipe(in->pipe) != 0) dg_panic_cstr("không tạo được pipe cho vòng lặp async");
    for (int i = 0; i < 2; i++) {
        fcntl(in->pipe[i], F_SETFD, FD_CLOEXEC);
        fcntl(in->pipe[i], F_SETFL, O_NONBLOCK);
    }
    dg_wk_net_init(in);
#endif
    dg_lock(&dg_rmx);
    in->up = true;
    dg_unlock(&dg_rmx);
}
static dg_inbox* dg_inbox_new(void) {
    dg_inbox* in = (dg_inbox*)calloc(1, sizeof *in);
    if (!in) dg_panic_oom();
    in->refs = 1;
    dg_wk_init(in);
    return in;
}
static void dg_inbox_release(dg_inbox* in) {
    dg_lock(&dg_rmx);
    bool last = --in->refs == 0;
    dg_unlock(&dg_rmx);
    if (!last || in == &dg_main_in) return;
#ifdef _WIN32
    CloseHandle(in->port ? in->port : in->event);
#elif !defined(__wasm__)
    close(in->pipe[0]);
    close(in->pipe[1]);
#endif
    free(in->posted);
    free(in);
}
static void dg_wk_drain(dg_inbox* in) {
#if !defined(_WIN32) && !defined(__wasm__)
    char b[64];
    while (read(in->pipe[0], b, sizeof b) == (ssize_t)sizeof b) {}
#endif
    __atomic_exchange_n(&in->sent, 0, __ATOMIC_ACQ_REL);
}
static void dg_job_park(void) { dg_job_parks = true; }
static void dg_exec_only(void) {
    if (!dg_x.on) {
        dg_panic_cstr("không gọi được `async fn` / `task.sleep_ms` / socket từ trong thread: executor chỉ chạy trên thread của `main` và của `task.on_threads`");
    }
}
static void dg_main_only(void) {
    dg_exec_only();
    if (!dg_x.main) dg_panic_cstr("tiến trình con, DTLS, tín hiệu và bàn phím chỉ dùng được trên thread của `main`, không dùng được trong `task.on_threads`");
}
static dg_chan* dg_future_new(size_t elsz) {
    dg_chan* c = dg_chan_new(elsz, NULL);
    c->exec = dg_x.id;
    return c;
}
static void dg_future_mine(const dg_chan* c, const char* at) {
    if (c->exec && c->exec != dg_x.id) dg_panic_cstr_at(at, "task này thuộc một thread khác: chỉ `await` được trên thread đã gọi nó");
}
static void dg_wake(void* p) {
    dg_task* t = (dg_task*)p;
    if (t->home == &dg_x) { dg_task_wake(t); return; }
    dg_inbox* in = t->home->in;
    dg_lock(&dg_rmx);
    t->rnext = in->woken;
    in->woken = t;
    dg_wk_poke(in);
    dg_unlock(&dg_rmx);
}
static void dg_source_add(dg_inbox* in) {
    dg_wk_init(in);
    dg_lock(&dg_rmx);
    in->sources++;
    dg_unlock(&dg_rmx);
}
static void dg_key_post(dg_inbox* in, int64_t key, int64_t ended) {
    dg_lock(&dg_rmx);
    in->sources -= ended;
    bool known = false;
    for (int64_t i = 0; i < in->nposted && !known; i++) known = in->posted[i] == key;
    if (!known) {
        if (in->nposted == in->capposted) {
            in->capposted = in->capposted ? in->capposted * 2 : 16;
            in->posted = (int64_t*)realloc(in->posted, (size_t)in->capposted * sizeof *in->posted);
            if (!in->posted) dg_panic_oom();
        }
        in->posted[in->nposted++] = key;
        dg_wk_poke(in);
    }
    dg_unlock(&dg_rmx);
}
static void dg_job_done(dg_inbox* in) {
    if (in->jobs == 0) {
        dg_cond_broadcast(&dg_job_end);
        dg_wk_poke(in);
    }
    if (dg_execs_stuck == dg_execs && dg_jobs_busy == 0) dg_wk_poke(&dg_main_in);
}
static void dg_jobs_add(dg_inbox* in, int64_t jobs, int64_t threads) {
    dg_lock(&dg_rmx);
    in->jobs += jobs;
    dg_jobs_busy += jobs;
    dg_job_limit += threads;
    dg_job_done(in);
    dg_unlock(&dg_rmx);
}
static void dg_job_count(int64_t jobs, int64_t threads) {
    dg_inbox* in = dg_x.on ? dg_x.in : dg_job_in;
    if (!in) dg_exec_only();
    dg_jobs_add(in, jobs, threads);
}
static void dg_exec_serve(dg_job* j, uint32_t seat);
#ifdef DG_NO_CB_CATCH
static void dg_job_run(dg_job* j) { j->run(j->clo); }
#else
typedef struct dg_job_catch { jmp_buf back; dg_frame* frames; } dg_job_catch;
static _Thread_local dg_job_catch* dg_job_catching;
static void dg_job_run(dg_job* j) {
    if (!j->caught) { j->run(j->clo); return; }
    dg_job_catch here;
    here.frames = dg_fr_top;
    dg_job_catching = &here;
    if (setjmp(here.back) == 0) j->run(j->clo);
    dg_job_catching = NULL;
#ifdef DG_BT
    dg_bt_n = dg_bt_base = 0;
#endif
}
#endif
static dg_guard* dg_guard_live(dg_task* t);
static void dg_job_loop(void) {
    dg_lock(&dg_rmx);
    uint32_t seat = ++dg_seat_last;
    for (;;) {
        while (!dg_job_head) {
            dg_job_idle++;
            dg_cond_wait(&dg_job_cv, &dg_rmx);
            dg_job_idle--;
        }
        dg_job* j = dg_job_head;
        dg_job_head = j->next;
        if (!dg_job_head) dg_job_tail = NULL;
        dg_jobs_queued--;
        dg_unlock(&dg_rmx);
        dg_inbox* home = j->home;
        bool loop = j->loop != NULL;
        dg_job_in = home;
        dg_thread_origin(j->origin);
        if (loop) dg_exec_serve(j, seat);
        else dg_job_run(j);
        dg_thread_origin(NULL);
        dg_job_in = NULL;
        dg_free(j->origin);
        dg_drop_clo(&j->clo);
        if (j->end_key) dg_key_post(home, j->end_key, 0);
        dg_free(j);
        dg_lock(&dg_rmx);
        home->jobs--;
        if (loop) dg_execs--;
        else dg_jobs_busy--;
        dg_job_done(home);
        dg_unlock(&dg_rmx);
        dg_inbox_release(home);
        dg_lock(&dg_rmx);
    }
}
#ifdef __wasm__
static bool dg_job_thread(void) { return false; }
#elif defined(_WIN32)
static DWORD WINAPI dg_job_main(LPVOID p) { (void)p; dg_stack_guard_thread(); dg_job_loop(); return 0; }
static bool dg_job_thread(void) {
    HANDLE h = CreateThread(NULL, 0, dg_job_main, NULL, 0, NULL);
    if (h) CloseHandle(h);
    return h != NULL;
}
#else
static void* dg_job_main(void* p) { (void)p; dg_stack_guard_thread(); dg_job_loop(); return NULL; }
static bool dg_job_thread(void) {
    pthread_attr_t a;
    pthread_t th;
    pthread_attr_init(&a);
    pthread_attr_setdetachstate(&a, PTHREAD_CREATE_DETACHED);
    pthread_attr_setstacksize(&a, (size_t)8 << 20);
    bool ok = pthread_create(&th, &a, dg_job_main, NULL) == 0;
    pthread_attr_destroy(&a);
    return ok;
}
#endif
static void dg_job_put(dg_clo* c, void (*run)(dg_clo*), dg_chan* (*loop)(dg_clo*)) {
    dg_wk_init(dg_x.in);
    dg_job* j = (dg_job*)dg_alloc(sizeof *j);
    *j = (dg_job){ c, run, loop, dg_x.in, loop ? dg_x.end_key : 0, !loop && dg_guard_live(dg_x.cur), NULL, NULL };
#ifdef DG_BT
    j->origin = dg_bt_snapshot(dg_bt_site_v);
#endif
    dg_lock(&dg_rmx);
    if (dg_job_tail) dg_job_tail->next = j; else dg_job_head = j;
    dg_job_tail = j;
    dg_x.in->jobs++;
    dg_x.in->refs++;
    if (loop) dg_execs++;
    else dg_jobs_busy++;
    dg_jobs_queued++;
    bool grow = dg_jobs_queued > dg_job_idle && dg_job_threads < dg_job_limit;
    if (grow) dg_job_threads++;
    dg_cond_signal(&dg_job_cv);
    dg_unlock(&dg_rmx);
    if (!grow || dg_job_thread()) return;
    dg_lock(&dg_rmx);
    bool none = --dg_job_threads == 0;
    dg_unlock(&dg_rmx);
    if (none || loop) dg_panic_cstr("không tạo được thread");
}
static void dg_job_start(dg_clo* c, void (*run)(dg_clo*)) {
    dg_exec_only();
#ifdef __wasm__
    run(c);
    dg_drop_clo(&c);
#else
    dg_job_put(c, run, NULL);
#endif
}
static void dg_loop_end_key(int64_t key) { dg_x.end_key = key; }
static void dg_loop_start(dg_clo* c, dg_chan* (*loop)(dg_clo*)) {
    dg_exec_only();
#ifdef DG_PYEXT
    dg_panic_cstr("không dùng được `task.on_threads` trong module Python");
#endif
    dg_job_put(c, NULL, loop);
}
static void dg_run_job_c(dg_clo* c) { ((void (*)(void**))c->code)(c->env); }
static dg_chan* dg_run_loop_c(dg_clo* c) { return ((dg_chan* (*)(void**))c->code)(c->env); }
static int dg_stop_hit;
static int dg_stop_on;
static dg_chan** dg_stop_ws;
static int64_t dg_nstop, dg_capstop;
static int dg_int_on, dg_int_hit;
static int64_t dg_int_key;
static bool dg_int_take(void) {
    if (!__atomic_load_n(&dg_int_on, __ATOMIC_ACQUIRE)) return false;
    __atomic_store_n(&dg_int_hit, 1, __ATOMIC_RELEASE);
    dg_wk_signal(&dg_main_in);
    return true;
}
#ifdef _WIN32
static BOOL WINAPI dg_stop_handler(DWORD ev) {
    if (ev == CTRL_C_EVENT && dg_int_take()) return TRUE;
    if (!__atomic_load_n(&dg_stop_on, __ATOMIC_ACQUIRE)) return FALSE;
    if (__atomic_exchange_n(&dg_stop_hit, 1, __ATOMIC_ACQ_REL)) return FALSE;
    dg_wk_signal(&dg_main_in);
    if (ev != CTRL_C_EVENT && ev != CTRL_BREAK_EVENT) Sleep(INFINITE);
    return TRUE;
}
#elif !defined(__wasm__)
static void dg_stop_handler(int sig) {
    if (sig == SIGINT && dg_int_take()) return;
    if (!__atomic_load_n(&dg_stop_on, __ATOMIC_ACQUIRE)) {
        dg_groups_die(sig);
        return;
    }
    bool again = __atomic_exchange_n(&dg_stop_hit, 1, __ATOMIC_ACQ_REL);
    if (again) dg_groups_die(sig);
    else {
        if (sig == SIGINT) dg_groups_forward(sig);
        dg_wk_signal(&dg_main_in);
    }
}
#endif
static void dg_stop_deliver(void) {
    if (dg_nstop == 0 || !__atomic_load_n(&dg_stop_hit, __ATOMIC_ACQUIRE)) return;
    while (dg_nstop > 0) {
        dg_chan* c = dg_stop_ws[--dg_nstop];
        int64_t z = 0;
        dg_chan_send(c, &z);
        dg_drop_tx(&c);
    }
}
static void dg_stop_listen(void) {
    static bool on;
    if (on) return;
    on = true;
    dg_wk_init(&dg_main_in);
#ifdef _WIN32
    SetConsoleCtrlHandler(NULL, FALSE);
    SetConsoleCtrlHandler(dg_stop_handler, TRUE);
#elif !defined(__wasm__)
    struct sigaction a;
    memset(&a, 0, sizeof a);
    a.sa_handler = dg_stop_handler;
    dg_group_quiet = dg_stop_handler;
    a.sa_flags = SA_RESTART;
    sigaction(SIGINT, &a, NULL);
    sigaction(SIGTERM, &a, NULL);
#endif
}
static dg_chan* dg_os_stop_wait(void) {
    dg_main_only();
    dg_stop_listen();
    __atomic_store_n(&dg_stop_on, 1, __ATOMIC_RELEASE);
    dg_chan* c = dg_future_new(8);
    if (dg_nstop == dg_capstop) {
        dg_capstop = dg_capstop ? dg_capstop * 2 : 4;
        dg_stop_ws = (dg_chan**)realloc(dg_stop_ws, (size_t)dg_capstop * sizeof *dg_stop_ws);
        if (!dg_stop_ws) dg_panic_oom();
    }
    dg_stop_ws[dg_nstop++] = c;
    dg_stop_deliver();
    return c;
}
static int dg_remote_state(bool idle) {
    dg_inbox* in = dg_x.in;
    dg_lock(&dg_rmx);
    if (in->stuck) { in->stuck = false; dg_execs_stuck--; }
    bool outside = in->sources > 0 || (dg_x.main && dg_nstop > 0 && in->up);
    int r = in->woken || in->nposted > 0 ? 0 : in->jobs > 0 || outside || dg_execs > 1 ? 1 : 2;
    if (r == 1 && idle && !outside) {
        in->stuck = true;
        if (++dg_execs_stuck == dg_execs && dg_jobs_busy == 0) r = 2;
    }
    dg_unlock(&dg_rmx);
    return r;
}
static void dg_jobs_wait(void) {
    dg_lock(&dg_rmx);
    while (dg_x.in->jobs > 0) dg_cond_wait(&dg_job_end, &dg_rmx);
    dg_unlock(&dg_rmx);
}
static void dg_loop_end(void) {
    dg_jobs_wait();
    while (dg_x.main && dg_nstop > 0) dg_drop_tx(&dg_stop_ws[--dg_nstop]);
}
static void dg_fine_timer(int64_t ms) {
#ifdef _WIN32
    enum { UNLOADED, COARSE, FINE, MISSING };
    static _Thread_local int state = UNLOADED;
    static _Thread_local unsigned(WINAPI* begin)(unsigned);
    static _Thread_local unsigned(WINAPI* end)(unsigned);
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
static void dg_io_wait(int64_t ms) {
    if (ms == 0) return;
    dg_fine_timer(ms);
    dg_inbox* in = dg_x.in;
    if (in->up) {
#ifdef _WIN32
        if (WaitForSingleObject(in->event, ms < 0 ? INFINITE : (DWORD)(ms > 0x7ffffff0 ? 0x7ffffff0 : ms)) == WAIT_OBJECT_0) dg_wk_drain(in);
#elif !defined(__wasm__)
        struct pollfd f = { in->pipe[0], POLLIN, 0 };
        if (poll(&f, 1, ms < 0 ? -1 : (int)(ms > 0x7fffffff ? 0x7fffffff : ms)) > 0) dg_wk_drain(in);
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
static void dg_task_unpark(int64_t key);
static void dg_remote_drain(void) {
    dg_inbox* in = dg_x.in;
    dg_lock(&dg_rmx);
    dg_task* t = in->woken;
    int64_t *keys = in->posted, nkeys = in->nposted;
    in->woken = NULL;
    in->posted = NULL;
    in->nposted = in->capposted = 0;
    dg_unlock(&dg_rmx);
    for (int64_t i = 0; i < nkeys; i++) dg_task_unpark(keys[i]);
    free(keys);
    dg_task* rev = NULL; /* the list is LIFO: restore arrival order */
    while (t) { dg_task* n = t->rnext; t->rnext = rev; rev = t; t = n; }
    while (rev) { dg_task* n = rev->rnext; rev->rnext = NULL; dg_task_wake(rev); rev = n; }
}
static void dg_group_done(void* p) {
    dg_group* g = (dg_group*)p;
    if (--g->pending == 0 && g->waiter) { dg_task_wake(g->waiter); g->waiter = NULL; }
    dg_group_release(g);
}
static void dg_group_release(void* p) {
    dg_group* g = (dg_group*)p;
    if (--g->refs == 0) dg_free(g);
}
static bool dg_poll_c(dg_clo* c) { return ((bool (*)(void**))c->code)(c->env); }
static void dg_group_unlink(dg_task* t) {
    if (!t->grp) return;
    if (t->gprev) t->gprev->gnext = t->gnext; else t->grp->children = t->gnext;
    if (t->gnext) t->gnext->gprev = t->gprev;
    t->grp = NULL;
}
static bool dg_task_cancelled(void) { dg_task* t = dg_x.cur; return t && t->cancelled; }
static bool dg_task_stopped(const void* p) {
    const dg_task* t = (const dg_task*)p;
    return t->cancelled && !t->home->closing;
}
static bool dg_guard_covers(dg_guard* g, dg_task* t) {
    for (dg_guard* at = t->guard; at; at = at->outer) if (at == g) return true;
    return false;
}
static dg_guard* dg_guard_live(dg_task* t) {
    dg_guard* g = t ? t->guard : NULL;
    while (g && !g->root) g = g->outer;
    return g;
}
static void dg_guard_release(dg_guard* g) {
    while (g && --g->refs == 0) {
        dg_guard* outer = g->outer;
        dg_free(g);
        g = outer;
    }
}
static void dg_task_catch_next(void) {
    dg_exec_only();
    dg_x.catch_next = true;
}
static void dg_task_apart_next(void) { dg_x.apart_next = true; }
static void dg_task_guard(dg_task* t, dg_task* parent) {
    dg_guard* around = parent && !dg_x.apart_next ? parent->guard : NULL;
    dg_x.apart_next = false;
    if (around) around->refs++;
    t->guard = around;
    if (!dg_x.catch_next) return;
    dg_x.catch_next = false;
    dg_guard* g = (dg_guard*)dg_alloc(sizeof *g);
    *g = (dg_guard){ 1, around, t };
    t->guard = g;
}
static void dg_ready_remove(dg_exec* x, dg_task* t) {
    dg_task* before = NULL;
    for (dg_task* r = x->ready; r; before = r, r = r->next) {
        if (r != t) continue;
        if (before) before->next = t->next; else x->ready = t->next;
        if (x->ready_last == t) x->ready_last = before;
        return;
    }
}
static void dg_remote_drain(void);
static void dg_task_free(dg_task* t) {
    dg_exec* x = t->home;
    if (t->anext) t->anext->aprev = t->aprev;
    if (t->aprev) t->aprev->anext = t->anext; else if (x->suspended == t) x->suspended = t->anext;
    dg_group_unlink(t);
    dg_drop_clo(&t->clo);
    if (t->mark && !x->closing) {
        dg_remote_drain();
        if (t->queued) dg_ready_remove(x, t);
    }
    if (t->guard && t->guard->root == t) t->guard->root = NULL;
    dg_guard_release(t->guard);
    dg_free(t);
}
static bool dg_task_poll(dg_task* t);
#ifdef DG_NO_CB_CATCH
static bool dg_task_run(dg_task* t) { return dg_task_poll(t); }
#else
typedef struct dg_catch {
    jmp_buf back;
    struct dg_catch* outer;
    dg_frame* frames;
    dg_task *task, *before;
#ifdef DG_BT
    int64_t bt_n, bt_base;
    void* bt_task;
#endif
} dg_catch;
static _Thread_local dg_catch* dg_catch_top;
static _Thread_local bool dg_catch_busy;
static void dg_catch_clean(dg_task* last, dg_task* first);
static bool dg_task_run(dg_task* t) { /* true: finished (t is freed) */
    if (!t->guard || t->cancelled || (t->eager && t->guard->root != t)) return dg_task_poll(t);
    dg_catch here;
    here.outer = dg_catch_top;
    here.frames = dg_fr_top;
    here.task = t;
    here.before = dg_x.cur;
#ifdef DG_BT
    here.bt_n = dg_bt_n;
    here.bt_base = dg_bt_base;
    here.bt_task = dg_bt_task;
#endif
    dg_catch_top = &here;
    if (setjmp(here.back) == 0) {
        bool finished = dg_task_poll(t);
        dg_catch_top = here.outer;
        return finished;
    }
    dg_catch_top = here.outer;
#ifdef DG_BT
    dg_bt_n = here.bt_n;
    dg_bt_base = here.bt_base;
    dg_bt_task = here.bt_task;
#endif
    dg_catch_clean(dg_x.cur, here.task);
    dg_x.cur = here.before;
    dg_catch_busy = false;
    return true;
}
#endif
static bool dg_task_poll(dg_task* t) {
    dg_exec* x = t->home;
    dg_task* prev = x->cur;
    x->cur = t;
    t->waiting = NULL;
#ifdef DG_BT
    int64_t base = dg_bt_base;
    void* resumed = dg_bt_task;
    if (!t->eager) { dg_bt_base = dg_bt_n; dg_bt_task = t; }
#endif
    bool fin = t->poll(t->clo);
#ifdef DG_BT
    dg_bt_base = base;
    dg_bt_task = resumed;
#endif
    x->cur = prev;
    if (!fin) { t->eager = false; return false; }
    dg_task_free(t);
    return true;
}
/* Takes ownership of the poll closure and polls it once, right now (an async call runs eagerly
   until its first suspension). */
static void dg_task_spawn(dg_clo* c, bool (*poll)(dg_clo*)) {
    dg_exec_only();
    dg_exec* x = &dg_x;
    dg_task* t = (dg_task*)dg_alloc(sizeof *t);
    memset(t, 0, sizeof *t);
    t->clo = c;
    t->home = x;
    t->poll = poll;
    t->parent = x->cur;
    dg_task_guard(t, x->cur);
    if (c->envn > 0) { /* `asynclower` puts the result Sender first: the future knows its task */
        dg_chan* tx = *(dg_chan**)c->env[0];
        if (tx) { tx->task = t; tx->exec = x->id; }
    }
    if (x->now < 0) x->now = dg_now_ms();
    t->eager = true;
#ifdef DG_BT
    dg_bt_ent starter = { NULL, NULL, NULL };
    int64_t depth = dg_bt_n, base = dg_bt_base;
    if (depth > 0) {
        starter = DG_BT_E(depth - 1);
        dg_bt_n = depth - 1;
        dg_bt_site_v = starter.site;
        if (!t->parent) dg_bt_base = depth - 1;
    }
#endif
    bool finished = dg_task_run(t);
#ifdef DG_BT
    dg_bt_n = depth;
    dg_bt_base = base;
    if (depth > 0) DG_BT_E(depth - 1) = starter;
#endif
    if (finished) return;
    t->anext = x->suspended;
    if (x->suspended) x->suspended->aprev = t;
    x->suspended = t;
}
static void dg_task_suspend(dg_task* t, const char* at) {
    if (!t) return;
    t->at = at;
#ifdef DG_BT
    if (dg_bt_n > 0) t->bt_fn = DG_BT_E(dg_bt_n - 1).fn;
#endif
}
#ifdef DG_BT
static void dg_bt_waiters(char* b, size_t cap, size_t* n, int64_t lines) {
    dg_task* t = (dg_task*)dg_bt_task;
    while (t && lines-- > 0) {
        dg_task* up = NULL;
        if (t->grp) up = t->grp->waiter;
        else if (t->clo->envn > 0) {
            dg_chan* tx = *(dg_chan**)t->clo->env[0];
            if (tx) up = (dg_task*)tx->waiter;
        }
        if (!up || !up->bt_fn) return;
        dg_bt_cats(b, cap, n, "  đợi bởi ");
        dg_bt_cats(b, cap, n, up->bt_fn);
        dg_bt_cat_loc(b, cap, n, up->at);
        dg_bt_cats(b, cap, n, "\n");
        t = up;
    }
}
#endif
static bool dg_chan_has(dg_chan* c) {
    dg_lock(&c->m);
    bool r = c->len > 0;
    dg_unlock(&c->m);
    return r;
}
static bool dg_main_done(dg_exec* x) { return x->main_rx && dg_chan_has(x->main_rx); }
static void dg_task_wait(dg_chan* c, const char* at) {
    dg_task* t = dg_x.cur;
    dg_future_mine(c, at);
    dg_task_suspend(t, at);
    dg_lock(&c->m);
    if (c->len > 0) dg_task_wake(t);
    else if (c->senders == 0) {
        if (!dg_main_done(t->home)) {
            dg_unlock(&c->m);
            dg_panic_cstr_at(at, "kênh đã đóng: mọi Sender đã bị hủy");
        }
    } else if (c->waiter && c->waiter != t) {
        dg_unlock(&c->m);
        dg_panic_cstr_at(at, "hai task cùng đợi một kênh: mỗi kênh chỉ có một task đợi tại một thời điểm");
    } else c->waiter = t;
    t->waiting = c;
    dg_unlock(&c->m);
}
static dg_group* dg_group_new(void) {
    dg_group* g = (dg_group*)dg_alloc(sizeof *g);
    memset(g, 0, sizeof *g);
    g->refs = 1;
    g->owner = dg_x.cur;
    if (g->owner) { g->up = g->owner->groups; g->owner->groups = g; }
    return g;
}
static dg_chan* dg_group_add(dg_group* g, dg_chan* c) {
    dg_future_mine(c, dg_loc_p);
    dg_lock(&c->m);
    if (c->len == 0) {
        c->group = g;
        g->refs++;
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
static bool dg_group_wait(dg_group* g, const char* at) {
    dg_task_suspend(dg_x.cur, at);
    if (g->pending == 0) return true;
    g->waiter = dg_x.cur;
    return false;
}
static void dg_group_end(dg_group* g) {
    if (g->owner) {
        dg_group** pp = &g->owner->groups;
        while (*pp && *pp != g) pp = &(*pp)->up;
        if (*pp) *pp = g->up;
    }
    g->owner = g->waiter = NULL;
    dg_group_release(g);
}
static bool dg_timer_less(const dg_timer* a, const dg_timer* b) { return a->at < b->at || (a->at == b->at && a->seq < b->seq); }
static inline void dg_timer_put(dg_timer* ts, int64_t i, dg_timer t) {
    ts[i] = t;
    t.c->timer = i + 1;
}
static void dg_timer_sift(dg_timer* ts, int64_t n, int64_t i, dg_timer t) {
    while (i > 0 && dg_timer_less(&t, &ts[(i - 1) / 2])) { dg_timer_put(ts, i, ts[(i - 1) / 2]); i = (i - 1) / 2; }
    for (;;) {
        int64_t k = 2 * i + 1;
        if (k >= n) break;
        if (k + 1 < n && dg_timer_less(&ts[k + 1], &ts[k])) k++;
        if (!dg_timer_less(&ts[k], &t)) break;
        dg_timer_put(ts, i, ts[k]);
        i = k;
    }
    dg_timer_put(ts, i, t);
}
static void dg_timer_add(dg_exec* x, dg_timer t) {
    if (x->ntimers == x->captimers) {
        x->captimers = x->captimers ? x->captimers * 2 : 64;
        x->timers = (dg_timer*)realloc(x->timers, (size_t)x->captimers * sizeof(dg_timer));
        if (!x->timers) dg_panic_oom();
    }
    t.seq = x->timer_seq++;
    int64_t i = x->ntimers++;
    x->timers[i] = t;
    dg_timer_sift(x->timers, x->ntimers, i, t);
}
static dg_timer dg_timer_take(dg_exec* x, int64_t i) {
    dg_timer t = x->timers[i], last = x->timers[--x->ntimers];
    if (i < x->ntimers) dg_timer_sift(x->timers, x->ntimers, i, last);
    t.c->timer = 0;
    return t;
}
static dg_chan* dg_task_sleep(int64_t ms) {
    dg_exec_only();
    dg_exec* x = &dg_x;
    dg_chan* c = dg_future_new(1);
    if (x->now < 0) x->now = dg_now_ms();
    dg_timer t = { ms > 0 ? dg_deadline(x->now, ms) : dg_now_ms(), 0, c, -1, NULL };
    dg_timer_add(x, t);
    return c;
}
enum { DG_PARK_BUCKETS = 256 };
static DG_EXEC_OWN dg_parked* dg_park_tab[DG_PARK_BUCKETS];
static int64_t dg_park_last;
static int64_t dg_loop_due(void) {
    int64_t now = dg_now_ms();
    if (dg_x.turned < 0) dg_x.turned = now;
    return now - dg_x.turned >= 5;
}
static int64_t dg_task_park_key(void) { dg_exec_only(); return DG_ATOMIC_ADD(&dg_park_last, 1); }
static dg_chan* dg_park_remove(dg_parked* p) {
    dg_chan* c = p->c;
    if (p->prev) p->prev->next = p->next;
    else dg_park_tab[p->key % DG_PARK_BUCKETS] = p->next;
    if (p->next) p->next->prev = p->prev;
    dg_free(p);
    return c;
}
/* Future: 0 = dg_task_unpark(key) was called, 1 = the clock passed `at` (INT64_MAX = never) */
static dg_chan* dg_task_park(int64_t key, int64_t at) {
    dg_exec_only();
    if (key <= 0 || key > __atomic_load_n(&dg_park_last, __ATOMIC_RELAXED)) dg_panic_cstr("khóa chờ không hợp lệ");
    dg_chan* c = dg_future_new(8);
    dg_parked* p = (dg_parked*)dg_alloc(sizeof *p);
    dg_parked** head = &dg_park_tab[key % DG_PARK_BUCKETS];
    *p = (dg_parked){ key, c, NULL, *head };
    if (*head) (*head)->prev = p;
    *head = p;
    if (at != INT64_MAX) {
        dg_timer t = { at, 0, dg_clone_tx(&c), -1, p };
        dg_timer_add(&dg_x, t);
    }
    return c;
}
static void dg_task_unpark(int64_t key) {
    dg_exec_only();
    if (key <= 0) return;
    dg_parked* next;
    for (dg_parked* p = dg_park_tab[key % DG_PARK_BUCKETS]; p; p = next) {
        next = p->next;
        if (p->key != key) continue;
        dg_chan* c = dg_park_remove(p);
        if (c->timer) { dg_timer t = dg_timer_take(&dg_x, c->timer - 1); dg_drop_tx(&t.c); }
        int64_t z = 0;
        dg_chan_send(c, &z);
        dg_drop_tx(&c);
    }
}
static int64_t dg_os_interrupt_key(void) {
    dg_main_only();
    if (!dg_int_key) {
        dg_int_key = dg_task_park_key();
        dg_stop_listen();
        dg_source_add(&dg_main_in);
        __atomic_store_n(&dg_int_on, 1, __ATOMIC_RELEASE);
    }
    return dg_int_key;
}
static int64_t dg_os_interrupt_take(void) {
    dg_main_only();
    return __atomic_exchange_n(&dg_int_hit, 0, __ATOMIC_ACQ_REL) ? 0 : 10;
}
static void dg_int_deliver(void) {
    if (dg_int_key && __atomic_load_n(&dg_int_hit, __ATOMIC_ACQUIRE)) dg_task_unpark(dg_int_key);
}
static void dg_park_end(void) {
    for (int i = 0; i < DG_PARK_BUCKETS; i++)
        while (dg_park_tab[i]) { dg_chan* c = dg_park_remove(dg_park_tab[i]); dg_drop_tx(&c); }
}
/* Structured cancellation, run by the panic path (after the message and backtrace are printed) when
   no handler catches the panic. A panic in a child of `task.group` cancels the group: every other
   child is resumed at its suspension point with `dg_task_cancelled()` true; the code the front end
   emits after every `await` then runs the same drops as a `return` and finishes the task, so it runs no
   user code and frees what it owns. Sub-groups of a cancelled child (and a task it awaits directly) are
   cancelled first. Then the panic is re-raised in the group's awaiter, and so on up through enclosing
   groups: the language has no way to catch a panic, so the re-raise ends the process (code 101, the
   message/location/backtrace printed are the child's). Every suspended task goes the same way after the panicking
   task's own groups and the groups above it; only the tasks whose poll is on the C stack right now keep their frame. */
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
    for (dg_group* g = c->groups; g; g = g->up) g->pending = 0;
    if (c->waiting) { /* a task awaited directly (not through a group) goes with this one */
        dg_chan* w = c->waiting;
        c->waiting = NULL;
        dg_lock(&w->m);
        if (w->waiter == c) w->waiter = NULL;
        dg_task* sender = (dg_task*)w->task;
        dg_unlock(&w->m);
        bool ours = c->home->closing || !c->guard || (sender && dg_guard_covers(c->guard, sender));
        if (sender && !sender->mark && ours) dg_task_cancel(sender);
    }
    c->cancelled = true;
    if (!dg_task_run(c)) dg_group_unlink(c); /* did not finish: stays allocated */
}
static void dg_tasks_cancel(void) {
    for (;;) {
        dg_task* t = dg_x.suspended;
        while (t && t->mark) t = t->anext;
        if (!t) return;
        dg_task_cancel(t);
    }
}
#ifdef DG_NO_CB_CATCH
static void dg_task_catch(const char* L, const char* msg, int64_t len) { (void)L; (void)msg; (void)len; }
#else
static void dg_children_cancel(dg_task* t) {
    for (dg_group* g = t->groups; g; g = g->up)
        for (;;) {
            dg_task* d = g->children;
            while (d && d->mark) d = d->gnext;
            if (!d) break;
            dg_task_cancel(d);
        }
}
static void dg_task_abandon(dg_task* t) {
    dg_children_cancel(t);
    while (t->groups) dg_group_end(t->groups);
    dg_chan* result = *(dg_chan**)t->clo->env[0];
    if (result) {
        dg_lock(&result->m);
        if (result->task == t) result->task = NULL;
        dg_unlock(&result->m);
    }
    dg_task_free(t);
}
static void dg_catch_clean(dg_task* last, dg_task* first) {
    dg_guard* g = dg_guard_live(last);
    g->refs++;
    for (dg_task* t = last; ; t = t->parent) { t->mark = 1; if (t == first) break; }
    for (dg_task *t = last, *up; ; t = up) {
        bool done = t == first;
        up = t->parent;
        dg_task_abandon(t);
        if (done) break;
    }
    if (g->root) dg_task_cancel(g->root);
    for (;;) {
        dg_task* t = dg_x.suspended;
        while (t && (t->mark || !dg_guard_covers(g, t))) t = t->anext;
        if (!t) break;
        dg_task_cancel(t);
    }
    dg_guard_release(g);
}
static void dg_task_catch(const char* L, const char* msg, int64_t len) {
    if (dg_job_catching) {
        dg_job_catch* job = dg_job_catching;
        dg_job_catching = NULL;
        dg_panic_print(L, msg, len);
#ifdef DG_BT
        dg_bt_reraise = 0;
#endif
        dg_fr_unwind(job->frames);
        longjmp(job->back, 1);
    }
    dg_guard* g = dg_catch_top && !dg_catch_busy ? dg_guard_live(dg_x.cur) : NULL;
    if (!g) return;
    dg_catch_busy = true;
    dg_panic_print(L, msg, len);
#ifdef DG_BT
    dg_bt_reraise = 0;
#endif
    dg_sb text = { NULL, 0, 0 };
    if (len > 0) dg_sb_lit(&text, msg, len);
    if (L && *L) {
        dg_sb_lit(&text, " (t\xE1\xBA\xA1i ", 8);
        dg_sb_lit(&text, L, (int64_t)strlen(L));
        dg_sb_lit(&text, ")", 1);
    }
    dg_str why = dg_sb_finish(&text);
    dg_chan_send(*(dg_chan**)g->root->clo->env[0], &why);
    dg_fr_unwind(dg_catch_top->frames);
    longjmp(dg_catch_top->back, 1);
}
#endif
static void dg_task_cancel_on_panic(void) {
    if (!dg_x.on) return;
    dg_task* x = dg_x.cur;
    if (!x) return;
    dg_x.closing = true;
    for (dg_task* y = x; y; y = y->eager ? y->parent : NULL) y->mark = 1;
    for (dg_task* y = x; y; ) {
        for (dg_group* g = y->groups; g; g = g->up)
            for (;;) {
                dg_task* d = g->children;
                while (d && d->mark) d = d->gnext;
                if (!d) break;
                dg_task_cancel(d);
            }
        dg_task* up = dg_task_up(y);
        dg_group_unlink(y);
        if (y->mark != 1) dg_task_cancel(y);
        y = up;
    }
    dg_tasks_cancel();
    while (dg_x.ntimers > 0) { dg_timer t = dg_timer_take(&dg_x, 0); dg_drop_tx(&t.c); } /* stale sleepers */
    dg_park_end();
#ifdef DG_ALLOC_CHECK
    fprintf(stderr, "dg: live allocations after cancel: %lld\n", (long long)dg_live_allocs);
#endif
}
#ifdef DG_NET
static DG_EXEC_OWN int64_t dg_nwaiters;
#ifndef __wasm__
#ifdef _WIN32
#define DG_SLOT(fd) ((fd) >> 2)
#define DG_SLOT_FD(at) ((at) << 2)
typedef struct { dg_chan* r; dg_chan* w; struct dg_afd_wait* poll; } dg_slot;
#else
#ifdef __linux__
#include <sys/epoll.h>
#else
#include <sys/event.h>
#endif
#define DG_SLOT(fd) (fd)
#define DG_SLOT_FD(at) (at)
typedef struct { dg_chan* r; dg_chan* w; } dg_slot;
static DG_EXEC_OWN int dg_evfd = -1;
#endif
static DG_EXEC_OWN dg_slot* dg_slots;
static DG_EXEC_OWN int64_t dg_capslots;
#endif
static void dg_net_poll(int64_t wait_ms);
static void dg_net_expire(dg_timer* t);
#ifndef __wasm__
static void dg_net_end(void);
static void dg_tls_end(void);
static DG_EXEC_OWN void (*dg_tls_leave)(void);
#endif
static void dg_net_ready(dg_chan** c) {
    if (!*c) return;
    if ((*c)->timer) { dg_timer t = dg_timer_take(&dg_x, (*c)->timer - 1); dg_drop_tx(&t.c); }
    int64_t z = 0;
    dg_chan_send(*c, &z);
    dg_drop_tx(c);
}
#ifndef __wasm__
static void dg_slot_reserve(int64_t at) {
    if (at < dg_capslots) return;
    int64_t cap = dg_capslots ? dg_capslots : 64;
    while (cap <= at) cap *= 2;
    dg_slots = (dg_slot*)realloc(dg_slots, (size_t)cap * sizeof(dg_slot));
    if (!dg_slots) dg_panic_oom();
    memset(dg_slots + dg_capslots, 0, (size_t)(cap - dg_capslots) * sizeof(dg_slot));
    dg_capslots = cap;
}
#ifndef DG_OWNER_PAGE
#define DG_OWNER_PAGE (1 << 15)
#define DG_SLOT_LAST 0x3fffffff
#endif
enum { DG_GEN_LAST = 0x7fffffff };
static uint64_t* dg_net_owners[(DG_SLOT_LAST + 1) / DG_OWNER_PAGE];
static uint64_t* dg_net_owner(int64_t fd, bool make) {
    int64_t at = DG_SLOT(fd);
    if (at < 0 || at > DG_SLOT_LAST) return NULL;
    uint64_t** page = &dg_net_owners[at / DG_OWNER_PAGE];
    uint64_t* p = __atomic_load_n(page, __ATOMIC_ACQUIRE);
    if (!p && make) {
        uint64_t* fresh = (uint64_t*)calloc(DG_OWNER_PAGE, sizeof *fresh);
        if (!fresh) dg_panic_oom();
        if (__atomic_compare_exchange_n(page, &p, fresh, false, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) p = fresh;
        else free(fresh);
    }
    return p ? p + at % DG_OWNER_PAGE : NULL;
}
static uint64_t dg_net_mine(uint32_t gen) { return (uint64_t)dg_x.seat << 32 | gen; }
static int64_t dg_net_handle(int64_t fd) {
    uint64_t* own = dg_net_owner(fd, true);
    if (!own) dg_panic_cstr("hệ điều hành trả số hiệu socket quá lớn");
    dg_slot_reserve(DG_SLOT(fd));
    uint32_t was = (uint32_t)__atomic_load_n(own, __ATOMIC_ACQUIRE), gen = (was + 1 + (was & 1)) & DG_GEN_LAST;
    __atomic_store_n(own, dg_net_mine(gen), __ATOMIC_RELEASE);
    return (int64_t)gen << 32 | fd;
}
static int64_t dg_net_os(int64_t handle) {
    dg_exec_only();
    int64_t fd = handle & 0xffffffff;
    uint32_t gen = (uint32_t)(handle >> 32);
    uint64_t* own = handle >= 0 && (gen & 1) ? dg_net_owner(fd, false) : NULL;
    uint64_t now = own ? __atomic_load_n(own, __ATOMIC_ACQUIRE) : 0;
    if (own && now == dg_net_mine(gen)) return fd;
    if (own && (uint32_t)now == gen && now >> 32) dg_panic_cstr("socket này thuộc một thread khác: chuyển nó bằng `detach` rồi `attach`");
    return -1;
}
static void dg_slot_add(dg_chan** list, dg_chan* c) {
    while (*list) list = &(*list)->net_next;
    *list = c;
    dg_nwaiters++;
}
static void dg_slot_wake(dg_chan** list) {
    dg_chan* c = *list;
    *list = NULL;
    while (c) {
        dg_chan* next = c->net_next;
        c->net_next = NULL;
        dg_net_ready(&c);
        dg_nwaiters--;
        c = next;
    }
}
static bool dg_slot_drop(dg_chan** list, const dg_chan* c) {
    while (*list && *list != c) list = &(*list)->net_next;
    if (!*list) return false;
    dg_chan* gone = *list;
    *list = gone->net_next;
    gone->net_next = NULL;
    dg_drop_tx(&gone);
    dg_nwaiters--;
    return true;
}
#endif
#endif
static void dg_tasks_end(void) {
    dg_x.closing = true;
    dg_tasks_cancel();
#if defined(DG_NET) && !defined(__wasm__)
    for (int64_t i = 0; i < dg_capslots; i++) { dg_slot_wake(&dg_slots[i].r); dg_slot_wake(&dg_slots[i].w); }
#endif
    while (dg_x.ntimers > 0) { dg_timer t = dg_timer_take(&dg_x, 0); dg_drop_tx(&t.c); }
    dg_park_end();
    dg_jobs_wait();
}
static void dg_run_ready(dg_exec* x) {
    dg_remote_drain();
    while (x->ready) {
        dg_task* t = x->ready;
        x->ready = t->next;
        if (!x->ready) x->ready_last = NULL;
        t->queued = false;
        dg_task_run(t);
    }
}
static void dg_loop_finish(void) {
    dg_x.main_rx = NULL;
    dg_loop_end();
    dg_tasks_end();
}
/* Runs ready tasks and timers until `rx` has its value; panics when nothing is left that could
   produce it. Due timers fire one at a time, in (deadline, creation) order, and the ready queue is
   drained after each (like a JS timer callback followed by its microtasks). While a timer's tasks run,
   the clock timers are based on is that timer's deadline, so the order of events does not depend on
   how late the loop woke up. */
#ifndef DG_NET
static void dg_wk_net_init(dg_inbox* in) { (void)in; }
#endif
static void dg_run_loop(dg_chan* rx) {
    dg_exec* x = &dg_x;
    x->main_rx = rx;
    for (;;) {
        if (x->main) {
            dg_stop_deliver();
            dg_int_deliver();
        }
        dg_run_ready(x);
        dg_loc_p = NULL;
        if (dg_main_done(x)) { dg_loop_finish(); return; }
#ifdef DG_NET
        int64_t nw = dg_nwaiters;
#else
        int64_t nw = 0;
#endif
        bool idle = x->ntimers == 0 && nw == 0;
        int ext = dg_remote_state(idle);
        if (idle && ext == 2) dg_panic_cstr_at(rx->task ? ((dg_task*)rx->task)->at : NULL, "bế tắc: không còn task nào chạy được nhưng `main` chưa xong");
        int64_t now = dg_now_ms();
        int64_t wait = x->ntimers > 0 ? (x->timers[0].at > now ? x->timers[0].at - now : 0) : -1;
        if (ext == 0) wait = 0;
#ifdef DG_NET
        if (nw > 0 || (x->in->up && ext != 0)) dg_net_poll(wait);
        else
#endif
        dg_io_wait(wait);
        now = dg_now_ms();
        x->now = x->turned = now;
        int64_t turn = x->timer_seq;
        while (x->ntimers > 0 && x->timers[0].at <= now && x->timers[0].seq < turn) {
            dg_timer t = dg_timer_take(x, 0);
            x->now = t.at;
#ifdef DG_NET
            if (t.fd >= 0) dg_net_expire(&t);
#endif
            if (t.fd < 0 && t.wait) { dg_chan* c = dg_park_remove((dg_parked*)t.wait); dg_drop_tx(&c); }
            int64_t z = 1;
            dg_chan_send(t.c, &z);
            dg_drop_tx(&t.c);
            dg_run_ready(x);
            if (dg_main_done(x)) { dg_loop_finish(); return; }
        }
    }
}
static void dg_exec_serve(dg_job* j, uint32_t seat) {
    dg_exec* x = &dg_x;
    dg_inbox* in = dg_inbox_new();
    memset(x, 0, sizeof *x);
    x->on = true;
    x->in = in;
    x->id = __atomic_add_fetch(&dg_exec_last, 1, __ATOMIC_RELAXED);
    x->seat = seat;
    x->now = x->turned = -1;
    dg_chan* rx = j->loop(j->clo);
    dg_run_loop(rx);
    dg_drop_rx(&rx);
#if defined(DG_NET) && !defined(__wasm__)
    dg_net_end();
#endif
    dg_fine_timer(-1);
    dg_lock(&dg_rmx);
    if (in->stuck) { in->stuck = false; dg_execs_stuck--; }
    dg_unlock(&dg_rmx);
    dg_inbox_release(in);
    free(x->timers);
    memset(x, 0, sizeof *x);
}
#endif /* DG_THREADS */

/* ---------------------------------------------------------------- Rc[T] / Arc[T] / Weak */

typedef struct dg_rc {
    int64_t refs;
    int64_t weaks;
    void (*drop)(void*);
    int busy;
    bool atomic;
    void* owner;
#ifdef DG_THREADS
    dg_mutex m;
#endif
} dg_rc;
#define DG_RC_HDR ((sizeof(dg_rc) + 15) & ~(size_t)15)
static inline void* dg_rc_val(dg_rc* c) { return (char*)c + DG_RC_HDR; }
static dg_rc* dg_rc_new(size_t elsz, void (*drop)(void*), const void* v, bool atomic) {
    dg_rc* c = (dg_rc*)dg_alloc(DG_RC_HDR + elsz);
    c->refs = 1;
    c->weaks = 1;
    c->drop = drop;
    c->busy = 0;
    c->atomic = atomic;
    c->owner = NULL;
#ifdef DG_THREADS
    if (atomic) dg_mutex_init(&c->m);
#endif
    if (elsz) memcpy(dg_rc_val(c), v, elsz);
    return c;
}
#ifdef DG_THREADS
typedef struct dg_rc_wait {
    const void* thread;
    dg_rc* cell;
    struct dg_rc_wait* next;
} dg_rc_wait;
static _Thread_local int dg_rc_held;
static dg_mutex dg_rc_waits_m = DG_MUTEX_INIT;
static dg_rc_wait* dg_rc_waits;
static bool dg_rc_would_deadlock(dg_rc* c) {
    const void* owner = __atomic_load_n(&c->owner, __ATOMIC_ACQUIRE);
    dg_rc_wait* w = dg_rc_waits;
    while (owner && w) {
        if (w->thread != owner) { w = w->next; continue; }
        owner = __atomic_load_n(&w->cell->owner, __ATOMIC_ACQUIRE);
        if (owner == (void*)&dg_rc_held) return true;
        w = dg_rc_waits;
    }
    return false;
}
static DG_COLD void dg_rc_lock_nested(dg_rc* c) {
    dg_lock(&dg_rc_waits_m);
    if (dg_rc_would_deadlock(c)) {
        dg_unlock(&dg_rc_waits_m);
        dg_panic_cstr("bế tắc: các thread giữ `Arc` này và chờ `Arc` kia theo vòng; `update` lồng nhau phải theo cùng một thứ tự");
    }
    dg_rc_wait self = { &dg_rc_held, c, dg_rc_waits };
    dg_rc_waits = &self;
    dg_unlock(&dg_rc_waits_m);
    dg_lock(&c->m);
    dg_lock(&dg_rc_waits_m);
    dg_rc_wait** p = &dg_rc_waits;
    while (*p != &self) p = &(*p)->next;
    *p = self.next;
    dg_unlock(&dg_rc_waits_m);
}
#endif
static void dg_rc_enter(dg_rc* c, bool atomic) {
#ifdef DG_THREADS
    if (!atomic) {
#endif
        if (c->busy) dg_panic_cstr(atomic ? "Arc đang được cập nhật" : "Rc đang được cập nhật");
        c->busy = 1;
#ifdef DG_THREADS
        return;
    }
    if (__atomic_load_n(&c->owner, __ATOMIC_ACQUIRE) == (void*)&dg_rc_held)
        dg_panic_cstr("Arc đang được cập nhật");
    if (dg_rc_held == 0) dg_lock(&c->m);
    else if (!dg_trylock(&c->m)) dg_rc_lock_nested(c);
    if (c->busy) {
        dg_unlock(&c->m);
        dg_panic_cstr("Arc bị bỏ dở: một lần `update` trước đó đã panic giữa chừng");
    }
    dg_rc_held++;
    __atomic_store_n(&c->owner, (void*)&dg_rc_held, __ATOMIC_RELEASE);
#endif
}
static void dg_rc_leave(dg_rc* c, bool atomic) {
#ifdef DG_THREADS
    if (atomic) {
        __atomic_store_n(&c->owner, NULL, __ATOMIC_RELEASE);
        dg_unlock(&c->m);
        dg_rc_held--;
        return;
    }
#else
    (void)atomic;
#endif
    c->busy = 0;
}
#ifndef DG_NO_CB_CATCH
static void dg_rc_drop_refused(void** cell_and_value) {
    dg_rc* c = (dg_rc*)cell_and_value[0];
    if (c->drop) c->drop(cell_and_value[1]);
}
static void dg_rc_enter_giving(dg_rc* c, bool atomic, void* value) {
    void* cell_and_value[2] = { c, value };
    dg_frame fr = { dg_fr_top, dg_rc_drop_refused, cell_and_value };
    dg_fr_top = &fr;
    dg_rc_enter(c, atomic);
    dg_fr_top = fr.prev;
}
#else
static void dg_rc_enter_giving(dg_rc* c, bool atomic, void* value) { (void)value; dg_rc_enter(c, atomic); }
#endif
#if defined(DG_THREADS) && !defined(DG_NO_CB_CATCH)
typedef struct { dg_frame fr; dg_rc* cell; } dg_rc_open;
static _Thread_local dg_rc_open dg_rc_outermost;
static void dg_rc_open_free(dg_rc_open* o) { if (o != &dg_rc_outermost) dg_free(o); }
static void dg_rc_abandon(void** slot) {
    dg_rc_open* o = (dg_rc_open*)slot;
    dg_rc* c = o->cell;
    dg_rc_open_free(o);
    c->busy = 1;
    dg_rc_leave(c, true);
}
static void dg_arc_begin(dg_rc* c) {
    dg_rc_enter(c, true);
    dg_rc_open* o = dg_rc_held == 1 ? &dg_rc_outermost : (dg_rc_open*)dg_alloc(sizeof *o);
    o->cell = c;
    o->fr = (dg_frame){ dg_fr_top, dg_rc_abandon, (void**)o };
    dg_fr_top = &o->fr;
}
static void dg_arc_end(dg_rc* c) {
    dg_rc_open* o = (dg_rc_open*)dg_fr_top->slots;
    dg_fr_top = o->fr.prev;
    dg_rc_open_free(o);
    dg_rc_leave(c, true);
}
#else
static void dg_arc_begin(dg_rc* c) { dg_rc_enter(c, true); }
static void dg_arc_end(dg_rc* c) { dg_rc_leave(c, true); }
#endif
static inline void dg_rc_release_weak(dg_rc* c, bool atomic) {
    if ((atomic ? DG_ATOMIC_ADD(&c->weaks, -1) : --c->weaks) != 0) return;
#ifdef DG_THREADS
    if (atomic) dg_mutex_destroy(&c->m);
#endif
    dg_free(c);
}
static _Thread_local dg_rc* dg_rc_dead;
static _Thread_local bool dg_rc_draining;
static void dg_rc_drain(dg_rc* c) {
    c->owner = dg_rc_dead;
    dg_rc_dead = c;
    if (dg_rc_draining) return;
    dg_rc_draining = true;
    while ((c = dg_rc_dead)) {
        dg_rc_dead = (dg_rc*)c->owner;
        c->drop(dg_rc_val(c));
        dg_rc_release_weak(c, c->atomic);
    }
    dg_rc_draining = false;
}
static inline void dg_rc_release(dg_rc* c, bool atomic, bool nests) {
    int64_t n = atomic ? DG_ATOMIC_ADD(&c->refs, -1) : --c->refs;
    if (n != 0) return;
    if (nests) { dg_rc_drain(c); return; }
    if (c->drop) c->drop(dg_rc_val(c));
    dg_rc_release_weak(c, atomic);
}
static dg_rc* dg_rc_downgrade(dg_rc* c) {
    if (c->atomic) DG_ATOMIC_ADD(&c->weaks, 1); else c->weaks++;
    return c;
}
static bool dg_rc_upgrade(dg_rc* c, dg_rc** out) {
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
static void dg_drop_rc(dg_rc** p) { dg_rc* c = *p; *p = NULL; if (c) dg_rc_release(c, false, false); }
static void dg_drop_rcn(dg_rc** p) { dg_rc* c = *p; *p = NULL; if (c) dg_rc_release(c, false, true); }
static void dg_drop_arc(dg_rc** p) { dg_rc* c = *p; *p = NULL; if (c) dg_rc_release(c, true, false); }
static void dg_drop_arcn(dg_rc** p) { dg_rc* c = *p; *p = NULL; if (c) dg_rc_release(c, true, true); }
static void dg_drop_weak(dg_rc** p) { dg_rc* c = *p; *p = NULL; if (c) dg_rc_release_weak(c, c->atomic); }
static dg_rc* dg_clone_rc(dg_rc* const* p) { dg_rc* c = *p; if (c) c->refs++; return c; }
static dg_rc* dg_clone_arc(dg_rc* const* p) { dg_rc* c = *p; if (c) DG_ATOMIC_ADD(&c->refs, 1); return c; }
#define dg_clone_rcn dg_clone_rc
#define dg_clone_arcn dg_clone_arc
static dg_rc* dg_clone_weak(dg_rc* const* p) { return *p ? dg_rc_downgrade(*p) : NULL; }
static void dg_fmt_rc(dg_sb* sb, dg_rc* const* v) { (void)v; dg_sb_lit(sb, "Rc", 2); }
static void dg_fmt_arc(dg_sb* sb, dg_rc* const* v) { (void)v; dg_sb_lit(sb, "Arc", 3); }
#define dg_fmt_rcn dg_fmt_rc
#define dg_fmt_arcn dg_fmt_arc
static void dg_fmt_weak(dg_sb* sb, dg_rc* const* v) { (void)v; dg_sb_lit(sb, "Weak", 4); }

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

static uint32_t dg_uc_case(uint32_t c, bool up) { /* Unicode simple (one-to-one) case mapping */
    if (c < 128) {
        if (up) return (c >= 'a' && c <= 'z') ? c - 32 : c;
        return (c >= 'A' && c <= 'Z') ? c + 32 : c;
    }
    size_t n;
    const int32_t* t = dg_uc_table(up ? 1 : 2, &n);
    size_t r = dg_uc_row(t, n, 4, c) * 4;
    if (r == n * 4 || c < (uint32_t)t[r] || (c - (uint32_t)t[r]) % (uint32_t)t[r + 2]) return c;
    return (uint32_t)((int32_t)c + t[r + 3]);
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
#ifdef DG_THREADS
    dg_exec_main();
#endif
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
__declspec(dllimport) unsigned long __stdcall GetFullPathNameW(const wchar_t*, unsigned long, wchar_t*, wchar_t**);
__declspec(dllimport) unsigned long __stdcall GetCurrentDirectoryW(unsigned long, wchar_t*);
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
    if (!dg_utf8_valid((const unsigned char*)p, n)) return dg_array_to_str(p, n);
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
static dg_pc* dg_pc_raw(dg_str p) {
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

#ifdef _WIN32
static bool dg_is_verbatim(const wchar_t* w) { return wcsncmp(w, L"\\\\?\\", 4) == 0; }
static bool dg_has_wildcard(const wchar_t* w) { return wcspbrk(w + (dg_is_verbatim(w) ? 4 : 0), L"*?") != NULL; }
static wchar_t* dg_verbatim(const wchar_t* w) {
    unsigned long cap = GetFullPathNameW(w, 0, NULL, NULL);
    wchar_t* full = (wchar_t*)dg_alloc(((size_t)cap + 8) * sizeof(wchar_t));
    unsigned long n = cap ? GetFullPathNameW(w, cap, full + 7, NULL) : 0;
    if (n == 0 || n >= cap) { dg_free(full); return NULL; }
    wchar_t* p = full + 7;
    if (!dg_is_verbatim(p) && wcsncmp(p, L"\\\\.\\", 4)) {
        bool share = p[0] == L'\\' && p[1] == L'\\';
        p -= share ? 6 : 4;
        memcpy(p, L"\\\\?\\UNC", (share ? 7 : 4) * sizeof(wchar_t));
    }
    memmove(full, p, (wcslen(p) + 1) * sizeof(wchar_t));
    return full;
}
static wchar_t* dg_reachable(wchar_t* w) {
    bool absolute = (w[0] && w[1] == L':' && DG_IS_SEP(w[2])) || (DG_IS_SEP(w[0]) && DG_IS_SEP(w[1]));
    if (dg_is_verbatim(w) || wcslen(w) + (absolute ? 0 : GetCurrentDirectoryW(0, NULL)) < 240) return w;
    wchar_t* full = dg_verbatim(w);
    if (!full) return w;
    dg_free(w);
    return full;
}
static wchar_t* dg_unverbatim(wchar_t* p) {
    if (!wcsncmp(p, L"\\\\?\\UNC\\", 8)) { p[6] = L'\\'; return p + 6; }
    return dg_is_verbatim(p) ? p + 4 : p;
}
static dg_pc* dg_pc_new(dg_str p) {
    dg_pc* w = dg_pc_raw(p);
    return w ? dg_reachable(w) : NULL;
}
#else
static dg_pc* dg_pc_new(dg_str p) { return dg_pc_raw(p); }
#endif

static int64_t dg_fs_read_file(dg_str path, dg_str* out, dg_str* err) {
    dg_sb msg = { NULL, 0, 0 };
    dg_pc* pc = dg_pc_new(path);
    FILE* f = NULL;
    errno = EINVAL;
#ifdef _WIN32
    if (pc) f = _wfopen(pc, L"rb");
#else
    if (pc) f = fopen(pc, "rb");
#endif
    if (!f) {
        int e = errno;
        dg_free(pc);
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
    dg_free(pc);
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

static int64_t dg_fs_put(dg_str path, const void* data, int64_t len, int64_t append, dg_str* err) {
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
    bool bad = len > 0 && fwrite(data, 1, (size_t)len, f) != (size_t)len;
    if (fclose(f) != 0) bad = true;
    return bad ? dg_fs_fail(path, errno ? errno : EIO, err) : 0;
}
static int64_t dg_fs_write_text(dg_str path, dg_str text, int64_t append, dg_str* err) { return dg_fs_put(path, text.ptr, text.len, append, err); }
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
typedef struct { uint8_t* data; int64_t len, cap; } dg_u8s;
static void dg_items_set(void* list, const void* items, int64_t n, int64_t size) {
    dg_u8s* l = (dg_u8s*)list;
    if (l->cap < n) {
        l->data = (uint8_t*)dg_realloc_n(l->data, n, (size_t)size);
        l->cap = n;
    }
    if (n > 0) memcpy(l->data, items, (size_t)n * (size_t)size);
    l->len = n;
}
static void dg_u8s_set(void* list, const char* b, int64_t n) { dg_items_set(list, b, n, 1); }
static void* dg_str_start(dg_str s) { return (void*)s.ptr; }
static dg_str dg_str_given(const void* p, int64_t n) {
    dg_sb sb = { NULL, 0, 0 };
    if (n > 0) dg_sb_lit(&sb, (const char*)p, n);
    return dg_sb_finish(&sb);
}
static int64_t dg_bin_text(void* list, dg_str* out) {
    const dg_u8s* l = (const dg_u8s*)list;
    if (l->len > 0 && !dg_utf8_valid(l->data, l->len)) return 0;
    dg_sb sb = { NULL, 0, 0 };
    if (l->len > 0) dg_sb_lit(&sb, (const char*)l->data, l->len);
    dg_set_owned(out, &sb);
    return 1;
}
static void dg_bin_set(void* list, dg_str s) { dg_u8s_set(list, s.ptr, s.len); }
static int64_t dg_fs_stat(dg_str path, int64_t* size, int64_t* modified, dg_str* err) {
    DG_PC_OR_FAIL(pc, path, err);
    dg_stat_t st;
    errno = 0;
    int rc = dg_stat(pc, &st);
    int e = errno;
    dg_free(pc);
    if (rc != 0) return dg_fs_fail(path, e ? e : EIO, err);
    if (DG_IS_DIR(st.st_mode)) return dg_fs_fail(path, EISDIR, err);
    *size = (int64_t)st.st_size;
    *modified = (int64_t)st.st_mtime * 1000;
    return 0;
}
static int64_t dg_fs_read_part(dg_str path, int64_t start, int64_t max, void* out, dg_str* err) {
    DG_PC_OR_FAIL(pc, path, err);
    errno = 0;
#ifdef _WIN32
    FILE* f = _wfopen(pc, L"rb");
    bool lost = f && start && _fseeki64(f, start, SEEK_SET) != 0;
#else
    FILE* f = fopen(pc, "rb");
    bool lost = f && start && fseeko(f, (off_t)start, SEEK_SET) != 0;
#endif
    int e = errno;
    dg_free(pc);
    if (lost) fclose(f);
    if (!f || lost) return dg_fs_fail(path, e ? e : EIO, err);
    dg_u8s* l = (dg_u8s*)out;
    l->len = 0;
    while (l->len < max) {
        if (l->cap - l->len < 65536) {
            int64_t cap = l->cap * 2 < l->len + 65536 ? l->len + 65536 : l->cap * 2;
            l->data = (uint8_t*)dg_realloc_n(l->data, cap, 1);
            l->cap = cap;
        }
        int64_t want = l->cap - l->len < max - l->len ? l->cap - l->len : max - l->len;
        size_t n = fread(l->data + l->len, 1, (size_t)want, f);
        if (n == 0) break;
        l->len += (int64_t)n;
    }
    bool bad = ferror(f) != 0;
    e = errno;
    fclose(f);
    return bad ? dg_fs_fail(path, e ? e : EIO, err) : 0;
}
static int64_t dg_fs_read_bytes(dg_str path, void* out, dg_str* err) { return dg_fs_read_part(path, 0, INT64_MAX, out, err); }
static int64_t dg_fs_write_bytes(dg_str path, void* data, int64_t append, dg_str* err) {
    const dg_u8s* l = (const dg_u8s*)data;
    return dg_fs_put(path, l->data, l->len, append, err);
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
    size_t from = 1;
#ifdef _WIN32
    if (dg_is_verbatim(pc)) from = 4;
#endif
    for (size_t i = from; i <= n; i++) {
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
#ifdef _WIN32
#ifndef DG_WINDOWS_H
__declspec(dllimport) void* __stdcall FindFirstFileW(const wchar_t*, void*);
__declspec(dllimport) int __stdcall FindNextFileW(void*, void*);
__declspec(dllimport) int __stdcall FindClose(void*);
__declspec(dllimport) void* __stdcall CreateFileW(const wchar_t*, unsigned long, unsigned long, void*, unsigned long, unsigned long, void*);
__declspec(dllimport) int __stdcall CloseHandle(void*);
__declspec(dllimport) int __stdcall GetFileInformationByHandle(void*, void*);
__declspec(dllimport) int __stdcall RemoveDirectoryW(const wchar_t*);
__declspec(dllimport) int __stdcall DeleteFileW(const wchar_t*);
__declspec(dllimport) unsigned long __stdcall GetFinalPathNameByHandleW(void*, wchar_t*, unsigned long, unsigned long);
#endif
typedef struct { uint32_t attributes, times[6], size[2], tag, reserved; wchar_t name[260], short_name[14]; } dg_find;
_Static_assert(sizeof(dg_find) == 592, "WIN32_FIND_DATAW");
#define DG_BAD_HANDLE ((void*)(intptr_t)-1)
static bool dg_find_is_link(const dg_find* f) { return (f->attributes & 0x400) && (f->tag & 0x20000000); /* a name surrogate: symlink or junction */ }
static int dg_win_errno(void) {
    unsigned long e = GetLastError();
    return e == 2 || e == 3 ? ENOENT : e == 5 ? EACCES : e == 32 ? EBUSY : e == 145 ? ENOTEMPTY : e == 267 ? ENOTDIR : EIO;
}
static int64_t dg_fs_is_link(dg_str path) {
    dg_pc* pc = dg_pc_new(path);
    if (!pc) return 0;
    dg_find f;
    void* h = dg_has_wildcard(pc) ? DG_BAD_HANDLE : FindFirstFileW(pc, (void*)&f);
    dg_free(pc);
    if (h == DG_BAD_HANDLE) return 0;
    FindClose(h);
    return dg_find_is_link(&f);
}
/* The open handle denies FILE_SHARE_DELETE, so nobody can swap the directory for a link while its content is removed. */
static int dg_fs_rm_dir(const wchar_t* p) {
    void* h = CreateFileW(p, 0x81 /* LIST_DIRECTORY | READ_ATTRIBUTES */, 3 /* SHARE_READ | SHARE_WRITE */, NULL, 3 /* OPEN_EXISTING */, 0x02200000 /* BACKUP_SEMANTICS | OPEN_REPARSE_POINT */, NULL);
    if (h == DG_BAD_HANDLE) return dg_win_errno();
    uint32_t info[13];
    int e = GetFileInformationByHandle(h, (void*)info) ? 0 : dg_win_errno();
    if (!e && !(info[0] & 0x10)) e = ENOTDIR;
    if (!e && !(info[0] & 0x400)) {
        size_t n = wcslen(p);
        wchar_t* child = (wchar_t*)dg_alloc((n + 262) * sizeof(wchar_t));
        memcpy(child, p, n * sizeof(wchar_t));
        child[n] = L'\\';
        child[n + 1] = L'*';
        child[n + 2] = 0;
        dg_find* f = (dg_find*)dg_alloc(sizeof *f);
        void* it = FindFirstFileW(child, (void*)f);
        if (it == DG_BAD_HANDLE) e = dg_win_errno();
        else {
            do {
                if (!wcscmp(f->name, L".") || !wcscmp(f->name, L"..")) continue;
                wcscpy(child + n + 1, f->name);
                if (!(f->attributes & 0x10)) e = DeleteFileW(child) ? 0 : dg_win_errno();
                else e = dg_find_is_link(f) ? (RemoveDirectoryW(child) ? 0 : dg_win_errno()) : dg_fs_rm_dir(child);
            } while (!e && FindNextFileW(it, (void*)f));
            FindClose(it);
        }
        dg_free(f);
        dg_free(child);
    }
    CloseHandle(h);
    if (e) return e;
    return RemoveDirectoryW(p) ? 0 : dg_win_errno();
}
static int64_t dg_fs_remove_all(dg_str path, dg_str* err) {
    DG_PC_OR_FAIL(pc, path, err);
    wchar_t* p = dg_verbatim(pc);
    dg_free(pc);
    int e = p ? 0 : EINVAL;
    if (!e) {
        size_t n = wcslen(p);
        while (n > 7 && p[n - 1] == L'\\') p[--n] = 0;
        e = dg_fs_rm_dir(p);
        if (e == ENOTDIR) e = DeleteFileW(p) ? 0 : dg_win_errno();
    }
    dg_free(p);
    return e ? dg_fs_fail(path, e, err) : 0;
}
static int64_t dg_fs_real_path(dg_str path, dg_str* out, dg_str* err) {
    DG_PC_OR_FAIL(pc, path, err);
    void* h = CreateFileW(pc, 0, 7 /* SHARE_READ | SHARE_WRITE | SHARE_DELETE */, NULL, 3 /* OPEN_EXISTING */, 0x02000000 /* BACKUP_SEMANTICS */, NULL);
    int e = h == DG_BAD_HANDLE ? dg_win_errno() : 0;
    dg_free(pc);
    if (e) return dg_fs_fail(path, e, err);
    wchar_t* b = (wchar_t*)dg_alloc(32768 * sizeof(wchar_t));
    unsigned long n = GetFinalPathNameByHandleW(h, b, 32768, 0);
    if (n == 0 || n >= 32768) e = n ? ENAMETOOLONG : dg_win_errno();
    CloseHandle(h);
    if (!e) {
        wchar_t* p = dg_unverbatim(b);
        dg_set_owned_str(out, dg_str_from_w(p, (int)(n - (unsigned long)(p - b))));
    }
    dg_free(b);
    return e ? dg_fs_fail(path, e, err) : 0;
}
#else
#include <fcntl.h>
static int64_t dg_fs_real_path(dg_str path, dg_str* out, dg_str* err) {
#ifdef __wasi__
    (void)out;
    return dg_fs_fail(path, ENOSYS, err);
#else
    DG_PC_OR_FAIL(pc, path, err);
    char* real = realpath(pc, NULL);
    int e = errno;
    dg_free(pc);
    if (!real) return dg_fs_fail(path, e, err);
    int64_t n = (int64_t)strlen(real);
    bool text = dg_utf8_valid((const unsigned char*)real, n);
    if (text) dg_set_owned_str(out, dg_str_copy_n(real, n));
    free(real);
    return text ? 0 : dg_fs_fail(path, EILSEQ, err);
#endif
}
static int64_t dg_fs_is_link(dg_str path) {
    dg_pc* pc = dg_pc_new(path);
    if (!pc) return 0;
    struct stat st;
    int64_t r = lstat(pc, &st) == 0 && S_ISLNK(st.st_mode);
    dg_free(pc);
    return r;
}
static int dg_fs_rm_at(int at, const char* name) {
    int fd = openat(at, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) {
        int e = errno;
        if (e != ENOTDIR && e != ELOOP) return e;
        return unlinkat(at, name, 0) == 0 ? 0 : errno;
    }
    DIR* d = fdopendir(fd);
    if (!d) { int e = errno; close(fd); return e; }
    int e = 0, removed = 1;
    while (!e && removed) {
        removed = 0;
        struct dirent* de;
        while (!e && (de = readdir(d)) != NULL) {
            if (!strcmp(de->d_name, ".") || !strcmp(de->d_name, "..")) continue;
            e = dg_fs_rm_at(fd, de->d_name);
            removed = 1;
        }
        rewinddir(d);
    }
    closedir(d);
    if (e) return e;
    return unlinkat(at, name, AT_REMOVEDIR) == 0 ? 0 : errno;
}
static int64_t dg_fs_remove_all(dg_str path, dg_str* err) {
    DG_PC_OR_FAIL(pc, path, err);
    size_t n = strlen(pc);
    while (n > 1 && pc[n - 1] == '/') pc[--n] = 0;
    int e = dg_fs_rm_at(AT_FDCWD, pc);
    dg_free(pc);
    return e ? dg_fs_fail(path, e, err) : 0;
}
#endif
static void dg_fs_entry(dg_list_str* l, dg_str name, char kind, int64_t size, int64_t modified) {
    char rest[64];
    int n = snprintf(rest + 1, sizeof rest - 1, "%c %lld %lld", kind, (long long)size, (long long)modified);
    rest[0] = 0;
    dg_sb sb = { NULL, 0, 0 };
    dg_sb_str(&sb, name);
    dg_sb_lit(&sb, rest, n + 1);
    dg_drop_str(&name);
    dg_str whole = { 0 };
    dg_set_owned(&whole, &sb);
    dg_lstr_push(l, whole);
}
static int64_t dg_fs_entries(dg_str path, dg_list_str* out, dg_str* err) {
    DG_PC_OR_FAIL(pc, path, err);
    dg_list_str l = { NULL, 0, 0 };
#ifdef _WIN32
    size_t n = wcslen(pc);
    if (dg_has_wildcard(pc)) { dg_free(pc); return dg_fs_fail(path, ENOENT, err); }
    wchar_t* pat = (wchar_t*)dg_alloc((n + 3) * sizeof(wchar_t));
    memcpy(pat, pc, n * sizeof(wchar_t));
    if (n > 0 && !DG_IS_SEP(pc[n - 1]) && pc[n - 1] != L':') pat[n++] = L'\\';
    pat[n++] = L'*';
    pat[n] = 0;
    dg_find f;
    void* it = FindFirstFileW(pat, (void*)&f);
    int e = it == DG_BAD_HANDLE ? dg_win_errno() : 0;
    dg_free(pat);
    dg_free(pc);
    if (e) return dg_fs_fail(path, e == ENOENT && dg_fs_exists(path) ? ENOTDIR : e, err);
    do {
        if (!wcscmp(f.name, L".") || !wcscmp(f.name, L"..")) continue;
        bool dir = (f.attributes & 0x10) != 0;
        int64_t ticks = (int64_t)(((uint64_t)f.times[5] << 32) | f.times[4]);
        int64_t size = dir ? 0 : (int64_t)(((uint64_t)f.size[0] << 32) | f.size[1]);
        dg_fs_entry(&l, dg_str_from_w(f.name, (int)wcslen(f.name)), dg_find_is_link(&f) ? 'l' : dir ? 'd' : 'f', size, ticks / 10000 - 11644473600000LL);
    } while (FindNextFileW(it, (void*)&f));
    FindClose(it);
#else
    errno = 0;
    DIR* d = opendir(pc);
    int e = errno;
    dg_free(pc);
    if (!d) return dg_fs_fail(path, e ? e : EIO, err);
    struct dirent* de;
    while ((de = readdir(d)) != NULL) {
        if (!strcmp(de->d_name, ".") || !strcmp(de->d_name, "..")) continue;
        struct stat st;
        if (fstatat(dirfd(d), de->d_name, &st, AT_SYMLINK_NOFOLLOW) != 0) continue;
        char kind = S_ISLNK(st.st_mode) ? 'l' : S_ISDIR(st.st_mode) ? 'd' : S_ISREG(st.st_mode) ? 'f' : 'o';
        dg_fs_entry(&l, dg_str_copy_n(de->d_name, (int64_t)strlen(de->d_name)), kind, kind == 'f' ? (int64_t)st.st_size : 0, (int64_t)st.st_mtime * 1000);
    }
    closedir(d);
#endif
    if (l.len > 1) qsort(l.data, (size_t)l.len, sizeof(dg_str), dg_name_cmp);
    *out = l;
    return 0;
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
static void dg_io_flush(void) {
    fflush(stdout);
    fflush(stderr);
}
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
    dg_pc* pc = dg_pc_raw(name);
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
__declspec(dllimport) unsigned long __stdcall GetCurrentProcessId(void);
#endif
static int64_t dg_os_pid(void) {
#if defined(_WIN32)
    return (int64_t)GetCurrentProcessId();
#elif defined(__wasi__)
    return 0;
#else
    return (int64_t)getpid();
#endif
}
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
   timeout_ms < 0: none. `cwd` "" = this process's; `env` = `NAME=value` entries, each followed by a NUL. Returns 0 ok (`code`, `out`, `err` set), 1 not found, 2 permission denied,
   3 timed out (child and its descendants killed), 4 other; 1/2/4 put a message in `msg`. No shell is involved.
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
static void dg_bin_lossy(void* list, dg_str* out) {
    const dg_u8s* l = (const dg_u8s*)list;
    dg_sb raw = { NULL, 0, 0 };
    if (l->len > 0) dg_sb_lit(&raw, (const char*)l->data, l->len);
    dg_set_owned_str(out, dg_proc_text(&raw));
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
static int64_t dg_proc_run(dg_str cmd, dg_str args, int64_t timeout_ms, dg_str cwd, dg_str env, dg_str input, int64_t* code, dg_str* out, dg_str* err, dg_str* msg) {
    (void)args; (void)timeout_ms; (void)cwd; (void)env; (void)input; (void)code; (void)out; (void)err;
    return dg_proc_fail(4, cmd, "wasi không hỗ trợ chạy tiến trình con", msg);
}
#elif defined(_WIN32)
#ifndef DG_WINDOWS_H
static int64_t dg_proc_run(dg_str cmd, dg_str args, int64_t timeout_ms, dg_str cwd, dg_str env, dg_str input, int64_t* code, dg_str* out, dg_str* err, dg_str* msg) {
    (void)args; (void)timeout_ms; (void)cwd; (void)env; (void)input; (void)code; (void)out; (void)err; /* dg-cgen defines DG_WINDOWS_H whenever std.process is used */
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
            f = dg_reachable(f);
            if (dg_proc_isfile(f)) return f;
            dg_free(f);
        }
    next:
        if (path || !e) return NULL;
        d = e + 1;
    }
}
static size_t dg_proc_name_len(const wchar_t* e) {
    size_t n = 1;
    while (e[n] && e[n] != L'=') n++;
    return n;
}
static int dg_proc_env_cmp(const void* a, const void* b) { return _wcsicmp(*(wchar_t* const*)a, *(wchar_t* const*)b); }
static wchar_t* dg_proc_env(dg_str env) {
    wchar_t* mine = GetEnvironmentStringsW();
    if (!mine) return NULL;
    size_t cap = 0, n = 0, chars = 1;
    for (const wchar_t* e = mine; *e; e += wcslen(e) + 1) cap++;
    for (int64_t i = 0; i < env.len; i++) if (!env.ptr[i]) cap++;
    wchar_t** all = (wchar_t**)dg_realloc_n(NULL, (int64_t)cap + 1, sizeof *all);
    for (wchar_t* e = mine; *e; e += wcslen(e) + 1) all[n++] = e;
    size_t inherited = n, first_new = n;
    for (int64_t i = 0; i < env.len;) {
        size_t wn;
        int64_t len = (int64_t)strlen(env.ptr + i);
        wchar_t* e = dg_proc_wide(env.ptr + i, len, &wn);
        i += len + 1;
        if (!e) { while (n > first_new) dg_free(all[--n]); n = 0; break; }
        size_t nl = dg_proc_name_len(e);
        for (size_t k = 0; k < inherited; k++)
            if (all[k] && dg_proc_name_len(all[k]) == nl && _wcsnicmp(all[k], e, nl) == 0) all[k] = NULL;
        all[n++] = e;
    }
    wchar_t* block = NULL;
    if (n > 0) {
        wchar_t** sorted = (wchar_t**)dg_realloc_n(NULL, (int64_t)n, sizeof *sorted);
        size_t m = 0;
        for (size_t k = 0; k < n; k++) if (all[k]) { sorted[m++] = all[k]; chars += wcslen(all[k]) + 1; }
        qsort(sorted, m, sizeof *sorted, dg_proc_env_cmp);
        block = (wchar_t*)dg_realloc_n(NULL, (int64_t)chars + 1, sizeof *block);
        size_t at = 0;
        for (size_t k = 0; k < m; k++) { size_t l = wcslen(sorted[k]) + 1; memcpy(block + at, sorted[k], l * sizeof *block); at += l; }
        block[at] = 0;
        block[at + 1] = 0;
        dg_free(sorted);
        for (size_t k = first_new; k < n; k++) dg_free(all[k]);
    }
    dg_free(all);
    FreeEnvironmentStringsW(mine);
    return block;
}
static BOOL dg_proc_create(wchar_t* exe, wchar_t* line, wchar_t* env, wchar_t* dir, HANDLE in, HANDLE out, HANDLE err, HANDLE job, unsigned long flags, PROCESS_INFORMATION* pi) {
    STARTUPINFOEXW si;
    memset(&si, 0, sizeof si);
    si.StartupInfo.cb = sizeof si;
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = in;
    si.StartupInfo.hStdOutput = out;
    si.StartupInfo.hStdError = err;
    HANDLE inherit[3] = { in, out, err };
    SIZE_T size = 0;
    InitializeProcThreadAttributeList(NULL, 2, 0, &size);
    LPPROC_THREAD_ATTRIBUTE_LIST list = (LPPROC_THREAD_ATTRIBUTE_LIST)dg_alloc(size);
    BOOL ok = InitializeProcThreadAttributeList(list, 2, 0, &size);
    if (ok) {
        si.lpAttributeList = list;
        ok = UpdateProcThreadAttribute(list, 0, 0x00020002 /* HANDLE_LIST */, inherit, sizeof inherit, NULL, NULL) &&
             (!job || UpdateProcThreadAttribute(list, 0, 0x0002000D /* JOB_LIST */, &job, sizeof job, NULL, NULL)) &&
             CreateProcessW(exe, line, NULL, NULL, TRUE, EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | flags, env, dir, &si.StartupInfo, pi);
        DWORD e = GetLastError();
        DeleteProcThreadAttributeList(list);
        SetLastError(e);
    }
    dg_free(list);
    return ok;
}
static const char* dg_proc_dir(wchar_t** dir) {
    wchar_t* full = dg_verbatim(*dir);
    unsigned long a = full ? GetFileAttributesW(full) : INVALID_FILE_ATTRIBUTES;
    const char* why = a == INVALID_FILE_ATTRIBUTES || !(a & FILE_ATTRIBUTE_DIRECTORY) ? "thư mục làm việc không tồn tại" : NULL;
    if (!why && wcslen(full) >= 258) {
        unsigned long cap = GetShortPathNameW(full, NULL, 0);
        wchar_t* brief = (wchar_t*)dg_alloc(((size_t)cap + 1) * sizeof(wchar_t));
        unsigned long n = cap ? GetShortPathNameW(full, brief, cap) : 0;
        wchar_t* plain = dg_unverbatim(full);
        if (wcslen(plain) >= 258 && n && n < cap) plain = dg_unverbatim(brief);
        if (wcslen(plain) < 258) {
            dg_free(*dir);
            *dir = (wchar_t*)dg_alloc((wcslen(plain) + 1) * sizeof(wchar_t));
            memcpy(*dir, plain, (wcslen(plain) + 1) * sizeof(wchar_t));
        } else why = "Windows không cho thư mục làm việc dài quá 258 ký tự, và ổ đĩa này không có tên ngắn 8.3 để thay";
        dg_free(brief);
    }
    dg_free(full);
    return why;
}
typedef struct { wchar_t *exe, *line, *env, *dir; } dg_cmdline;
static void dg_proc_unprepare(dg_cmdline* cl) {
    dg_free(cl->line);
    dg_free(cl->exe);
    dg_free(cl->dir);
    dg_free(cl->env);
}
static int64_t dg_proc_prepare(dg_str cmd, dg_str args, dg_str cwd, dg_str env, dg_cmdline* cl, dg_str* msg) {
    if ((args.len > 0 && args.ptr[args.len - 1] != 0) || (env.len > 0 && env.ptr[env.len - 1] != 0)) return dg_proc_fail(4, cmd, "tham số thiếu NUL kết thúc", msg); /* S1: raw entry point */
    if (cwd.len > 0 && memchr(cwd.ptr, 0, (size_t)cwd.len)) return dg_proc_fail(4, cmd, "thư mục làm việc không hợp lệ", msg);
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
    size_t dn = 0;
    wchar_t* dir = cwd.len > 0 ? dg_proc_wide(cwd.ptr, cwd.len, &dn) : NULL;
    const char* why = cwd.len == 0 ? NULL : dir ? dg_proc_dir(&dir) : "thư mục làm việc không hợp lệ";
    wchar_t* block = env.len > 0 ? dg_proc_env(env) : NULL;
    if (env.len > 0 && !block) why = "biến môi trường không hợp lệ";
    if (why) {
        dg_free(line); dg_free(exe); dg_free(dir); dg_free(block);
        return dg_proc_fail(4, cmd, why, msg);
    }
    *cl = (dg_cmdline){ exe, line, block, dir };
    return 0;
}
static int64_t dg_proc_start_error(dg_str cmd, unsigned long le, dg_str* msg) {
    if (le == ERROR_FILE_NOT_FOUND || le == ERROR_PATH_NOT_FOUND) return dg_proc_fail(1, cmd, NULL, msg);
    if (le == ERROR_ACCESS_DENIED) return dg_proc_fail(2, cmd, "không có quyền thực thi", msg);
    char why[64];
    snprintf(why, sizeof why, "không chạy được (mã lỗi %lu)", le);
    return dg_proc_fail(4, cmd, why, msg);
}
static int64_t dg_proc_run(dg_str cmd, dg_str args, int64_t timeout_ms, dg_str cwd, dg_str env, dg_str input, int64_t* code, dg_str* out, dg_str* err, dg_str* msg) {
    dg_cmdline cl;
    int64_t bad = dg_proc_prepare(cmd, args, cwd, env, &cl, msg);
    if (bad) return bad;
    SECURITY_ATTRIBUTES sa;
    memset(&sa, 0, sizeof sa);
    sa.nLength = sizeof sa;
    sa.bInheritHandle = TRUE;
    HANDLE in = NULL, feed = NULL;
    HANDLE rd[2] = { NULL, NULL }, wr[2] = { NULL, NULL };
    bool ok;
    if (input.len > 0) {
        unsigned long nowait = PIPE_NOWAIT;
        ok = CreatePipe(&in, &feed, &sa, 65536) && SetHandleInformation(feed, HANDLE_FLAG_INHERIT, 0) && SetNamedPipeHandleState(feed, &nowait, NULL, NULL);
    } else {
        in = CreateFileW(L"NUL", GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, &sa, OPEN_EXISTING, 0, NULL);
        ok = in != INVALID_HANDLE_VALUE;
    }
    ok = ok && CreatePipe(&rd[0], &wr[0], &sa, 0) && CreatePipe(&rd[1], &wr[1], &sa, 0);
    if (ok) { SetHandleInformation(rd[0], HANDLE_FLAG_INHERIT, 0); SetHandleInformation(rd[1], HANDLE_FLAG_INHERIT, 0); }
    HANDLE job = ok ? CreateJobObjectW(NULL, NULL) : NULL;
    ok = ok && job;
    PROCESS_INFORMATION pi;
    memset(&pi, 0, sizeof pi);
    BOOL created = ok && dg_proc_create(cl.exe, cl.line, cl.env, cl.dir, in, wr[0], wr[1], job, 0, &pi);
    unsigned long le = GetLastError();
    HANDLE all[3] = { in, wr[0], wr[1] };
    for (int i = 0; i < 3; i++) if (all[i] && all[i] != INVALID_HANDLE_VALUE) CloseHandle(all[i]);
    dg_proc_unprepare(&cl);
    if (!created) {
        for (int i = 0; i < 2; i++) if (rd[i]) CloseHandle(rd[i]);
        if (feed) CloseHandle(feed);
        if (job) CloseHandle(job);
        if (!ok) return dg_proc_fail(4, cmd, "không tạo được pipe", msg);
        return dg_proc_start_error(cmd, le, msg);
    }
    CloseHandle(pi.hThread);
    dg_sb bufs[2] = { { NULL, 0, 0 }, { NULL, 0, 0 } };
    int64_t deadline = timeout_ms >= 0 ? dg_deadline(dg_time_now_ms(), timeout_ms) : 0;
    bool timed = false;
    char chunk[65536];
    int64_t fed = 0;
    for (;;) {
        bool exited = WaitForSingleObject(pi.hProcess, 0) == WAIT_OBJECT_0, got = false;
        if (feed) {
            unsigned long n = 0;
            int64_t left = input.len - fed;
            bool open = left > 0 && WriteFile(feed, input.ptr + fed, (unsigned long)(left < 4096 ? left : 4096), &n, NULL);
            fed += (int64_t)n;
            if (n > 0) got = true;
            if (!open || fed == input.len) { CloseHandle(feed); feed = NULL; }
        }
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
    if (feed) CloseHandle(feed);
    if (!timed) {
        int64_t left = timeout_ms >= 0 ? deadline - dg_time_now_ms() : -1;
        if (timeout_ms >= 0 && left < 0) left = 0;
        if (WaitForSingleObject(pi.hProcess, left < 0 ? INFINITE : (unsigned long)(left > 0xfffffffeLL ? 0xfffffffeLL : left)) != WAIT_OBJECT_0) timed = true;
    }
    if (timed) {
        TerminateJobObject(job, 1);
        WaitForSingleObject(pi.hProcess, INFINITE);
    }
    unsigned long ec = 0;
    GetExitCodeProcess(pi.hProcess, &ec);
    CloseHandle(pi.hProcess);
    CloseHandle(job);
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
static char** dg_proc_env(dg_str env) {
    int64_t n = 0, k = 0;
    while (DG_ENVIRON && DG_ENVIRON[n]) n++;
    for (int64_t i = 0; i < env.len; i++) if (!env.ptr[i]) n++;
    char** all = (char**)dg_realloc_n(NULL, n + 1, sizeof *all);
    for (char** e = DG_ENVIRON; e && *e; e++) all[k++] = *e;
    int64_t inherited = k;
    for (int64_t i = 0; i < env.len; i += (int64_t)strlen(env.ptr + i) + 1) {
        const char* e = env.ptr + i;
        size_t nl = strcspn(e, "=") + 1;
        for (int64_t j = 0; j < inherited; j++)
            if (strncmp(all[j], e, nl) == 0) { all[j] = all[--inherited]; all[inherited] = all[--k]; j--; }
        all[k++] = (char*)e;
    }
    all[k] = NULL;
    return all;
}
static ssize_t dg_proc_feed(int fd, const char* p, size_t n) {
    sigset_t pipe_set, old, pending;
    sigemptyset(&pipe_set);
    sigaddset(&pipe_set, SIGPIPE);
    pthread_sigmask(SIG_BLOCK, &pipe_set, &old);
    ssize_t w = write(fd, p, n);
    int e = errno;
    if (w < 0 && e == EPIPE && sigpending(&pending) == 0 && sigismember(&pending, SIGPIPE)) {
        int got;
        sigwait(&pipe_set, &got);
    }
    pthread_sigmask(SIG_SETMASK, &old, NULL);
    errno = e;
    return w;
}
typedef struct { char *cmd, *prog, *dir; char **argv, **env; } dg_cmdline;
static void dg_proc_unprepare(dg_cmdline* cl) {
    if (cl->env != DG_ENVIRON) dg_free(cl->env);
    if (cl->prog != cl->cmd) dg_free(cl->prog);
    dg_free(cl->dir);
    dg_free(cl->cmd);
    dg_free(cl->argv);
}
static int64_t dg_proc_prepare(dg_str cmd, dg_str args, dg_str cwd, dg_str env, dg_cmdline* cl, dg_str* msg) {
    if ((args.len > 0 && args.ptr[args.len - 1] != 0) || (env.len > 0 && env.ptr[env.len - 1] != 0)) return dg_proc_fail(4, cmd, "tham số thiếu NUL kết thúc", msg); /* S1: raw entry point */
    if (cwd.len > 0 && memchr(cwd.ptr, 0, (size_t)cwd.len)) return dg_proc_fail(4, cmd, "thư mục làm việc không hợp lệ", msg);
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
    char* dir = cwd.len > 0 ? (char*)dg_pc_new(cwd) : NULL;
    struct stat ds;
    if (dir && (stat(dir, &ds) != 0 || !S_ISDIR(ds.st_mode))) {
        dg_free(c); dg_free(argv); dg_free(dir);
        return dg_proc_fail(4, cmd, "thư mục làm việc không tồn tại", msg);
    }
    char* prog = c;
    if (dir && c[0] != '/' && strchr(c, '/')) {
        char here[4096];
        if (getcwd(here, sizeof here)) {
            size_t hl = strlen(here), cl = strlen(c);
            prog = (char*)dg_alloc(hl + cl + 2);
            memcpy(prog, here, hl);
            prog[hl] = '/';
            memcpy(prog + hl + 1, c, cl + 1);
        }
    }
    *cl = (dg_cmdline){ c, prog, dir, argv, env.len > 0 ? dg_proc_env(env) : DG_ENVIRON };
    return 0;
}
static int64_t dg_proc_start_error(dg_str cmd, int rc, dg_str* msg) {
    if (rc == ENOENT || rc == ENOTDIR) return dg_proc_fail(1, cmd, NULL, msg);
    if (rc == EACCES || rc == EPERM) return dg_proc_fail(2, cmd, "không có quyền thực thi", msg);
    return dg_proc_fail(4, cmd, strerror(rc), msg);
}
static bool dg_pipe(int p[2]) {
#ifdef __linux__
    extern int pipe2(int[2], int);
    if (pipe2(p, O_CLOEXEC) == 0) return true;
#else
    if (pipe(p) == 0) {
        for (int i = 0; i < 2; i++) fcntl(p[i], F_SETFD, FD_CLOEXEC);
        return true;
    }
#endif
    p[0] = p[1] = -1;
    return false;
}
static void dg_proc_chdir(posix_spawn_file_actions_t* fa, const char* dir) {
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wdeprecated-declarations"
    if (dir) posix_spawn_file_actions_addchdir_np(fa, dir);
#pragma GCC diagnostic pop
}
static int64_t dg_proc_run(dg_str cmd, dg_str args, int64_t timeout_ms, dg_str cwd, dg_str env, dg_str input, int64_t* code, dg_str* out, dg_str* err, dg_str* msg) {
    dg_cmdline cl;
    int64_t bad = dg_proc_prepare(cmd, args, cwd, env, &cl, msg);
    if (bad) return bad;
    int p6[6] = { -1, -1, -1, -1, -1, -1 };
    bool piped = dg_pipe(p6) && dg_pipe(p6 + 2) && (input.len == 0 || dg_pipe(p6 + 4));
    if (!piped) {
        for (int i = 0; i < 6; i++) if (p6[i] >= 0) close(p6[i]);
        dg_proc_unprepare(&cl);
        return dg_proc_fail(4, cmd, "không tạo được pipe", msg);
    }
    int *po = p6, *pe = p6 + 2, *pi = p6 + 4;
    if (pi[1] >= 0) fcntl(pi[1], F_SETFL, O_NONBLOCK);
    posix_spawn_file_actions_t fa;
    posix_spawn_file_actions_init(&fa);
    if (pi[0] >= 0) posix_spawn_file_actions_adddup2(&fa, pi[0], 0);
    else posix_spawn_file_actions_addopen(&fa, 0, "/dev/null", O_RDONLY, 0);
    posix_spawn_file_actions_adddup2(&fa, po[1], 1);
    posix_spawn_file_actions_adddup2(&fa, pe[1], 2);
    dg_proc_chdir(&fa, cl.dir);
    posix_spawnattr_t at;
    posix_spawnattr_init(&at);
    if (timeout_ms >= 0) {
        posix_spawnattr_setflags(&at, POSIX_SPAWN_SETPGROUP);
        posix_spawnattr_setpgroup(&at, 0);
    }
    fflush(stdout);
    pid_t pid = 0;
    int slot = timeout_ms >= 0 ? dg_group_reserve() : -1;
    int rc = posix_spawnp(&pid, cl.prog, &fa, &at, cl.argv, cl.env);
    dg_group_set(slot, rc == 0 ? (int)pid : 0);
    posix_spawnattr_destroy(&at);
    posix_spawn_file_actions_destroy(&fa);
    close(po[1]);
    close(pe[1]);
    if (pi[0] >= 0) close(pi[0]);
    if (rc != 0 && pi[1] >= 0) close(pi[1]);
    dg_proc_unprepare(&cl);
    if (rc != 0) {
        close(po[0]);
        close(pe[0]);
        return dg_proc_start_error(cmd, rc, msg);
    }
    dg_sb bufs[2] = { { NULL, 0, 0 }, { NULL, 0, 0 } };
    int fds[3] = { po[0], pe[0], pi[1] };
    int64_t fed = 0;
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
        struct pollfd p[3] = { { fds[0], POLLIN, 0 }, { fds[1], POLLIN, 0 }, { fds[2], POLLOUT, 0 } };
        if (poll(p, 3, wait) < 0) { if (errno == EINTR) continue; break; }
        if (fds[2] >= 0 && p[2].revents) {
            ssize_t n = dg_proc_feed(fds[2], input.ptr + fed, (size_t)(input.len - fed));
            if (n > 0) fed += n;
            if (fed == input.len || (n < 0 && errno != EINTR && errno != EAGAIN)) { close(fds[2]); fds[2] = -1; }
        }
        for (int i = 0; i < 2; i++) {
            if (fds[i] < 0 || !p[i].revents) continue;
            ssize_t n = read(fds[i], chunk, sizeof chunk);
            if (n > 0) dg_sb_lit(&bufs[i], chunk, (int64_t)n);
            else if (n == 0 || (errno != EINTR && errno != EAGAIN)) { close(fds[i]); fds[i] = -1; }
        }
    }
    for (int i = 0; i < 3; i++) if (fds[i] >= 0) close(fds[i]);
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
        kill(-pid, SIGKILL);
        kill(pid, SIGKILL);
        while (waitpid(pid, &st, 0) < 0 && errno == EINTR) {}
        dg_group_set(slot, 0);
        dg_free(bufs[0].mem);
        dg_free(bufs[1].mem);
        return dg_proc_fail(3, cmd, NULL, msg);
    }
    dg_group_set(slot, 0);
    *code = WIFEXITED(st) ? WEXITSTATUS(st) : (WIFSIGNALED(st) ? 128 + WTERMSIG(st) : 1);
    dg_set_owned_str(out, dg_proc_text(&bufs[0]));
    dg_set_owned_str(err, dg_proc_text(&bufs[1]));
    return 0;
}
#endif

/* ---------------------------------------------------------------- std.process: children that run alongside the program */
#ifdef DG_THREADS
#ifdef __wasm__
static int64_t dg_child_start(dg_str cmd, dg_str args, dg_str cwd, dg_str env, int64_t modes, dg_str outf, dg_str errf, int64_t* id, dg_str* msg) {
    (void)args; (void)cwd; (void)env; (void)modes; (void)outf; (void)errf; (void)id;
    return dg_proc_fail(4, cmd, "wasi không hỗ trợ chạy tiến trình con", msg);
}
static int64_t dg_child_key(int64_t id) { (void)id; return 0; }
static int64_t dg_child_pid(int64_t id) { (void)id; return 0; }
static int64_t dg_child_read(int64_t id, int64_t which, int64_t max, void* out) { (void)id; (void)which; (void)max; (void)out; return 1; }
static int64_t dg_child_line(int64_t id, int64_t which, dg_str* out) { (void)id; (void)which; (void)out; return 1; }
static int64_t dg_child_write(int64_t id, void* data, int64_t off, int64_t* n) { (void)id; (void)data; (void)off; (void)n; return 1; }
static void dg_child_end_input(int64_t id) { (void)id; }
static int64_t dg_child_status(int64_t id, int64_t* code) { (void)id; (void)code; return 2; }
static void dg_child_kill(int64_t id) { (void)id; }
static void dg_child_close(int64_t id) { (void)id; }
#else
enum { DG_KID_CAP = 1 << 18, DG_KID_LINE = 1 << 24, DG_KID_CHUNK = 1 << 16, DG_KID_NOTHING = 0, DG_KID_PIPED, DG_KID_INHERIT, DG_KID_FILE };
typedef struct { char* p; int64_t head, len, cap, limit, seen; } dg_kbuf;
typedef struct dg_kid {
    int64_t refs, key, pid, code;
    dg_mutex m;
    dg_kbuf buf[3];
    bool live[3];
    bool end_in, exited, closing, outlive;
#ifdef _WIN32
    HANDLE proc, job, wake, pipe[3];
#else
    int pipe[3], wake[2], slot;
    bool group, lost;
#endif
} dg_kid;
typedef struct { dg_kid* k; uint32_t gen; } dg_kid_slot;
static DG_EXEC_OWN dg_kid_slot* dg_kids;
static DG_EXEC_OWN int64_t dg_nkids;

static void dg_kbuf_add(dg_kbuf* b, const char* p, int64_t n) {
    if (b->head > 0 && b->head + b->len + n > b->cap && b->head >= b->len) {
        memcpy(b->p, b->p + b->head, (size_t)b->len);
        b->head = 0;
    }
    if (b->head + b->len + n > b->cap) {
        int64_t cap = b->cap ? b->cap : 4096;
        while (cap < b->head + b->len + n) cap *= 2;
        b->p = (char*)realloc(b->p, (size_t)cap);
        if (!b->p) dg_panic_oom();
        b->cap = cap;
    }
    memcpy(b->p + b->head + b->len, p, (size_t)n);
    b->len += n;
}
static void dg_kbuf_drop(dg_kbuf* b, int64_t n) {
    b->len -= n;
    b->head = b->len > 0 ? b->head + n : 0;
    b->seen = 0;
}
static void dg_kid_wake(dg_kid* k) {
#ifdef _WIN32
    SetEvent(k->wake);
#else
    ssize_t n = write(k->wake[1], "", 1);
    (void)n;
#endif
}
static void dg_kid_release(dg_kid* k) {
    if (DG_ATOMIC_ADD(&k->refs, -1) != 0) return;
#ifdef _WIN32
    if (k->proc) CloseHandle(k->proc);
    if (k->job) CloseHandle(k->job);
    if (k->wake) CloseHandle(k->wake);
#else
    int st;
    dg_group_set(k->slot, 0);
    if (k->pid > 0 && !k->lost) while (waitpid((pid_t)k->pid, &st, 0) < 0 && errno == EINTR) {}
    close(k->wake[0]);
    close(k->wake[1]);
#endif
    for (int i = 0; i < 3; i++) free(k->buf[i].p);
    dg_mutex_destroy(&k->m);
    free(k);
}
static void dg_kid_os_close(dg_kid* k, int i) {
#ifdef _WIN32
    if (k->pipe[i]) CloseHandle(k->pipe[i]);
    k->pipe[i] = NULL;
#else
    if (k->pipe[i] >= 0) close(k->pipe[i]);
    k->pipe[i] = -1;
#endif
}
static void dg_kid_shut(dg_kid* k, int i) {
    dg_lock(&k->m);
    k->live[i] = false;
    if (i == 0) k->buf[0].head = k->buf[0].len = 0;
    dg_unlock(&k->m);
    dg_kid_os_close(k, i);
    dg_key_post(&dg_main_in, k->key, 0);
}
static void dg_kid_exited(dg_kid* k, int64_t code) {
    dg_lock(&k->m);
    k->exited = true;
    k->code = code;
    dg_unlock(&k->m);
    dg_key_post(&dg_main_in, k->key, 0);
}
static void dg_kid_got(dg_kid* k, int i, const char* p, int64_t n) {
    if (n <= 0) return;
    dg_lock(&k->m);
    dg_kbuf_add(&k->buf[i], p, n);
    dg_unlock(&k->m);
    dg_key_post(&dg_main_in, k->key, 0);
}
static void dg_kid_pump_end(dg_kid* k) {
    for (int i = 0; i < 3; i++) if (k->live[i]) dg_kid_shut(k, i);
    dg_key_post(&dg_main_in, k->key, 1);
    dg_kid_release(k);
}
#ifdef _WIN32
static void dg_kid_kill(dg_kid* k) { if (k->job) TerminateJobObject(k->job, 1); else if (!k->exited) TerminateProcess(k->proc, 1); }
static bool dg_kid_begin(dg_kid* k, int i, char* buf, int64_t n, OVERLAPPED* ov) {
    HANDLE ev = ov->hEvent;
    memset(ov, 0, sizeof *ov);
    ov->hEvent = ev;
    BOOL ok = i ? ReadFile(k->pipe[i], buf, DG_KID_CHUNK, NULL, ov) : WriteFile(k->pipe[i], buf, (DWORD)n, NULL, ov);
    if (ok || GetLastError() == ERROR_IO_PENDING) return true;
    dg_kid_shut(k, i);
    return false;
}
static DWORD WINAPI dg_kid_pump(LPVOID arg) {
    dg_kid* k = (dg_kid*)arg;
    char* bufs = (char*)malloc((size_t)DG_KID_CHUNK * 3);
    OVERLAPPED ov[3];
    memset(ov, 0, sizeof ov);
    bool busy[3] = { false, false, false }, exited = false;
    for (int i = 0; i < 3; i++) ov[i].hEvent = CreateEventW(NULL, TRUE, FALSE, NULL);
    if (!bufs || !ov[0].hEvent || !ov[1].hEvent || !ov[2].hEvent) dg_panic_oom();
    for (;;) {
        int64_t n = 0;
        bool begin[3];
        dg_lock(&k->m);
        bool closing = k->closing, end_in = false;
        if (k->live[0] && !busy[0]) {
            n = k->buf[0].len < DG_KID_CHUNK ? k->buf[0].len : DG_KID_CHUNK;
            if (n > 0) {
                memcpy(bufs, k->buf[0].p + k->buf[0].head, (size_t)n);
                dg_kbuf_drop(&k->buf[0], n);
            } else end_in = k->end_in;
        }
        begin[0] = n > 0;
        for (int i = 1; i < 3; i++) begin[i] = k->live[i] && !busy[i] && k->buf[i].len < k->buf[i].limit;
        dg_unlock(&k->m);
        if (closing) break;
        if (end_in) dg_kid_shut(k, 0);
        if (n > 0) dg_key_post(&dg_main_in, k->key, 0);
        for (int i = 0; i < 3; i++) if (begin[i]) busy[i] = dg_kid_begin(k, i, bufs + (size_t)i * DG_KID_CHUNK, n, &ov[i]);
        if (exited && !k->live[1] && !k->live[2]) break;
        HANDLE hs[5] = { k->wake };
        int which[5] = { -1 };
        DWORD nh = 1;
        if (!exited) { which[nh] = -2; hs[nh++] = k->proc; }
        for (int i = 0; i < 3; i++) if (busy[i]) { which[nh] = i; hs[nh++] = ov[i].hEvent; }
        DWORD at = WaitForMultipleObjects(nh, hs, FALSE, INFINITE);
        if (at >= nh) break;
        int i = which[at];
        if (i == -2) {
            DWORD ec = 1;
            GetExitCodeProcess(k->proc, &ec);
            exited = true;
            dg_kid_exited(k, (int64_t)ec);
        } else if (i >= 0) {
            DWORD got = 0;
            BOOL ok = GetOverlappedResult(k->pipe[i], &ov[i], &got, FALSE);
            busy[i] = false;
            if (!ok) dg_kid_shut(k, i);
            else if (i > 0) dg_kid_got(k, i, bufs + (size_t)i * DG_KID_CHUNK, (int64_t)got);
        }
    }
    for (int i = 0; i < 3; i++) {
        DWORD got;
        if (busy[i]) { CancelIoEx(k->pipe[i], &ov[i]); GetOverlappedResult(k->pipe[i], &ov[i], &got, TRUE); }
        CloseHandle(ov[i].hEvent);
    }
    free(bufs);
    dg_kid_pump_end(k);
    return 0;
}
static bool dg_kid_pipe(bool we_read, HANDLE* ours, HANDLE* theirs) {
    static int64_t seq;
    LARGE_INTEGER now;
    QueryPerformanceCounter(&now);
    char name[96];
    wchar_t wide[96];
    int n = snprintf(name, sizeof name, "\\\\.\\pipe\\dg-%lu-%lld-%lld", (unsigned long)GetCurrentProcessId(), (long long)DG_ATOMIC_ADD(&seq, 1), (long long)now.QuadPart);
    for (int i = 0; i <= n; i++) wide[i] = (wchar_t)name[i];
    SECURITY_ATTRIBUTES sa = { sizeof sa, NULL, TRUE };
    HANDLE a = CreateNamedPipeW(wide, (we_read ? PIPE_ACCESS_INBOUND : PIPE_ACCESS_OUTBOUND) | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 65536, 65536, 0, NULL);
    if (a == INVALID_HANDLE_VALUE) return false;
    HANDLE b = CreateFileW(wide, we_read ? GENERIC_WRITE : GENERIC_READ, 0, &sa, OPEN_EXISTING, 0, NULL);
    if (b == INVALID_HANDLE_VALUE) { CloseHandle(a); return false; }
    *ours = a;
    *theirs = b;
    return true;
}
static bool dg_kid_std(dg_kid* k, int i, int64_t mode, dg_str file, HANDLE* theirs) {
    SECURITY_ATTRIBUTES sa = { sizeof sa, NULL, TRUE };
    if (mode == DG_KID_PIPED) return k->live[i] = dg_kid_pipe(i > 0, &k->pipe[i], theirs);
    if (mode == DG_KID_INHERIT) {
        HANDLE h = GetStdHandle(i == 0 ? STD_INPUT_HANDLE : i == 1 ? STD_OUTPUT_HANDLE : STD_ERROR_HANDLE), me = GetCurrentProcess();
        if (h && h != INVALID_HANDLE_VALUE && DuplicateHandle(me, h, me, theirs, 0, TRUE, DUPLICATE_SAME_ACCESS)) return true;
    }
    if (mode == DG_KID_FILE) {
        wchar_t* path = dg_pc_new(file);
        if (!path) return false;
        *theirs = CreateFileW(path, FILE_APPEND_DATA | SYNCHRONIZE, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, &sa, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
        dg_free(path);
    } else *theirs = CreateFileW(L"NUL", i ? GENERIC_WRITE : GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, &sa, OPEN_EXISTING, 0, NULL);
    if (*theirs != INVALID_HANDLE_VALUE) return true;
    *theirs = NULL;
    return false;
}
static int64_t dg_kid_open(dg_kid* k, dg_str cmd, dg_str args, dg_str cwd, dg_str env, const int64_t* mode, const dg_str* file, dg_str* msg) {
    dg_cmdline cl;
    int64_t bad = dg_proc_prepare(cmd, args, cwd, env, &cl, msg);
    if (bad) return bad;
    HANDLE std[3] = { NULL, NULL, NULL };
    const char* why = NULL;
    fflush(stdout);
    for (int i = 0; i < 3 && !why; i++)
        if (!dg_kid_std(k, i, mode[i], file[i], &std[i])) why = mode[i] == DG_KID_FILE ? "không mở được file đầu ra" : "không tạo được pipe";
    k->wake = CreateEventW(NULL, FALSE, FALSE, NULL);
    if (!k->outlive) k->job = CreateJobObjectW(NULL, NULL);
    if (k->job) {
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION li;
        memset(&li, 0, sizeof li);
        li.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(k->job, JobObjectExtendedLimitInformation, &li, sizeof li);
    }
    if (!why && (!k->wake || (!k->outlive && !k->job))) why = "không tạo được pipe";
    bool own = mode[0] != DG_KID_INHERIT && mode[1] != DG_KID_INHERIT && mode[2] != DG_KID_INHERIT;
    PROCESS_INFORMATION pi;
    memset(&pi, 0, sizeof pi);
    BOOL ok = !why && dg_proc_create(cl.exe, cl.line, cl.env, cl.dir, std[0], std[1], std[2], k->job, own ? CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP : 0, &pi);
    unsigned long le = GetLastError();
    for (int i = 0; i < 3; i++) if (std[i]) CloseHandle(std[i]);
    dg_proc_unprepare(&cl);
    if (why) return dg_proc_fail(4, cmd, why, msg);
    if (!ok) return dg_proc_start_error(cmd, le, msg);
    CloseHandle(pi.hThread);
    k->proc = pi.hProcess;
    k->pid = (int64_t)pi.dwProcessId;
    return 0;
}
static void dg_kid_threads(dg_kid* k) {
    k->refs++;
    HANDLE h = CreateThread(NULL, 0, dg_kid_pump, k, 0, NULL);
    if (!h) dg_panic_cstr("không tạo được thread");
    CloseHandle(h);
}
#else
static void dg_kid_kill(dg_kid* k) {
    if (k->lost) return;
    if (k->group) kill(-(pid_t)k->pid, SIGKILL);
    kill((pid_t)k->pid, SIGKILL);
}
static void* dg_kid_reaper(void* arg) {
    dg_kid* k = (dg_kid*)arg;
    siginfo_t si;
    memset(&si, 0, sizeof si);
    int rc;
    do rc = waitid(P_PID, (id_t)k->pid, &si, WEXITED | WNOWAIT);
    while (rc < 0 && errno == EINTR);
    if (rc < 0) {
        dg_lock(&k->m);
        k->lost = true;
        dg_unlock(&k->m);
    }
    dg_kid_exited(k, rc < 0 ? 1 : si.si_code == CLD_EXITED ? si.si_status : 128 + si.si_status);
    dg_kid_wake(k);
    dg_kid_release(k);
    return NULL;
}
static void dg_kid_feed(dg_kid* k) {
    dg_lock(&k->m);
    dg_kbuf* b = &k->buf[0];
    ssize_t n = b->len > 0 ? write(k->pipe[0], b->p + b->head, (size_t)b->len) : 0;
    bool broken = n < 0 && errno != EAGAIN && errno != EINTR;
    if (n > 0) dg_kbuf_drop(b, n);
    dg_unlock(&k->m);
    if (broken) dg_kid_shut(k, 0);
    else if (n > 0) dg_key_post(&dg_main_in, k->key, 0);
}
static void* dg_kid_pump(void* arg) {
    dg_kid* k = (dg_kid*)arg;
    sigset_t all;
    sigfillset(&all);
    pthread_sigmask(SIG_BLOCK, &all, NULL);
    char* buf = (char*)malloc(DG_KID_CHUNK);
    if (!buf) dg_panic_oom();
    for (;;) {
        dg_lock(&k->m);
        bool closing = k->closing, exited = k->exited, end_in = k->live[0] && k->end_in && k->buf[0].len == 0;
        struct pollfd p[4] = { { k->wake[0], POLLIN, 0 }, { k->live[0] ? k->pipe[0] : -1, k->buf[0].len > 0 ? POLLOUT : 0, 0 }, { -1, POLLIN, 0 }, { -1, POLLIN, 0 } };
        for (int i = 1; i < 3; i++) if (k->live[i] && k->buf[i].len < k->buf[i].limit) p[i + 1].fd = k->pipe[i];
        dg_unlock(&k->m);
        if (closing || (exited && !k->live[1] && !k->live[2])) break;
        if (end_in) { dg_kid_shut(k, 0); continue; }
        if (poll(p, 4, -1) < 0) continue;
        if (p[0].revents) {
            ssize_t n = read(k->wake[0], buf, 64);
            (void)n;
        }
        if (p[1].revents & (POLLERR | POLLNVAL)) dg_kid_shut(k, 0);
        else if (p[1].revents) dg_kid_feed(k);
        for (int i = 1; i < 3; i++) {
            if (p[i + 1].fd < 0 || !p[i + 1].revents) continue;
            ssize_t n = read(k->pipe[i], buf, DG_KID_CHUNK);
            if (n > 0) dg_kid_got(k, i, buf, n);
            else if (n == 0 || (errno != EAGAIN && errno != EINTR)) dg_kid_shut(k, i);
        }
    }
    free(buf);
    dg_kid_pump_end(k);
    return NULL;
}
static void dg_kid_at_exit(void) { dg_groups_forward(SIGKILL); }
static bool dg_kid_std(dg_kid* k, int i, int64_t mode, dg_str file, int* theirs) {
    if (mode == DG_KID_INHERIT) return true;
    if (mode == DG_KID_PIPED) {
        int p[2];
        if (!dg_pipe(p)) return false;
        *theirs = p[i > 0];
        k->pipe[i] = p[i == 0];
        fcntl(k->pipe[i], F_SETFL, O_NONBLOCK);
        return k->live[i] = true;
    }
    if (mode == DG_KID_FILE) {
        if (memchr(file.ptr, 0, (size_t)file.len)) return false;
        char* path = (char*)dg_pc_new(file);
        *theirs = open(path, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644);
        dg_free(path);
    } else *theirs = open("/dev/null", (i ? O_WRONLY : O_RDONLY) | O_CLOEXEC);
    return *theirs >= 0;
}
static int64_t dg_kid_open(dg_kid* k, dg_str cmd, dg_str args, dg_str cwd, dg_str env, const int64_t* mode, const dg_str* file, dg_str* msg) {
    dg_cmdline cl;
    int64_t bad = dg_proc_prepare(cmd, args, cwd, env, &cl, msg);
    if (bad) return bad;
    int std[3] = { -1, -1, -1 };
    const char* why = NULL;
    fflush(stdout);
    for (int i = 0; i < 3 && !why; i++)
        if (!dg_kid_std(k, i, mode[i], file[i], &std[i])) why = mode[i] == DG_KID_FILE ? "không mở được file đầu ra" : "không tạo được pipe";
    if (!why && !dg_pipe(k->wake)) why = "không tạo được pipe";
    if (!why) for (int i = 0; i < 2; i++) fcntl(k->wake[i], F_SETFL, O_NONBLOCK);
    int rc = 0;
    pid_t pid = 0;
    if (!why) {
        static bool hooked;
        if (!hooked) { hooked = true; atexit(dg_kid_at_exit); }
        k->group = mode[0] != DG_KID_INHERIT && mode[1] != DG_KID_INHERIT && mode[2] != DG_KID_INHERIT;
        posix_spawn_file_actions_t fa;
        posix_spawn_file_actions_init(&fa);
        for (int i = 0; i < 3; i++) if (std[i] >= 0) posix_spawn_file_actions_adddup2(&fa, std[i], i);
        dg_proc_chdir(&fa, cl.dir);
        posix_spawnattr_t at;
        posix_spawnattr_init(&at);
        if (k->group) {
            posix_spawnattr_setflags(&at, POSIX_SPAWN_SETPGROUP);
            posix_spawnattr_setpgroup(&at, 0);
        }
        if (k->group && !k->outlive) k->slot = dg_group_reserve();
        rc = posix_spawnp(&pid, cl.prog, &fa, &at, cl.argv, cl.env);
        dg_group_set(k->slot, rc == 0 ? (int)pid : 0);
        posix_spawnattr_destroy(&at);
        posix_spawn_file_actions_destroy(&fa);
    }
    for (int i = 0; i < 3; i++) if (std[i] >= 0) close(std[i]);
    dg_proc_unprepare(&cl);
    if (why) return dg_proc_fail(4, cmd, why, msg);
    if (rc != 0) { k->slot = -1; return dg_proc_start_error(cmd, rc, msg); }
    k->pid = (int64_t)pid;
    return 0;
}
static void dg_kid_threads(dg_kid* k) {
    pthread_attr_t a;
    pthread_t th;
    pthread_attr_init(&a);
    pthread_attr_setdetachstate(&a, PTHREAD_CREATE_DETACHED);
    pthread_attr_setstacksize(&a, (size_t)1 << 20);
    k->refs += 2;
    if (pthread_create(&th, &a, dg_kid_pump, k) != 0 || pthread_create(&th, &a, dg_kid_reaper, k) != 0) dg_panic_cstr("không tạo được thread");
    pthread_attr_destroy(&a);
}
#endif
static dg_kid* dg_kid_get(int64_t id) {
    dg_main_only();
    int64_t at = id & 0xffffffff;
    return id >= 0 && at < dg_nkids && dg_kids[at].gen == (uint32_t)(id >> 32) ? dg_kids[at].k : NULL;
}
static int64_t dg_kid_put(dg_kid* k) {
    int64_t at = 0;
    while (at < dg_nkids && (dg_kids[at].k || dg_kids[at].gen == 0x7fffffff)) at++;
    if (at == dg_nkids) {
        int64_t n = dg_nkids ? dg_nkids * 2 : 8;
        dg_kids = (dg_kid_slot*)realloc(dg_kids, (size_t)n * sizeof *dg_kids);
        if (!dg_kids) dg_panic_oom();
        memset(dg_kids + dg_nkids, 0, (size_t)(n - dg_nkids) * sizeof *dg_kids);
        dg_nkids = n;
    }
    dg_kids[at].k = k;
    dg_kids[at].gen++;
    return (int64_t)dg_kids[at].gen << 32 | at;
}
static int64_t dg_child_start(dg_str cmd, dg_str args, dg_str cwd, dg_str env, int64_t modes, dg_str outf, dg_str errf, int64_t* id, dg_str* msg) {
    dg_main_only();
    dg_kid* k = (dg_kid*)calloc(1, sizeof *k);
    if (!k) dg_panic_oom();
    dg_mutex_init(&k->m);
    k->refs = 1;
    for (int i = 0; i < 3; i++) k->buf[i].limit = DG_KID_CAP;
    k->outlive = (modes >> 6 & 1) != 0;
#ifndef _WIN32
    k->slot = k->pipe[0] = k->pipe[1] = k->pipe[2] = k->wake[0] = k->wake[1] = -1;
#endif
    int64_t mode[3] = { modes & 3, modes >> 2 & 3, modes >> 4 & 3 };
    dg_str file[3] = { outf, outf, errf };
    if (mode[0] == DG_KID_FILE) mode[0] = DG_KID_NOTHING;
    int64_t rc = dg_kid_open(k, cmd, args, cwd, env, mode, file, msg);
    if (rc != 0) {
        for (int i = 0; i < 3; i++) dg_kid_os_close(k, i);
        dg_kid_release(k);
        return rc;
    }
    k->key = dg_task_park_key();
    dg_source_add(&dg_main_in);
    dg_kid_threads(k);
    *id = dg_kid_put(k);
    return 0;
}
static int64_t dg_child_key(int64_t id) {
    dg_kid* k = dg_kid_get(id);
    return k ? k->key : 0;
}
static int64_t dg_child_pid(int64_t id) {
    dg_kid* k = dg_kid_get(id);
    return k ? k->pid : 0;
}
static int64_t dg_child_read(int64_t id, int64_t which, int64_t max, void* out) {
    dg_kid* k = dg_kid_get(id);
    if (!k || (which != 1 && which != 2)) return 1;
    dg_lock(&k->m);
    dg_kbuf* b = &k->buf[which];
    bool full = b->len >= b->limit;
    int64_t n = b->len < max ? b->len : max < 1 ? 1 : max;
    int64_t rc = b->len > 0 ? 0 : k->live[which] ? 10 : 1;
    if (rc == 0) {
        dg_u8s_set(out, b->p + b->head, n);
        dg_kbuf_drop(b, n);
    }
    dg_unlock(&k->m);
    if (full) dg_kid_wake(k);
    return rc;
}
static int64_t dg_child_line(int64_t id, int64_t which, dg_str* out) {
    dg_kid* k = dg_kid_get(id);
    if (!k || (which != 1 && which != 2)) return 1;
    dg_lock(&k->m);
    dg_kbuf* b = &k->buf[which];
    const char* from = b->len > b->seen ? b->p + b->head : NULL;
    const char* end = from ? (const char*)memchr(from + b->seen, '\n', (size_t)(b->len - b->seen)) : NULL;
    bool full = b->len >= b->limit;
    int64_t rc = 0, n = end ? end - from : b->len, skip = end ? n + 1 : n;
    if (!end && k->live[which] && (b->len < b->limit || b->limit < DG_KID_LINE)) {
        b->seen = b->len;
        if (full) b->limit *= 2;
        rc = 10;
    } else if (b->len == 0) rc = 1;
    dg_sb line = { NULL, 0, 0 };
    if (rc == 0) {
        dg_sb_lit(&line, b->p + b->head, n > 0 && end && end[-1] == '\r' ? n - 1 : n);
        dg_kbuf_drop(b, skip);
        b->limit = DG_KID_CAP;
    }
    dg_unlock(&k->m);
    if (rc == 0) dg_set_owned_str(out, dg_proc_text(&line));
    if (full) dg_kid_wake(k);
    return rc;
}
static int64_t dg_child_write(int64_t id, void* data, int64_t off, int64_t* n) {
    const dg_u8s* l = (const dg_u8s*)data;
    dg_kid* k = dg_kid_get(id);
    if (!k || off < 0 || off > l->len) return 1;
    dg_lock(&k->m);
    int64_t room = DG_KID_CAP - k->buf[0].len, left = l->len - off;
    int64_t rc = !k->live[0] || k->end_in ? 1 : room <= 0 ? 10 : 0;
    if (rc == 0) {
        *n = left < room ? left : room;
        dg_kbuf_add(&k->buf[0], (const char*)l->data + off, *n);
    }
    dg_unlock(&k->m);
    if (rc == 0) dg_kid_wake(k);
    return rc;
}
static void dg_child_end_input(int64_t id) {
    dg_kid* k = dg_kid_get(id);
    if (!k) return;
    dg_lock(&k->m);
    k->end_in = true;
    dg_unlock(&k->m);
    dg_kid_wake(k);
}
static int64_t dg_child_status(int64_t id, int64_t* code) {
    dg_kid* k = dg_kid_get(id);
    if (!k) return 2;
    dg_lock(&k->m);
    int64_t rc = k->exited ? 0 : 10;
    if (rc == 0) *code = k->code;
    dg_unlock(&k->m);
    return rc;
}
static void dg_child_kill(int64_t id) {
    dg_kid* k = dg_kid_get(id);
    if (!k) return;
    dg_lock(&k->m);
    dg_kid_kill(k);
    dg_unlock(&k->m);
}
static void dg_child_close(int64_t id) {
    dg_kid* k = dg_kid_get(id);
    if (!k) return;
    dg_kids[id & 0xffffffff].k = NULL;
    dg_lock(&k->m);
    k->closing = true;
    if (!k->outlive) dg_kid_kill(k);
    dg_unlock(&k->m);
    dg_kid_wake(k);
    dg_task_unpark(k->key);
    dg_kid_release(k);
}
#endif
#endif

#ifdef DG_THREADS
#ifdef __wasm__
static int64_t dg_term_is(int64_t which) { (void)which; return 0; }
static int64_t dg_term_ansi(void) { return 0; }
static int64_t dg_term_size(int64_t* cols, int64_t* rows) { (void)cols; (void)rows; return 1; }
static int64_t dg_term_open(void) { return 1; }
static int64_t dg_term_key(void) { return 0; }
static int64_t dg_term_read(void* out) { (void)out; return 1; }
static void dg_term_close(void) {}
#else
#ifndef _WIN32
#include <sys/ioctl.h>
#include <sys/select.h>
#include <termios.h>
#endif
typedef struct {
    int open, armed;
    int64_t key;
#ifdef _WIN32
    HANDLE arm;
    DWORD in_mode;
#else
    int wake[2];
    struct termios old;
    int resized;
    bool ended;
#endif
} dg_term_state;
static dg_term_state dg_term;
#define DG_TERM_BEGIN "\x1b[?2004h"
#define DG_TERM_END "\x1b[?2004l\x1b[?25h"
static void dg_term_fire(void) {
    if (!__atomic_exchange_n(&dg_term.armed, 0, __ATOMIC_ACQ_REL)) return;
    dg_key_post(&dg_main_in, dg_term.key, 1);
}
static bool dg_term_is_open(void) { return __atomic_load_n(&dg_term.open, __ATOMIC_ACQUIRE) != 0; }
static void dg_term_bytes(void* out, dg_sb* sb) { dg_u8s_set(out, (const char*)(sb->mem + 2), sb->len); }
#ifdef _WIN32
static HANDLE dg_term_std(int64_t which) { return GetStdHandle(which == 0 ? STD_INPUT_HANDLE : which == 1 ? STD_OUTPUT_HANDLE : STD_ERROR_HANDLE); }
static int64_t dg_term_is(int64_t which) {
    DWORD m;
    return GetConsoleMode(dg_term_std(which), &m) != 0;
}
static int64_t dg_term_ansi(void) {
    DWORD m;
    HANDLE h = dg_term_std(1);
    if (!GetConsoleMode(h, &m)) return 0;
    return SetConsoleMode(h, m | ENABLE_PROCESSED_OUTPUT | 4 /* ENABLE_VIRTUAL_TERMINAL_PROCESSING */) != 0;
}
static int64_t dg_term_size(int64_t* cols, int64_t* rows) {
    CONSOLE_SCREEN_BUFFER_INFO i;
    if (!GetConsoleScreenBufferInfo(dg_term_std(1), &i) && !GetConsoleScreenBufferInfo(dg_term_std(2), &i)) return 1;
    *cols = i.srWindow.Right - i.srWindow.Left + 1;
    *rows = i.srWindow.Bottom - i.srWindow.Top + 1;
    return 0;
}
static void dg_term_restore(void) {
    if (!__atomic_exchange_n(&dg_term.open, 0, __ATOMIC_ACQ_REL)) return;
    DWORD n;
    WriteFile(dg_term_std(1), DG_TERM_END, sizeof DG_TERM_END - 1, &n, NULL);
    SetConsoleMode(dg_term_std(0), dg_term.in_mode);
}
static BOOL WINAPI dg_term_handler(DWORD ev) {
    bool stays = ev == CTRL_C_EVENT ? __atomic_load_n(&dg_int_on, __ATOMIC_ACQUIRE) != 0 : false;
    if (!stays && __atomic_load_n(&dg_stop_on, __ATOMIC_ACQUIRE) && !__atomic_load_n(&dg_stop_hit, __ATOMIC_ACQUIRE)) stays = true;
    if (!stays) dg_term_restore();
    return FALSE;
}
static DWORD WINAPI dg_term_main(LPVOID p) {
    (void)p;
    HANDLE in = dg_term_std(0);
    while (WaitForSingleObject(dg_term.arm, INFINITE) == WAIT_OBJECT_0) {
        WaitForSingleObject(in, INFINITE);
        dg_term_fire();
    }
    return 0;
}
static void dg_term_arm(void) {
    if (__atomic_load_n(&dg_term.armed, __ATOMIC_ACQUIRE)) return;
    dg_source_add(&dg_main_in);
    __atomic_store_n(&dg_term.armed, 1, __ATOMIC_RELEASE);
    SetEvent(dg_term.arm);
}
static int64_t dg_term_open(void) {
    dg_main_only();
    if (dg_term_is_open()) return 2;
    HANDLE in = dg_term_std(0);
    DWORD mode;
    if (!GetConsoleMode(in, &mode) || !dg_term_ansi()) return 1;
    if (!dg_term.arm) {
        dg_wk_init(&dg_main_in);
        dg_term.key = dg_task_park_key();
        dg_term.arm = CreateEventW(NULL, FALSE, FALSE, NULL);
        HANDLE t = dg_term.arm ? CreateThread(NULL, 0, dg_term_main, NULL, 0, NULL) : NULL;
        if (!t) dg_panic_cstr("không tạo được thread");
        CloseHandle(t);
        SetConsoleCtrlHandler(dg_term_handler, TRUE);
        atexit(dg_term_restore);
        dg_exit_hook = dg_term_restore;
    }
    dg_term.in_mode = mode;
    __atomic_store_n(&dg_term.open, 1, __ATOMIC_RELEASE);
    if (!SetConsoleMode(in, ENABLE_WINDOW_INPUT | ENABLE_EXTENDED_FLAGS | (mode & (ENABLE_QUICK_EDIT_MODE | ENABLE_INSERT_MODE)))) { dg_term_restore(); return 1; }
    fflush(stdout);
    DWORD n;
    WriteFile(dg_term_std(1), DG_TERM_BEGIN, sizeof DG_TERM_BEGIN - 1, &n, NULL);
    return 0;
}
static void dg_term_number(dg_sb* sb, int64_t v, char end) { dg_sb_i64(sb, v); dg_sb_byte(sb, end); }
static int64_t dg_term_read(void* out) {
    dg_main_only();
    if (!dg_term_is_open()) return 1;
    HANDLE in = dg_term_std(0);
    dg_sb sb = { NULL, 0, 0 };
    INPUT_RECORD r[64];
    DWORD waiting = 0, n = 0;
    while (sb.len < 65536 && GetNumberOfConsoleInputEvents(in, &waiting) && waiting > 0 && ReadConsoleInputW(in, r, waiting < 64 ? waiting : 64, &n)) {
        for (DWORD i = 0; i < n; i++) {
            if (r[i].EventType == WINDOW_BUFFER_SIZE_EVENT) {
                int64_t c, w;
                if (dg_term_size(&c, &w) == 0) { dg_sb_lit(&sb, "\x1b[8;", 4); dg_term_number(&sb, w, ';'); dg_term_number(&sb, c, 't'); }
                continue;
            }
            const KEY_EVENT_RECORD* k = &r[i].Event.KeyEvent;
            if (r[i].EventType != KEY_EVENT || (!k->bKeyDown && !(k->wVirtualKeyCode == 0x12 /* VK_MENU */ && k->uChar.UnicodeChar))) continue;
            dg_sb_lit(&sb, "\x1b[", 2);
            dg_term_number(&sb, k->wVirtualKeyCode, ';');
            dg_term_number(&sb, k->wVirtualScanCode, ';');
            dg_term_number(&sb, k->uChar.UnicodeChar, ';');
            dg_term_number(&sb, k->bKeyDown != 0, ';');
            dg_term_number(&sb, (int64_t)k->dwControlKeyState, ';');
            dg_term_number(&sb, k->wRepeatCount, '_');
        }
    }
    if (sb.len > 0) { dg_term_bytes(out, &sb); dg_free(sb.mem); return 0; }
    dg_term_arm();
    return 10;
}
static void dg_term_close(void) {
    dg_main_only();
    if (!dg_term_is_open()) return;
    fflush(stdout);
    dg_term_restore();
    dg_term_fire();
}
#else
static int64_t dg_term_is(int64_t which) { return isatty((int)which) != 0; }
static int64_t dg_term_ansi(void) {
    const char* t = getenv("TERM");
    return isatty(1) && t && *t && strcmp(t, "dumb") != 0;
}
static int64_t dg_term_size(int64_t* cols, int64_t* rows) {
    struct winsize w;
    for (int fd = 0; fd < 3; fd++) {
        if (ioctl((fd + 1) % 3, TIOCGWINSZ, &w) != 0 || w.ws_col == 0 || w.ws_row == 0) continue;
        *cols = w.ws_col;
        *rows = w.ws_row;
        return 0;
    }
    return 1;
}
static void dg_term_restore(void) {
    if (!__atomic_exchange_n(&dg_term.open, 0, __ATOMIC_ACQ_REL)) return;
    int e = errno;
    ssize_t r = write(1, DG_TERM_END, sizeof DG_TERM_END - 1);
    (void)r;
    tcsetattr(0, TCSANOW, &dg_term.old);
    errno = e;
}
static void dg_term_poke(void) {
    int e = errno;
    ssize_t r = write(dg_term.wake[1], "", 1);
    (void)r;
    errno = e;
}
static void dg_term_winch(int sig) {
    (void)sig;
    __atomic_store_n(&dg_term.resized, 1, __ATOMIC_RELEASE);
    dg_term_poke();
}
static void* dg_term_main(void* p) {
    (void)p;
    for (;;) {
        fd_set in;
        FD_ZERO(&in);
        FD_SET(dg_term.wake[0], &in);
        bool armed = __atomic_load_n(&dg_term.armed, __ATOMIC_ACQUIRE) != 0;
        if (armed) FD_SET(0, &in);
        if (select(dg_term.wake[0] + 1, &in, NULL, NULL, NULL) < 0) { if (errno == EINTR) continue; if (!armed) return NULL; dg_term_fire(); continue; }
        bool poked = FD_ISSET(dg_term.wake[0], &in);
        char b[64];
        if (poked) { ssize_t r = read(dg_term.wake[0], b, sizeof b); (void)r; }
        if ((armed && FD_ISSET(0, &in)) || (poked && __atomic_load_n(&dg_term.resized, __ATOMIC_ACQUIRE))) dg_term_fire();
    }
}
static void dg_term_arm(void) {
    if (__atomic_load_n(&dg_term.armed, __ATOMIC_ACQUIRE)) return;
    dg_source_add(&dg_main_in);
    __atomic_store_n(&dg_term.armed, 1, __ATOMIC_RELEASE);
    dg_term_poke();
}
static void dg_term_setup(void) {
    int fl;
    bool ok = pipe(dg_term.wake) == 0 && dg_term.wake[0] < FD_SETSIZE;
    for (int i = 0; ok && i < 2; i++) ok = fcntl(dg_term.wake[i], F_SETFD, FD_CLOEXEC) == 0 && (fl = fcntl(dg_term.wake[i], F_GETFL)) >= 0 && fcntl(dg_term.wake[i], F_SETFL, fl | O_NONBLOCK) == 0;
    if (!ok) dg_panic_cstr("không tạo được pipe cho terminal");
    dg_wk_init(&dg_main_in);
    dg_term.key = dg_task_park_key();
    sigset_t all, was;
    sigfillset(&all);
    pthread_sigmask(SIG_SETMASK, &all, &was);
    pthread_t th;
    ok = pthread_create(&th, NULL, dg_term_main, NULL) == 0;
    pthread_sigmask(SIG_SETMASK, &was, NULL);
    if (!ok) dg_panic_cstr("không tạo được thread");
    pthread_detach(th);
    struct sigaction a;
    memset(&a, 0, sizeof a);
    a.sa_handler = dg_term_winch;
    a.sa_flags = SA_RESTART;
    sigaction(SIGWINCH, &a, NULL);
    atexit(dg_term_restore);
    dg_exit_hook = dg_term_restore;
}
static int64_t dg_term_open(void) {
    dg_main_only();
    if (dg_term_is_open()) return 2;
    struct termios t;
    if (!isatty(0) || !dg_term_ansi() || tcgetattr(0, &t) != 0) return 1;
    if (!dg_term.key) dg_term_setup();
    pthread_once(&dg_group_once, dg_group_install);
    dg_term.old = t;
    dg_term.ended = false;
    __atomic_store_n(&dg_term.resized, 0, __ATOMIC_RELEASE);
    t.c_iflag &= ~(tcflag_t)(IGNBRK | BRKINT | PARMRK | ISTRIP | INLCR | IGNCR | ICRNL | IXON);
    t.c_lflag &= ~(tcflag_t)(ECHO | ECHONL | ICANON | ISIG | IEXTEN);
    t.c_cflag = (t.c_cflag & ~(tcflag_t)(CSIZE | PARENB)) | CS8;
    t.c_cc[VMIN] = 1;
    t.c_cc[VTIME] = 0;
    __atomic_store_n(&dg_term.open, 1, __ATOMIC_RELEASE);
    if (tcsetattr(0, TCSADRAIN, &t) != 0) { dg_term_restore(); return 1; }
    fflush(stdout);
    ssize_t r = write(1, DG_TERM_BEGIN, sizeof DG_TERM_BEGIN - 1);
    (void)r;
    return 0;
}
static int64_t dg_term_read(void* out) {
    dg_main_only();
    if (!dg_term_is_open() || dg_term.ended) return 1;
    dg_sb sb = { NULL, 0, 0 };
    int64_t c, w;
    if (__atomic_exchange_n(&dg_term.resized, 0, __ATOMIC_ACQ_REL) && dg_term_size(&c, &w) == 0) {
        dg_sb_lit(&sb, "\x1b[8;", 4);
        dg_sb_i64(&sb, w);
        dg_sb_byte(&sb, ';');
        dg_sb_i64(&sb, c);
        dg_sb_byte(&sb, 't');
    }
    struct timeval now = { 0, 0 };
    fd_set in;
    FD_ZERO(&in);
    FD_SET(0, &in);
    int ready = select(1, &in, NULL, NULL, &now);
    if (ready < 0 && errno != EINTR) dg_term.ended = true;
    if (ready > 0) {
        char b[4096];
        ssize_t n = read(0, b, sizeof b);
        if (n > 0) dg_sb_lit(&sb, b, n);
        else if (n == 0 || (errno != EINTR && errno != EAGAIN)) dg_term.ended = true;
    }
    if (sb.len > 0) { dg_term_bytes(out, &sb); dg_free(sb.mem); return 0; }
    if (dg_term.ended) return 1;
    dg_term_arm();
    return 10;
}
static void dg_term_close(void) {
    dg_main_only();
    if (!dg_term_is_open()) return;
    fflush(stdout);
    dg_term_restore();
    dg_term_fire();
}
#endif
static int64_t dg_term_key(void) { return dg_term.key; }
#endif
#endif

#ifdef DG_DTLS
#ifdef __wasm__
static int64_t dg_dtls_new(void* print) { dg_u8s_set(print, NULL, 0); return -1; }
static int64_t dg_dtls_start(int64_t id, int64_t client, int64_t media, void* peer) { (void)id; (void)client; (void)media; (void)peer; return 6; }
static int64_t dg_dtls_media_keys(int64_t id, void* out) { (void)id; (void)out; return 6; }
static int64_t dg_dtls_step(int64_t id, void* in, int64_t now) { (void)id; (void)in; (void)now; return 6; }
static int64_t dg_dtls_read(int64_t id, void* in, int64_t now, void* out) { (void)id; (void)in; (void)now; (void)out; return 6; }
static int64_t dg_dtls_write(int64_t id, void* data, int64_t now) { (void)id; (void)data; (void)now; return 6; }
static int64_t dg_dtls_take(int64_t id, void* out) { (void)id; (void)out; return 10; }
static int64_t dg_dtls_timer(int64_t id) { (void)id; return 0; }
static void dg_dtls_error(int64_t id, dg_str* out) { (void)id; dg_set_owned_str(out, dg_str_copy_n("DTLS không có trên wasm32", (int64_t)strlen("DTLS không có trên wasm32"))); }
static void dg_dtls_bye(int64_t id) { (void)id; }
static void dg_dtls_close(int64_t id) { (void)id; }
#else
void* dgd_new(void);
void dgd_free(void* s);
const unsigned char* dgd_fingerprint(void* s);
int dgd_start(void* s, int client, int media, const unsigned char* peer);
int dgd_media_keys(void* s, unsigned char out[60]);
int dgd_handshake(void* s, const unsigned char* in, size_t n, int64_t now);
int dgd_read(void* s, const unsigned char* in, size_t n, int64_t now, unsigned char* p, size_t cap, size_t* got);
int dgd_more(void* s);
int dgd_write(void* s, const unsigned char* p, size_t n, int64_t now);
const unsigned char* dgd_take(void* s, size_t* n);
int64_t dgd_timer(void* s);
void dgd_bye(void* s);
void dgd_error(void* s, char* b, size_t cap);
typedef struct { void* c; uint32_t gen; } dg_dtls_slot;
static DG_EXEC_OWN dg_dtls_slot* dg_dtls_slots;
static DG_EXEC_OWN int64_t dg_dtls_n;
static void* dg_dtls_get(int64_t id) {
    dg_main_only();
    int64_t at = id & 0xffffffff;
    return id >= 0 && at < dg_dtls_n && dg_dtls_slots[at].gen == (uint32_t)(id >> 32) ? dg_dtls_slots[at].c : NULL;
}
static int64_t dg_dtls_new(void* print) {
    dg_main_only();
    void* c = dgd_new();
    if (!c) { dg_u8s_set(print, NULL, 0); return -1; }
    int64_t at = 0;
    while (at < dg_dtls_n && (dg_dtls_slots[at].c || dg_dtls_slots[at].gen == 0x7fffffff)) at++;
    if (at == dg_dtls_n) {
        int64_t n = dg_dtls_n ? dg_dtls_n * 2 : 8;
        dg_dtls_slots = (dg_dtls_slot*)realloc(dg_dtls_slots, (size_t)n * sizeof *dg_dtls_slots);
        if (!dg_dtls_slots) dg_panic_oom();
        memset(dg_dtls_slots + dg_dtls_n, 0, (size_t)(n - dg_dtls_n) * sizeof *dg_dtls_slots);
        dg_dtls_n = n;
    }
    dg_dtls_slots[at].c = c;
    dg_dtls_slots[at].gen++;
    dg_u8s_set(print, (const char*)dgd_fingerprint(c), 32);
    return (int64_t)dg_dtls_slots[at].gen << 32 | at;
}
static int64_t dg_dtls_start(int64_t id, int64_t client, int64_t media, void* peer) {
    void* c = dg_dtls_get(id);
    dg_u8s* p = (dg_u8s*)peer;
    return c && p->len == 32 && dgd_start(c, client != 0, media != 0, p->data) ? 0 : 6;
}
static int64_t dg_dtls_media_keys(int64_t id, void* out) {
    void* c = dg_dtls_get(id);
    unsigned char keys[60];
    if (!c || !dgd_media_keys(c, keys)) return 6;
    dg_u8s_set(out, (const char*)keys, sizeof keys);
    return 0;
}
static int64_t dg_dtls_step(int64_t id, void* in, int64_t now) {
    void* c = dg_dtls_get(id);
    dg_u8s* p = (dg_u8s*)in;
    return c ? dgd_handshake(c, p->data, (size_t)p->len, now) : 6;
}
static int64_t dg_dtls_read(int64_t id, void* in, int64_t now, void* out) {
    void* c = dg_dtls_get(id);
    dg_u8s* p = (dg_u8s*)in;
    unsigned char b[16384];
    size_t n = 0;
    int64_t rc = c ? dgd_read(c, p->data, (size_t)p->len, now, b, sizeof b, &n) : 6;
    dg_u8s_set(out, (const char*)b, (int64_t)n);
    return rc;
}
static int64_t dg_dtls_write(int64_t id, void* data, int64_t now) {
    void* c = dg_dtls_get(id);
    dg_u8s* p = (dg_u8s*)data;
    return c ? dgd_write(c, p->data, (size_t)p->len, now) : 6;
}
static int64_t dg_dtls_take(int64_t id, void* out) {
    void* c = dg_dtls_get(id);
    size_t n = 0;
    const unsigned char* p = c ? dgd_take(c, &n) : NULL;
    if (!p) return 10;
    dg_u8s_set(out, (const char*)p, (int64_t)n);
    return 0;
}
static int64_t dg_dtls_timer(int64_t id) {
    void* c = dg_dtls_get(id);
    return c ? dgd_timer(c) : 0;
}
static void dg_dtls_error(int64_t id, dg_str* out) {
    void* c = dg_dtls_get(id);
    char b[320] = "kết nối DTLS đã đóng";
    if (c) dgd_error(c, b, sizeof b);
    dg_set_owned_str(out, dg_str_copy_n(b, (int64_t)strlen(b)));
}
static void dg_dtls_bye(int64_t id) {
    void* c = dg_dtls_get(id);
    if (c) dgd_bye(c);
}
static void dg_dtls_close(int64_t id) {
    void* c = dg_dtls_get(id);
    if (!c) return;
    dgd_free(c);
    dg_dtls_slots[id & 0xffffffff].c = NULL;
}
#endif
#endif

#ifdef DG_SQLITE
static void dg_sqlite_say(dg_str* msg, const char* t) { dg_set_owned_str(msg, dg_str_copy_n(t, (int64_t)strlen(t))); }
#ifdef __wasm__
static int64_t dg_sqlite_open(dg_str path, int64_t* id, dg_str* msg) { (void)path; (void)id; dg_sqlite_say(msg, "std.sqlite không có trên wasm32"); return 1; }
static int64_t dg_sqlite_query(int64_t id, dg_str sql, void* cells, void* floats, void* bytes, int64_t* columns, dg_str* msg) { (void)id; (void)sql; (void)cells; (void)floats; (void)bytes; (void)columns; dg_sqlite_say(msg, "std.sqlite không có trên wasm32"); return 1; }
static int64_t dg_sqlite_script(int64_t id, dg_str sql, dg_str* msg) { (void)id; (void)sql; dg_sqlite_say(msg, "std.sqlite không có trên wasm32"); return 1; }
static int64_t dg_sqlite_changes(int64_t id) { (void)id; return 0; }
static int64_t dg_sqlite_last_id(int64_t id) { (void)id; return 0; }
static void dg_sqlite_close(int64_t id) { (void)id; }
#else
typedef struct { unsigned char* p; size_t len, cap; int full; } dgs_buf;
typedef struct { dgs_buf cells, floats, bytes; } dgs_values;
int dgs_open(const char* path, void** db, char** why);
void dgs_close(void* db);
int dgs_query(void* db, const char* sql, const dgs_values* in, dgs_values* out, int64_t* columns, char** why);
void dgs_free(dgs_values* v);
int dgs_script(void* db, const char* sql, char** why);
int64_t dgs_changes(void* db);
int64_t dgs_last_id(void* db);
typedef struct { void* db; int64_t users; uint32_t gen; bool closed; } dg_sqlite_slot;
static dg_mutex dg_sqlite_m = DG_MUTEX_INIT;
static dg_sqlite_slot* dg_sqlite_slots;
static int64_t dg_sqlite_n;
static void* dg_sqlite_use(int64_t id) {
    int64_t at = id & 0xffffffff;
    void* db = NULL;
    dg_lock(&dg_sqlite_m);
    if (id >= 0 && at < dg_sqlite_n && dg_sqlite_slots[at].gen == (uint32_t)(id >> 32) && dg_sqlite_slots[at].db && !dg_sqlite_slots[at].closed) {
        db = dg_sqlite_slots[at].db;
        dg_sqlite_slots[at].users++;
    }
    dg_unlock(&dg_sqlite_m);
    return db;
}
static void dg_sqlite_done(int64_t id, bool close) {
    dg_sqlite_slot* s;
    void* last = NULL;
    dg_lock(&dg_sqlite_m);
    s = &dg_sqlite_slots[id & 0xffffffff];
    if (close) s->closed = true;
    if (--s->users == 0 && s->closed) { last = s->db; s->db = NULL; }
    dg_unlock(&dg_sqlite_m);
    if (last) dgs_close(last);
}
static char* dg_sqlite_cstr(dg_str s) {
    if (s.len > 0 && memchr(s.ptr, 0, (size_t)s.len)) return NULL;
    char* c = (char*)dg_alloc((size_t)s.len + 1);
    if (s.len > 0) memcpy(c, s.ptr, (size_t)s.len);
    c[s.len] = 0;
    return c;
}
static int64_t dg_sqlite_fail(dg_str* msg, int rc, char* why) {
    dg_sqlite_say(msg, why ? why : "hết bộ nhớ");
    free(why);
    return rc;
}
static int64_t dg_sqlite_open(dg_str path, int64_t* id, dg_str* msg) {
    char* c = NULL;
#ifdef _WIN32
    wchar_t* w = path.len > 0 && path.ptr[0] != ':' ? dg_pc_new(path) : NULL;
    if (w && dg_is_verbatim(w)) {
        dg_str full = dg_str_from_w(w, (int)wcslen(w));
        c = dg_sqlite_cstr(full);
        dg_drop_str(&full);
    }
    dg_free(w);
#endif
    if (!c) c = dg_sqlite_cstr(path);
    if (!c) { dg_sqlite_say(msg, "đường dẫn chứa byte 0"); return 21; }
    void* db = NULL;
    char* why = NULL;
    int rc = dgs_open(c, &db, &why);
    dg_free(c);
    if (rc != 0) return dg_sqlite_fail(msg, rc, why);
    dg_lock(&dg_sqlite_m);
    int64_t at = 0;
    while (at < dg_sqlite_n && (dg_sqlite_slots[at].db || dg_sqlite_slots[at].gen == 0x7fffffff)) at++;
    if (at == dg_sqlite_n) {
        int64_t n = dg_sqlite_n ? dg_sqlite_n * 2 : 8;
        dg_sqlite_slots = (dg_sqlite_slot*)realloc(dg_sqlite_slots, (size_t)n * sizeof *dg_sqlite_slots);
        if (!dg_sqlite_slots) dg_panic_oom();
        memset(dg_sqlite_slots + dg_sqlite_n, 0, (size_t)(n - dg_sqlite_n) * sizeof *dg_sqlite_slots);
        dg_sqlite_n = n;
    }
    dg_sqlite_slot* s = &dg_sqlite_slots[at];
    s->db = db;
    s->users = 0;
    s->closed = false;
    s->gen++;
    *id = (int64_t)s->gen << 32 | at;
    dg_unlock(&dg_sqlite_m);
    return 0;
}
typedef struct { void* data; int64_t len, cap; } dg_sqlite_list;
static dgs_buf dg_sqlite_in(const void* list, size_t each) {
    const dg_sqlite_list* l = (const dg_sqlite_list*)list;
    dgs_buf b = { (unsigned char*)l->data, (size_t)l->len * each, 0, 0 };
    return b;
}
static void dg_sqlite_out(void* list, const dgs_buf* b, int64_t each) {
    dg_sqlite_list* l = (dg_sqlite_list*)list;
    int64_t n = (int64_t)(b->len / (size_t)each);
    if (l->cap < n) {
        l->data = dg_realloc_n(l->data, n, each);
        l->cap = n;
    }
    if (n > 0) memcpy(l->data, b->p, b->len);
    l->len = n;
}
static int64_t dg_sqlite_query(int64_t id, dg_str sql, void* cells, void* floats, void* bytes, int64_t* columns, dg_str* msg) {
    char* c = dg_sqlite_cstr(sql);
    if (!c) { dg_sqlite_say(msg, "câu lệnh chứa byte 0"); return 21; }
    void* db = dg_sqlite_use(id);
    if (!db) { dg_free(c); dg_sqlite_say(msg, "cơ sở dữ liệu đã đóng"); return 21; }
    dgs_values in = { dg_sqlite_in(cells, 8), dg_sqlite_in(floats, 8), dg_sqlite_in(bytes, 1) }, out;
    memset(&out, 0, sizeof out);
    char* why = NULL;
    int rc = dgs_query(db, c, &in, &out, columns, &why);
    dg_free(c);
    dg_sqlite_done(id, false);
    if (rc != 0) return dg_sqlite_fail(msg, rc, why);
    dg_sqlite_out(cells, &out.cells, 8);
    dg_sqlite_out(floats, &out.floats, 8);
    dg_sqlite_out(bytes, &out.bytes, 1);
    dgs_free(&out);
    return 0;
}
static int64_t dg_sqlite_script(int64_t id, dg_str sql, dg_str* msg) {
    char* c = dg_sqlite_cstr(sql);
    if (!c) { dg_sqlite_say(msg, "câu lệnh chứa byte 0"); return 21; }
    void* db = dg_sqlite_use(id);
    if (!db) { dg_free(c); dg_sqlite_say(msg, "cơ sở dữ liệu đã đóng"); return 21; }
    char* why = NULL;
    int rc = dgs_script(db, c, &why);
    dg_free(c);
    dg_sqlite_done(id, false);
    return rc == 0 ? 0 : dg_sqlite_fail(msg, rc, why);
}
static int64_t dg_sqlite_ask(int64_t id, int64_t (*what)(void*)) {
    void* db = dg_sqlite_use(id);
    if (!db) return 0;
    int64_t n = what(db);
    dg_sqlite_done(id, false);
    return n;
}
static int64_t dg_sqlite_changes(int64_t id) { return dg_sqlite_ask(id, dgs_changes); }
static int64_t dg_sqlite_last_id(int64_t id) { return dg_sqlite_ask(id, dgs_last_id); }
static void dg_sqlite_close(int64_t id) {
    if (dg_sqlite_use(id)) dg_sqlite_done(id, true);
}
#endif
#endif

#ifdef DG_GRAPHICS
typedef struct { uint8_t* data; int64_t len, cap; } dg_graphics_bytes;
#ifdef __wasm__
static void dg_graphics_none(void) { dg_panic_cstr("std.graphics không có trên wasm32"); }
static int64_t dg_graphics_open(dg_str title, int64_t w, int64_t h, dg_str* why) { (void)title; (void)w; (void)h; const char* t = "std.graphics không có trên wasm32"; dg_set_owned_str(why, dg_str_copy_n(t, (int64_t)strlen(t))); return 0; }
static void dg_graphics_close(int64_t id) { (void)id; }
static int64_t dg_graphics_frame(int64_t id) { (void)id; dg_graphics_none(); return 0; }
static void dg_graphics_clear(int64_t id, int64_t rgba) { (void)id; (void)rgba; dg_graphics_none(); }
static void dg_graphics_shape(int64_t id, int64_t kind, double a, double b, double c, double d, double e, double f, int64_t rgba) { (void)id; (void)kind; (void)a; (void)b; (void)c; (void)d; (void)e; (void)f; (void)rgba; dg_graphics_none(); }
static int64_t dg_graphics_load(int64_t id, void* pixels, int64_t w, int64_t h, int64_t smooth) { (void)id; (void)pixels; (void)w; (void)h; (void)smooth; dg_graphics_none(); return -1; }
static void dg_graphics_unload(int64_t id, int64_t image) { (void)id; (void)image; dg_graphics_none(); }
static void dg_graphics_image(int64_t id, int64_t image, double sx, double sy, double sw, double sh, double x, double y, double w, double h, int64_t rgba) { (void)id; (void)image; (void)sx; (void)sy; (void)sw; (void)sh; (void)x; (void)y; (void)w; (void)h; (void)rgba; dg_graphics_none(); }
static void dg_graphics_capture(int64_t id, void* pixels, int64_t* w, int64_t* h) { (void)id; (void)pixels; (void)w; (void)h; dg_graphics_none(); }
static double dg_graphics_ask(int64_t id, int64_t what, int64_t code) { (void)id; (void)what; (void)code; dg_graphics_none(); return 0; }
#else
const char* dgg_open(const char* title, int64_t w, int64_t h, int64_t* id);
int dgg_close(int64_t id);
int dgg_frame(int64_t id);
int dgg_clear(int64_t id, uint32_t rgba);
int dgg_shape(int64_t id, int64_t kind, const double* in, uint32_t rgba);
int dgg_load(int64_t id, const uint8_t* pixels, int64_t w, int64_t h, int smooth, int64_t* handle);
int dgg_unload(int64_t id, int64_t handle);
int dgg_image(int64_t id, int64_t handle, const double* in, uint32_t rgba);
int dgg_seen(int64_t id, int64_t* w, int64_t* h);
void dgg_capture(uint8_t* pixels);
int dgg_ask(int64_t id, int64_t what, int64_t code, double* out);
static void dg_graphics_check(int code) {
    if (code == 0) dg_panic_cstr("cửa sổ đã đóng, hoặc không phải thread đã mở nó");
    if (code < 0) dg_panic_cstr("ảnh đã gỡ khỏi cửa sổ, hoặc thuộc cửa sổ khác");
}
static int64_t dg_graphics_open(dg_str title, int64_t w, int64_t h, dg_str* why) {
    int64_t id = 0;
    char* c = (char*)dg_alloc((size_t)title.len + 1);
    if (title.len > 0) memcpy(c, title.ptr, (size_t)title.len);
    c[title.len] = 0;
    const char* text = title.len > 0 && memchr(c, 0, (size_t)title.len) ? "tiêu đề chứa byte 0" : dgg_open(c, w, h, &id);
    dg_free(c);
    if (!text) return id;
    dg_graphics_bytes said = { (uint8_t*)(uintptr_t)text, (int64_t)strlen(text), 0 };
    dg_bin_lossy(&said, why);
    return 0;
}
static void dg_graphics_close(int64_t id) { (void)dgg_close(id); }
static int64_t dg_graphics_frame(int64_t id) {
    int more = dgg_frame(id);
    if (more < 0) dg_graphics_check(0);
    return more;
}
static void dg_graphics_clear(int64_t id, int64_t rgba) { dg_graphics_check(dgg_clear(id, (uint32_t)rgba)); }
static void dg_graphics_shape(int64_t id, int64_t kind, double a, double b, double c, double d, double e, double f, int64_t rgba) {
    double in[6] = { a, b, c, d, e, f };
    dg_graphics_check(dgg_shape(id, kind, in, (uint32_t)rgba));
}
static int64_t dg_graphics_load(int64_t id, void* pixels, int64_t w, int64_t h, int64_t smooth) {
    const dg_graphics_bytes* b = (const dg_graphics_bytes*)pixels;
    int64_t handle = -1;
    if (w < 1 || h < 1 || w > INT32_MAX || h > INT32_MAX || b->len / 4 / w != h || b->len % 4 != 0 || b->len / 4 % w != 0) dg_panic_cstr("ảnh không có đúng width * height * 4 byte");
    dg_graphics_check(dgg_load(id, b->data, w, h, smooth != 0, &handle));
    return handle;
}
static void dg_graphics_unload(int64_t id, int64_t image) { dg_graphics_check(dgg_unload(id, image)); }
static void dg_graphics_image(int64_t id, int64_t image, double sx, double sy, double sw, double sh, double x, double y, double w, double h, int64_t rgba) {
    double in[8] = { sx, sy, sw, sh, x, y, w, h };
    dg_graphics_check(dgg_image(id, image, in, (uint32_t)rgba));
}
static void dg_graphics_capture(int64_t id, void* pixels, int64_t* w, int64_t* h) {
    dg_graphics_bytes* b = (dg_graphics_bytes*)pixels;
    dg_graphics_check(dgg_seen(id, w, h));
    int64_t n = *w * *h * 4;
    if (b->cap < n) {
        b->data = (uint8_t*)dg_realloc_n(b->data, n, 1);
        b->cap = n;
    }
    if (n > 0) dgg_capture(b->data);
    b->len = n;
}
static double dg_graphics_ask(int64_t id, int64_t what, int64_t code) {
    double out = 0;
    dg_graphics_check(dgg_ask(id, what, code, &out));
    return out;
}
#endif
#endif

/* ---------------------------------------------------------------- std.net (TCP, non-blocking, DG_NET) */
/* Every socket is non-blocking. The Dungeon side (std/net.dg) loops: try the operation, and on
   "not ready" (10) await `dg_net_wait(fd, ev)`, a future the event loop completes when `poll` /
   an AFD poll on an IOCP (Windows) reports the fd ready (see dg_run_loop). Error kinds (return codes): 1 refused, 2 address in use,
   3 closed / reset, 4 timed out, 5 other (message in `msg`), 10 not ready. A Dungeon
   handle is the OS number plus the generation of its slot, so one used after `close` never reaches a recycled number. */
#ifdef DG_NET
#if defined(__wasm__)
static int64_t dg_net_fail_str(dg_str* msg, const char* t) { dg_set_owned_str(msg, dg_str_copy_n(t, (int64_t)strlen(t))); return 5; }
static void dg_net_poll(int64_t wait_ms) { (void)wait_ms; }
static int64_t dg_net_listen(dg_str a, int64_t* fd, dg_str* msg) { (void)a; (void)fd; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static void dg_net_local_addr(int64_t fd, dg_str* out) { (void)fd; (void)out; }
static int64_t dg_net_accept(int64_t fd, int64_t* o, dg_str* msg) { (void)fd; (void)o; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dg_net_connect(int64_t id, int64_t* fd, dg_str* msg) { (void)id; (void)fd; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dg_net_connect_done(int64_t fd, dg_str* msg) { (void)fd; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dg_net_read_bytes(int64_t fd, int64_t max, void* o, dg_str* msg) { (void)fd; (void)max; (void)o; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dg_net_write_bytes(int64_t fd, void* d, int64_t off, int64_t* n, dg_str* msg) { (void)fd; (void)d; (void)off; (void)n; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dg_net_udp_bind(dg_str a, int64_t* fd, dg_str* msg) { (void)a; (void)fd; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dg_net_udp_recv(int64_t fd, int64_t max, void* o, dg_str* from, dg_str* msg) { (void)fd; (void)max; (void)o; (void)from; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dg_net_udp_send(int64_t fd, int64_t id, void* d, dg_str* msg) { (void)fd; (void)id; (void)d; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dg_net_read(int64_t fd, int64_t max, dg_str* o, dg_str* msg) { (void)fd; (void)max; (void)o; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dg_net_write(int64_t fd, dg_str d, int64_t off, int64_t* n, dg_str* msg) { (void)fd; (void)d; (void)off; (void)n; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static void dg_net_close(int64_t fd) { (void)fd; }
static void dg_net_finish(int64_t fd) { (void)fd; }
static void dg_net_abort(int64_t fd) { (void)fd; }
static void dg_net_local_ips(dg_str* out) { (void)out; }
static int64_t dg_net_detach(int64_t fd, int64_t* o, void* held, dg_str* msg) { (void)fd; (void)o; (void)held; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static int64_t dg_net_attach(int64_t fd, void* held, int64_t* o, dg_str* msg) { (void)fd; (void)held; (void)o; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static dg_chan* dg_net_done(void) {
    dg_chan* c = dg_future_new(8);
    dg_chan* tx = c;
    dg_net_ready(&tx);
    return c;
}
static void dg_net_expire(dg_timer* t) { (void)t; }
static int64_t dg_net_deadline(int64_t ms) { return dg_deadline(dg_now_ms(), ms); }
static dg_chan* dg_net_wait(int64_t fd, int64_t ev, int64_t at) { (void)fd; (void)ev; (void)at; return dg_net_done(); }
static int64_t dg_net_resolve(dg_str a, int64_t* id, dg_str* msg) { (void)a; (void)id; return dg_net_fail_str(msg, "std.net không có trên wasm32"); }
static dg_chan* dg_net_resolve_wait(int64_t id, int64_t at) { (void)id; (void)at; return dg_net_done(); }
static void dg_net_resolve_free(int64_t id) { (void)id; }
static void dg_net_resolved(int64_t id, dg_str* out) { (void)id; (void)out; }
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
#include <ifaddrs.h>
#include <net/if.h>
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
#ifdef _WIN32
typedef LONG (__stdcall *dg_afd_ioctl_fn)(HANDLE, HANDLE, void*, void*, void*, ULONG, void*, ULONG, void*, ULONG);
typedef struct { HANDLE h; ULONG events; LONG status; } dg_afd_h;
typedef struct { LARGE_INTEGER timeout; ULONG n; ULONG exclusive; dg_afd_h h[1]; } dg_afd_info;
typedef struct { LONG_PTR status, info; } dg_nt_status;
typedef LONG (__stdcall *dg_nt_set_file_fn)(HANDLE, dg_nt_status*, void*, ULONG, int);
enum { DG_WAIT_SOCK, DG_WAIT_REARM, DG_WAIT_DEAD, DG_NT_PENDING = 0x103 };
typedef struct dg_afd_wait { OVERLAPPED ov; dg_afd_info info; dg_nt_status iosb; int64_t fd; ULONG mask; int kind; } dg_afd_wait;
static dg_afd_ioctl_fn dg_afd_ioctl;
static dg_nt_set_file_fn dg_nt_set_file;
static DG_EXEC_OWN int64_t dg_npolls;
#define DG_AFD_BAD (0x10 | 0x20 | 0x100)              /* abort|local close|connect fail */
#define DG_AFD_READ (0x1 | 0x8 | 0x80 | DG_AFD_BAD)   /* receive|disconnect|accept */
#define DG_AFD_WRITE (0x4 | DG_AFD_BAD)               /* send */
#endif
static void dg_net_start(void) {
#ifdef _WIN32
    WSADATA d;
    WSAStartup(MAKEWORD(2, 2), &d);
#endif
}
static void dg_net_init(void) {
    dg_exec_only();
    dg_wk_init(dg_x.in);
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
    if (!CreateIoCompletionPort(dg_net_base(s), dg_x.in->port, 0, 0)) return (int)GetLastError();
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
typedef struct dg_dns {
    struct dg_dns* next;
    int64_t refs, done, key;
    struct dg_inbox* home;
    int rc;
    char *host, *port;
    struct addrinfo *res, *cur;
} dg_dns;
static DG_EXEC_OWN dg_dns** dg_dns_tab;
static DG_EXEC_OWN int64_t dg_dns_cap;
static void dg_dns_release(dg_dns* d) {
    if (DG_ATOMIC_ADD(&d->refs, -1) != 0) return;
    if (d->res) freeaddrinfo(d->res);
    free(d->host);
    free(d);
}
static dg_dns* dg_dns_get(int64_t id) { return id >= 0 && id < dg_dns_cap ? dg_dns_tab[id] : NULL; }
static int dg_dns_query(dg_dns* d, int type, int flags) {
    struct addrinfo hints;
    memset(&hints, 0, sizeof hints);
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = type;
    hints.ai_flags = flags;
    return getaddrinfo(*d->host ? d->host : NULL, d->port, &hints, &d->res);
}
static int64_t dg_dns_parse(dg_str addr, dg_dns** out, dg_str* msg) {
    int64_t colon = -1;
    for (int64_t i = 0; i < addr.len; i++) if (addr.ptr[i] == ':') colon = i;
    if (colon < 0 || memchr(addr.ptr, 0, (size_t)addr.len)) { dg_net_text(msg, "địa chỉ phải có dạng host:cổng"); return 5; }
    dg_dns* d = (dg_dns*)calloc(1, sizeof *d);
    char* host = (char*)malloc((size_t)addr.len + 1);
    if (!d || !host) dg_panic_oom();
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
    *out = d;
    return 0;
}
#define DG_DNS_THREADS 64
static dg_mutex dg_dns_mx = DG_MUTEX_INIT;
static dg_dns *dg_dns_head, *dg_dns_tail;
static int64_t dg_dns_threads;
static void dg_dns_answer(dg_dns* d) {
    if (DG_ATOMIC_ADD(&d->refs, 0) > 1) d->rc = dg_dns_query(d, SOCK_STREAM, 0); /* else the caller gave up while it was queued */
    d->cur = d->res;
    dg_inbox* home = d->home;
    int64_t key = d->key;
    DG_ATOMIC_ADD(&d->done, 1);
    dg_dns_release(d);
    dg_key_post(home, key, 1);
    dg_inbox_release(home);
}
static void dg_dns_loop(void) {
    for (;;) {
        dg_lock(&dg_dns_mx);
        dg_dns* d = dg_dns_head;
        if (d) dg_dns_head = d->next; else dg_dns_threads--;
        if (!dg_dns_head) dg_dns_tail = NULL;
        dg_unlock(&dg_dns_mx);
        if (!d) return;
        dg_dns_answer(d);
    }
}
#ifdef _WIN32
static DWORD WINAPI dg_dns_main(LPVOID p) { (void)p; dg_dns_loop(); return 0; }
static bool dg_dns_thread(void) {
    HANDLE h = CreateThread(NULL, 0, dg_dns_main, NULL, 0, NULL);
    if (h) CloseHandle(h);
    return h != NULL;
}
#else
static void* dg_dns_main(void* p) { (void)p; dg_dns_loop(); return NULL; }
static bool dg_dns_thread(void) {
    pthread_attr_t a;
    pthread_t th;
    pthread_attr_init(&a);
    pthread_attr_setdetachstate(&a, PTHREAD_CREATE_DETACHED);
    pthread_attr_setstacksize(&a, (size_t)1 << 20);
    bool ok = pthread_create(&th, &a, dg_dns_main, NULL) == 0;
    pthread_attr_destroy(&a);
    return ok;
}
#endif
/* Up to DG_DNS_THREADS lookups run at once, the rest queue; false when no thread is there to run this one. */
static bool dg_dns_queue(dg_dns* d) {
    dg_lock(&dg_dns_mx);
    if (dg_dns_threads < DG_DNS_THREADS) {
        if (dg_dns_thread()) dg_dns_threads++;
        else if (dg_dns_threads == 0) { dg_unlock(&dg_dns_mx); return false; }
    }
    if (dg_dns_tail) dg_dns_tail->next = d; else dg_dns_head = d;
    dg_dns_tail = d;
    dg_unlock(&dg_dns_mx);
    return true;
}
static bool dg_dns_start(dg_dns* d) {
    d->refs = 2;
    d->key = dg_task_park_key();
    d->home = dg_x.in;
    dg_lock(&dg_rmx);
    d->home->refs++;
    d->home->sources++;
    dg_unlock(&dg_rmx);
    if (dg_dns_queue(d)) return true;
    dg_lock(&dg_rmx);
    d->home->sources--;
    dg_unlock(&dg_rmx);
    dg_inbox_release(d->home);
    d->refs = 1;
    return false;
}
/* 0 = addresses ready, 10 = wait with dg_net_resolve_wait, else error code; `id` is freed by dg_net_resolve_free */
static int64_t dg_net_resolve(dg_str addr, int64_t* id, dg_str* msg) {
    dg_net_init();
    dg_dns* d;
    int64_t rc = dg_dns_parse(addr, &d, msg);
    if (rc) return rc;
    if (dg_dns_query(d, SOCK_STREAM, AI_NUMERICHOST) == 0) { d->cur = d->res; d->done = 1; rc = 0; }
    else if (dg_dns_start(d)) rc = 10;
    else { dg_dns_release(d); dg_net_text(msg, "không tạo được luồng phân giải địa chỉ"); return 5; }
    int64_t i = 0;
    while (i < dg_dns_cap && dg_dns_tab[i]) i++;
    if (i == dg_dns_cap) {
        int64_t cap = dg_dns_cap ? dg_dns_cap * 2 : 16;
        dg_dns_tab = (dg_dns**)realloc(dg_dns_tab, (size_t)cap * sizeof *dg_dns_tab);
        if (!dg_dns_tab) dg_panic_oom();
        memset(dg_dns_tab + dg_dns_cap, 0, (size_t)(cap - dg_dns_cap) * sizeof *dg_dns_tab);
        dg_dns_cap = cap;
    }
    dg_dns_tab[i] = d;
    *id = i;
    return rc;
}
#ifdef _WIN32
static void dg_wk_net_init(dg_inbox* in) {
    dg_lock(&dg_rmx);
    if (!dg_afd_ioctl) {
        dg_net_start();
        HMODULE nt = GetModuleHandleA("ntdll.dll");
        dg_afd_ioctl = (dg_afd_ioctl_fn)(void*)GetProcAddress(nt, "NtDeviceIoControlFile");
        dg_nt_set_file = (dg_nt_set_file_fn)(void*)GetProcAddress(nt, "NtSetInformationFile");
    }
    bool found = dg_afd_ioctl && dg_nt_set_file;
    dg_unlock(&dg_rmx);
    in->port = CreateIoCompletionPort(INVALID_HANDLE_VALUE, NULL, 0, 1);
    if (!found || !in->port) { fputs("std.net: không khởi tạo được IOCP\n", stderr); exit(1); }
}
static void dg_slot_arm(int64_t fd, dg_slot* sl) {
    ULONG want = (sl->r ? DG_AFD_READ : 0) | (sl->w ? DG_AFD_WRITE : 0);
    dg_afd_wait* w = sl->poll;
    if (w) {
        if ((w->mask & want) == want || w->kind == DG_WAIT_REARM) return;
        w->kind = DG_WAIT_REARM;
        CancelIoEx(w->info.h[0].h, (LPOVERLAPPED)&w->iosb);
        return;
    }
    w = (dg_afd_wait*)calloc(1, sizeof *w);
    if (!w) dg_panic_oom();
    w->kind = DG_WAIT_SOCK;
    w->fd = fd;
    w->mask = want;
    w->info.timeout.QuadPart = INT64_MAX;
    w->info.n = 1;
    w->info.h[0].h = dg_net_base((dg_sock)fd);
    w->info.h[0].events = want;
    LONG st = dg_afd_ioctl(w->info.h[0].h, NULL, NULL, &w->ov, &w->iosb, 0x00012024 /* IOCTL_AFD_POLL */,
                            &w->info, (ULONG)sizeof w->info, &w->info, (ULONG)sizeof w->info);
    if (st == 0 || st == DG_NT_PENDING) { sl->poll = w; dg_npolls++; return; } /* a packet follows either way */
    free(w); /* the call failed (e.g. a bad handle): wake now, the task's retry reports the error */
    dg_slot_wake(&sl->r);
    dg_slot_wake(&sl->w);
}
static void dg_net_poll(int64_t wait_ms) {
    OVERLAPPED_ENTRY e[64];
    dg_fine_timer(wait_ms);
    ULONG got = 0;
    DWORD t = wait_ms < 0 ? INFINITE : (DWORD)(wait_ms > 0x7ffffff0 ? 0x7ffffff0 : wait_ms);
    if (!GetQueuedCompletionStatusEx(dg_x.in->port, e, 64, &got, t, FALSE)) return; /* timeout: the loop turns again */
    for (ULONG i = 0; i < got; i++) { /* any event (even error/hangup) lets the task retry its call */
        dg_afd_wait* w = (dg_afd_wait*)e[i].lpOverlapped;
        if (!w) { dg_wk_drain(dg_x.in); continue; }
        dg_npolls--;
        if (w->kind != DG_WAIT_DEAD) {
            dg_slot* sl = &dg_slots[w->fd >> 2];
            ULONG ev = w->info.h[0].events;
            if ((LONG)w->iosb.status != 0) ev = w->kind == DG_WAIT_REARM ? 0 : DG_AFD_BAD;
            sl->poll = NULL;
            if (ev & DG_AFD_READ) dg_slot_wake(&sl->r);
            if (ev & DG_AFD_WRITE) dg_slot_wake(&sl->w);
            if (sl->r || sl->w) dg_slot_arm(w->fd, sl);
        }
        free(w);
    }
}
static dg_chan* dg_net_arm(int64_t fd, int64_t ev) {
    dg_exec_only();
    dg_chan* c = dg_future_new(8);
    dg_chan* tx = c;
    if (fd < 0 || (fd >> 2) > 0x3fffffff) { dg_net_ready(&tx); return c; }
    dg_slot_reserve(fd >> 2);
    dg_slot* sl = &dg_slots[fd >> 2];
    dg_slot_add(ev ? &sl->w : &sl->r, tx);
    dg_slot_arm(fd, sl);
    return c;
}
static void dg_net_expire(dg_timer* t) {
    dg_slot* sl = &dg_slots[t->fd >> 2];
    if (!dg_slot_drop(&sl->r, t->c)) dg_slot_drop(&sl->w, t->c);
}
#else
static void dg_slot_retry(dg_slot* sl) {
    dg_slot_wake(&sl->r);
    dg_slot_wake(&sl->w);
}
static int dg_ev_timeout(int64_t ms) { return ms < 0 ? -1 : ms > 0x7fffffff ? 0x7fffffff : (int)ms; }
#ifdef __linux__
static bool dg_ev_up(void) {
    if (dg_evfd < 0) dg_evfd = epoll_create1(EPOLL_CLOEXEC);
    return dg_evfd >= 0;
}
static void dg_slot_arm(int fd, dg_slot* sl) { /* (re)arm what is still pending; ONESHOT disarms the whole fd after a hit */
    struct epoll_event e;
    memset(&e, 0, sizeof e);
    e.events = EPOLLONESHOT | (sl->r ? EPOLLIN : 0) | (sl->w ? EPOLLOUT : 0);
    e.data.fd = fd;
    if (epoll_ctl(dg_evfd, EPOLL_CTL_MOD, fd, &e) != 0 && epoll_ctl(dg_evfd, EPOLL_CTL_ADD, fd, &e) != 0) dg_slot_retry(sl);
}
static bool dg_ev_add_wake(const dg_inbox* in) {
    struct epoll_event e;
    memset(&e, 0, sizeof e);
    e.events = EPOLLIN;
    e.data.fd = -1;
    return dg_ev_up() && epoll_ctl(dg_evfd, EPOLL_CTL_ADD, in->pipe[0], &e) == 0;
}
static void dg_net_poll(int64_t wait_ms) {
    struct epoll_event evs[256];
    int n = epoll_wait(dg_evfd, evs, 256, dg_ev_timeout(wait_ms));
    if (n <= 0) return; /* timeout, EINTR or error: the loop turns again */
    for (int i = 0; i < n; i++) { /* any event (even error/hangup) lets the task retry its call */
        int fd = evs[i].data.fd;
        if (fd < 0) { dg_wk_drain(dg_x.in); continue; }
        if (fd >= dg_capslots) continue;
        dg_slot* sl = &dg_slots[fd];
        uint32_t ev = evs[i].events, bad = EPOLLERR | EPOLLHUP;
        if (ev & (EPOLLIN | bad)) dg_slot_wake(&sl->r);
        if (ev & (EPOLLOUT | bad)) dg_slot_wake(&sl->w);
        if (sl->r || sl->w) dg_slot_arm(fd, sl);
    }
}
#else
static bool dg_ev_up(void) {
    if (dg_evfd < 0) {
        dg_evfd = kqueue();
        if (dg_evfd >= 0) fcntl(dg_evfd, F_SETFD, FD_CLOEXEC);
    }
    return dg_evfd >= 0;
}
static bool dg_ev_add(int fd, int filter, int flags) {
    struct kevent e;
    EV_SET(&e, (uintptr_t)fd, filter, EV_ADD | flags, 0, 0, NULL);
    return kevent(dg_evfd, &e, 1, NULL, 0, NULL) == 0;
}
static void dg_slot_arm(int fd, dg_slot* sl) {
    bool ok = (!sl->r || dg_ev_add(fd, EVFILT_READ, EV_ONESHOT)) && (!sl->w || dg_ev_add(fd, EVFILT_WRITE, EV_ONESHOT));
    if (!ok) dg_slot_retry(sl);
}
static bool dg_ev_add_wake(const dg_inbox* in) { return dg_ev_up() && dg_ev_add(in->pipe[0], EVFILT_READ, 0); }
static void dg_net_poll(int64_t wait_ms) {
    struct kevent evs[256];
    int t = dg_ev_timeout(wait_ms);
    struct timespec ts = { t / 1000, (long)(t % 1000) * 1000000L };
    int n = kevent(dg_evfd, NULL, 0, evs, 256, t < 0 ? NULL : &ts);
    if (n <= 0) return; /* timeout, EINTR or error: the loop turns again */
    for (int i = 0; i < n; i++) {
        int fd = (int)evs[i].ident;
        if (dg_x.in->up && fd == dg_x.in->pipe[0]) { dg_wk_drain(dg_x.in); continue; }
        if (fd >= dg_capslots) continue;
        dg_slot* sl = &dg_slots[fd];
        dg_slot_wake(evs[i].filter == EVFILT_WRITE ? &sl->w : &sl->r);
    }
}
#endif
static void dg_wk_net_init(dg_inbox* in) {
    if (!dg_ev_add_wake(in)) dg_panic_cstr("không đăng ký được pipe đánh thức của vòng lặp async");
}
static dg_chan* dg_net_arm(int64_t fd, int64_t ev) {
    dg_exec_only();
    dg_chan* c = dg_future_new(8);
    dg_chan* tx = c;
    if (fd < 0 || fd > 0x3fffffff || !dg_ev_up()) { dg_net_ready(&tx); return c; }
    dg_slot_reserve(fd);
    dg_slot* sl = &dg_slots[fd];
    dg_slot_add(ev ? &sl->w : &sl->r, tx);
    dg_slot_arm((int)fd, sl);
    return c;
}
static void dg_net_expire(dg_timer* t) {
    dg_slot* sl = &dg_slots[t->fd];
    if (!dg_slot_drop(&sl->r, t->c)) dg_slot_drop(&sl->w, t->c);
}
#endif
static int64_t dg_net_deadline(int64_t ms) { return dg_deadline(dg_now_ms(), ms); }
static dg_chan* dg_net_limit(dg_chan* c, int64_t fd, int64_t at) {
    if (at != INT64_MAX && !dg_chan_has(c)) {
        dg_timer t = { at, 0, dg_clone_tx(&c), fd, NULL };
        dg_timer_add(&dg_x, t);
    }
    return c;
}
/* Future: 0 = `fd` is readable (ev 0) / writable (ev 1), 1 = the clock passed `at` (dg_net_deadline; INT64_MAX = never) */
static dg_chan* dg_net_wait_os(int64_t fd, int64_t ev, int64_t at) { return dg_net_limit(dg_net_arm(fd, ev), fd, at); }
static dg_chan* dg_net_wait(int64_t fd, int64_t ev, int64_t at) { return dg_net_wait_os(dg_net_os(fd), ev, at); }
static dg_chan* dg_net_resolve_wait(int64_t id, int64_t at) {
    dg_dns* d = dg_dns_get(id);
    bool asked = d && d->key && DG_ATOMIC_ADD(&d->done, 0) == 0;
    return asked ? dg_task_park(d->key, at) : dg_net_wait_os(-1, 0, at);
}
static void dg_net_resolve_free(int64_t id) {
    dg_dns* d = dg_dns_get(id);
    if (!d) return;
    dg_dns_tab[id] = NULL;
    dg_dns_release(d);
}
static int64_t dg_net_open(dg_str addr, int type, int64_t* fd, dg_str* msg) {
    dg_net_init();
    dg_dns* d;
    int64_t rc = dg_dns_parse(addr, &d, msg);
    if (rc) return rc;
    if (dg_dns_query(d, type, AI_PASSIVE) != 0) { dg_dns_release(d); dg_net_text(msg, "không phân giải được địa chỉ"); return 5; }
    dg_sock s = DG_BADSOCK;
    int err = 0;
    for (struct addrinfo* p = d->res; p; p = p->ai_next) {
        s = socket(p->ai_family, p->ai_socktype, p->ai_protocol);
        if (s == DG_BADSOCK) { err = dg_net_errno(); continue; }
#ifndef _WIN32
        int one = 1;
        if (type == SOCK_STREAM) setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
#endif
        if (bind(s, p->ai_addr, (int)p->ai_addrlen) == 0 && (type == SOCK_DGRAM || listen(s, SOMAXCONN) == 0)) break;
        err = dg_net_errno();
        dg_sock_close(s);
        s = DG_BADSOCK;
    }
    dg_dns_release(d);
    if (s == DG_BADSOCK) return dg_net_fail(err, msg);
    int pe = dg_net_prep(s);
    if (pe) { dg_sock_close(s); return dg_net_fail(pe, msg); }
    *fd = dg_net_handle((int64_t)s);
    return 0;
}
static int64_t dg_net_listen(dg_str addr, int64_t* fd, dg_str* msg) { return dg_net_open(addr, SOCK_STREAM, fd, msg); }
static void dg_net_addr_text(const struct sockaddr_storage* ss, socklen_t n, dg_str* out) {
    char h[256], sv[32];
    if (getnameinfo((const struct sockaddr*)ss, n, h, sizeof h, sv, sizeof sv, NI_NUMERICHOST | NI_NUMERICSERV) != 0) return;
    char b[320];
    snprintf(b, sizeof b, ss->ss_family == AF_INET6 ? "[%s]:%s" : "%s:%s", h, sv);
    dg_net_text(out, b);
}
static void dg_net_resolved(int64_t id, dg_str* out) {
    dg_dns* d = dg_dns_get(id);
    if (!d || !__atomic_load_n(&d->done, __ATOMIC_ACQUIRE) || d->rc != 0) return;
    dg_sb sb = { NULL, 0, 0 };
    for (const struct addrinfo* a = d->res; a; a = a->ai_next) {
        if (a->ai_family != AF_INET && a->ai_family != AF_INET6) continue;
        struct sockaddr_storage ss;
        memset(&ss, 0, sizeof ss);
        memcpy(&ss, a->ai_addr, (size_t)a->ai_addrlen);
        dg_str one = { 0 };
        dg_net_addr_text(&ss, (socklen_t)a->ai_addrlen, &one);
        dg_sb_str(&sb, one);
        dg_sb_byte(&sb, '\n');
        dg_drop_str(&one);
    }
    dg_set_owned(out, &sb);
}
static void dg_net_local_addr(int64_t fd, dg_str* out) {
    fd = dg_net_os(fd);
    struct sockaddr_storage ss;
    socklen_t n = (socklen_t)sizeof ss;
    if (getsockname((dg_sock)fd, (struct sockaddr*)&ss, &n) == 0) dg_net_addr_text(&ss, n, out);
}
static void dg_net_ip_add(dg_sb* sb, const struct sockaddr* a) {
    if (!a || (a->sa_family != AF_INET && a->sa_family != AF_INET6)) return;
    if (a->sa_family == AF_INET) {
        uint32_t ip = ntohl(((const struct sockaddr_in*)a)->sin_addr.s_addr);
        if (ip == 0 || ip >> 24 == 127 || ip >> 16 == 0xA9FE) return;
    } else {
        const struct in6_addr* ip = &((const struct sockaddr_in6*)a)->sin6_addr;
        if (IN6_IS_ADDR_LOOPBACK(ip) || IN6_IS_ADDR_LINKLOCAL(ip) || IN6_IS_ADDR_UNSPECIFIED(ip)) return;
    }
    char h[256];
    socklen_t n = a->sa_family == AF_INET ? (socklen_t)sizeof(struct sockaddr_in) : (socklen_t)sizeof(struct sockaddr_in6);
    if (getnameinfo(a, n, h, sizeof h, NULL, 0, NI_NUMERICHOST) != 0) return;
    dg_sb_lit(sb, h, (int64_t)strlen(h));
    dg_sb_byte(sb, '\n');
}
static void dg_net_ip_route(dg_sb* sb, int family, const char* there) {
    struct addrinfo hints, *to = NULL;
    memset(&hints, 0, sizeof hints);
    hints.ai_family = family;
    hints.ai_socktype = SOCK_DGRAM;
    hints.ai_flags = AI_NUMERICHOST;
    if (getaddrinfo(there, "9", &hints, &to) != 0) return;
    dg_sock s = socket(family, SOCK_DGRAM, 0);
    struct sockaddr_storage me;
    socklen_t n = (socklen_t)sizeof me;
    if (s != DG_BADSOCK && connect(s, to->ai_addr, (socklen_t)to->ai_addrlen) == 0 && getsockname(s, (struct sockaddr*)&me, &n) == 0) dg_net_ip_add(sb, (struct sockaddr*)&me);
    if (s != DG_BADSOCK) dg_sock_close(s);
    freeaddrinfo(to);
}
static void dg_net_local_ips(dg_str* out) {
    dg_net_start();
    dg_sb sb = { NULL, 0, 0 };
    dg_net_ip_route(&sb, AF_INET, "192.0.2.1");
    dg_net_ip_route(&sb, AF_INET6, "2001:db8::1");
#ifdef _WIN32
    char name[256];
    struct addrinfo* all = NULL;
    if (gethostname(name, sizeof name) == 0 && getaddrinfo(name, NULL, NULL, &all) == 0) {
        for (struct addrinfo* a = all; a; a = a->ai_next) dg_net_ip_add(&sb, a->ai_addr);
        freeaddrinfo(all);
    }
#else
    struct ifaddrs* all = NULL;
    if (getifaddrs(&all) == 0) {
        for (struct ifaddrs* a = all; a; a = a->ifa_next) if (a->ifa_flags & IFF_UP) dg_net_ip_add(&sb, a->ifa_addr);
        freeifaddrs(all);
    }
#endif
    dg_set_owned(out, &sb);
}
static int64_t dg_net_accept(int64_t fd, int64_t* out, dg_str* msg) {
    fd = dg_net_os(fd);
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
    *out = dg_net_handle((int64_t)s);
    return 0;
}
/* Starts a connect to the next address of lookup `id`: 0 connected, 10 in progress, 12 no address left, else error code */
#ifdef _WIN32
/* A closed port on this machine is refused at once; by default Windows retries for two seconds first */
static void dg_net_fail_fast(dg_sock s, const struct sockaddr* to) {
    enum { TCP_INITIAL_RTO = 0x98000011, UNSPECIFIED_RTT = 0xffff, NO_SYN_RETRANSMISSIONS = 0xfe };
    static const unsigned char home[16] = { [15] = 1 };
    bool local = to->sa_family == AF_INET ? (ntohl(((const struct sockaddr_in*)to)->sin_addr.s_addr) >> 24) == 127
                                          : to->sa_family == AF_INET6 && memcmp(&((const struct sockaddr_in6*)to)->sin6_addr, home, sizeof home) == 0;
    struct { USHORT rtt; UCHAR retries; } once = { UNSPECIFIED_RTT, NO_SYN_RETRANSMISSIONS };
    DWORD n = 0;
    if (local) WSAIoctl(s, (DWORD)TCP_INITIAL_RTO, &once, sizeof once, NULL, 0, &n, NULL, NULL);
}
#else
static void dg_net_fail_fast(dg_sock s, const struct sockaddr* to) { (void)s; (void)to; }
#endif
static int64_t dg_net_connect(int64_t id, int64_t* fd, dg_str* msg) {
    dg_dns* d = dg_dns_get(id);
    if (!d || DG_ATOMIC_ADD(&d->done, 0) == 0) return 12;
    struct addrinfo* p = d->cur;
    if (!p) return 12;
    d->cur = p->ai_next;
    dg_sock s = socket(p->ai_family, p->ai_socktype, p->ai_protocol);
    if (s == DG_BADSOCK) return dg_net_fail(dg_net_errno(), msg);
    int e = dg_net_prep(s);
    if (!e) {
        dg_net_nodelay(s);
        dg_net_fail_fast(s, p->ai_addr);
        if (connect(s, p->ai_addr, (int)p->ai_addrlen) == 0) { *fd = dg_net_handle((int64_t)s); return 0; }
        e = dg_net_errno();
        if (dg_net_again(e)) { *fd = dg_net_handle((int64_t)s); return 10; }
    }
    dg_sock_close(s);
    return dg_net_fail(e, msg);
}
static int64_t dg_net_connect_done(int64_t fd, dg_str* msg) {
    fd = dg_net_os(fd);
    int e = 0;
    socklen_t n = (socklen_t)sizeof e;
    if (getsockopt((dg_sock)fd, SOL_SOCKET, SO_ERROR, (char*)&e, &n) != 0) e = dg_net_errno();
    return e == 0 ? 0 : dg_net_fail(e, msg);
}
typedef struct { int64_t fd; int n; char b[4]; } dg_utf8_part;
static DG_EXEC_OWN dg_utf8_part* dg_parts;
static DG_EXEC_OWN int64_t dg_nparts, dg_capparts;
static int dg_part_take(int64_t fd, char* out) {
    for (int64_t i = 0; i < dg_nparts; i++)
        if (dg_parts[i].fd == fd) {
            int n = dg_parts[i].n;
            memcpy(out, dg_parts[i].b, (size_t)n);
            dg_parts[i] = dg_parts[--dg_nparts];
            return n;
        }
    return 0;
}
static void dg_part_put(int64_t fd, const char* b, int n) {
    if (dg_nparts == dg_capparts) {
        dg_capparts = dg_capparts ? dg_capparts * 2 : 16;
        dg_parts = (dg_utf8_part*)realloc(dg_parts, (size_t)dg_capparts * sizeof *dg_parts);
        if (!dg_parts) dg_panic_oom();
    }
    dg_utf8_part* p = &dg_parts[dg_nparts++];
    p->fd = fd;
    p->n = n;
    memcpy(p->b, b, (size_t)n);
}
static int64_t dg_utf8_cut(const char* b, int64_t n) {
    for (int64_t j = 1; j <= 3 && j <= n; j++) {
        unsigned char c = (unsigned char)b[n - j];
        if ((c & 0xC0) == 0x80) continue;
        int need = c >= 0xF0 ? 4 : c >= 0xE0 ? 3 : c >= 0xC0 ? 2 : 1;
        return need > j ? n - j : n;
    }
    return n;
}
static size_t dg_utf8_first(unsigned char c) { return c >= 0xF0 ? 4 : c >= 0xE0 ? 3 : c >= 0xC0 ? 2 : 1; }
static int64_t dg_net_read(int64_t fd, int64_t max, dg_str* out, dg_str* msg) {
    fd = dg_net_os(fd);
    char buf[65536];
    if (max < 1) max = 1;
    if (max > (int64_t)sizeof buf) max = (int64_t)sizeof buf;
    int held = dg_part_take(fd, buf);
    int64_t room = max > held ? max - held : 1;
    int64_t n = (int64_t)recv((dg_sock)fd, buf + held, (int)room, 0);
    if (n < 0) {
        int e = dg_net_errno();
        if (held) dg_part_put(fd, buf, held);
        return dg_net_again(e) ? 10 : dg_net_fail(e, msg);
    }
    int64_t k = held + n;
    if (n > 0) {
        k = dg_utf8_cut(buf, held + n);
        if (k < held + n) dg_part_put(fd, buf + k, (int)(held + n - k));
        if (k == 0) return 10;
    }
    dg_sb sb = { NULL, 0, 0 };
    dg_sb_lit(&sb, buf, k);
    dg_set_owned_str(out, dg_proc_text(&sb)); /* bad UTF-8 -> U+FFFD, like std.process output */
    return 0;
}
static int64_t dg_net_read_bytes(int64_t fd, int64_t max, void* out, dg_str* msg) {
    fd = dg_net_os(fd);
    char buf[65536];
    if (max < 1) max = 1;
    if (max > (int64_t)sizeof buf) max = (int64_t)sizeof buf;
    int64_t n = dg_part_take(fd, buf);
    if (n > max) {
        dg_part_put(fd, buf + max, (int)(n - max));
        n = max;
    } else if (n == 0) {
        n = (int64_t)recv((dg_sock)fd, buf, (int)max, 0);
        if (n < 0) {
            int e = dg_net_errno();
            return dg_net_again(e) ? 10 : dg_net_fail(e, msg);
        }
    }
    dg_u8s_set(out, buf, n);
    return 0;
}
static int64_t dg_net_send(int64_t fd, const void* data, int64_t len, int64_t off, int64_t* n, dg_str* msg) {
    fd = dg_net_os(fd);
    if (off < 0 || off > len) { dg_net_text(msg, "độ lệch ghi ngoài bộ đệm"); return 5; } /* S1: raw entry point */
    int64_t left = len - off;
    if (left > 1 << 20) left = 1 << 20;
    int64_t w = (int64_t)send((dg_sock)fd, (const char*)data + off, (int)left, DG_SEND_FLAGS);
    if (w < 0) {
        int e = dg_net_errno();
        return dg_net_again(e) ? 10 : dg_net_fail(e, msg);
    }
    *n = w;
    return 0;
}
static int64_t dg_net_write(int64_t fd, dg_str data, int64_t off, int64_t* n, dg_str* msg) { return dg_net_send(fd, data.ptr, data.len, off, n, msg); }
static int64_t dg_net_write_bytes(int64_t fd, void* data, int64_t off, int64_t* n, dg_str* msg) {
    const dg_u8s* l = (const dg_u8s*)data;
    return dg_net_send(fd, l->data, l->len, off, n, msg);
}
static int64_t dg_net_udp_bind(dg_str addr, int64_t* fd, dg_str* msg) { return dg_net_open(addr, SOCK_DGRAM, fd, msg); }
static int64_t dg_net_udp_recv(int64_t fd, int64_t max, void* out, dg_str* from, dg_str* msg) {
    fd = dg_net_os(fd);
    char buf[65536];
    struct sockaddr_storage ss;
    socklen_t sn = (socklen_t)sizeof ss;
    int64_t n = (int64_t)recvfrom((dg_sock)fd, buf, sizeof buf, 0, (struct sockaddr*)&ss, &sn);
    if (n < 0) {
        int e = dg_net_errno();
#ifdef _WIN32
        if (e == WSAECONNRESET || e == WSAENETRESET) return 10;
#endif
        return dg_net_again(e) ? 10 : dg_net_fail(e, msg);
    }
    if (n > max) { dg_net_text(msg, "gói UDP lớn hơn giới hạn `max`"); return 5; }
    dg_net_addr_text(&ss, sn, from);
    dg_u8s_set(out, buf, n);
    return 0;
}
static int64_t dg_net_udp_send(int64_t fd, int64_t id, void* data, dg_str* msg) {
    fd = dg_net_os(fd);
    const dg_u8s* l = (const dg_u8s*)data;
    dg_dns* d = dg_dns_get(id);
    if (l->len > 65507) { dg_net_text(msg, "gói UDP dài hơn 65507 byte"); return 5; }
    struct sockaddr_storage me;
    socklen_t mn = (socklen_t)sizeof me;
    if (getsockname((dg_sock)fd, (struct sockaddr*)&me, &mn) != 0) return dg_net_fail(dg_net_errno(), msg);
    if (d && DG_ATOMIC_ADD(&d->done, 0) != 0)
        for (struct addrinfo* p = d->res; p; p = p->ai_next) {
            if (p->ai_family != (int)me.ss_family) continue;
            int64_t w = (int64_t)sendto((dg_sock)fd, l->len ? (const char*)l->data : "", (int)l->len, DG_SEND_FLAGS, p->ai_addr, (socklen_t)p->ai_addrlen);
            if (w >= 0) return 0;
            int e = dg_net_errno();
            return dg_net_again(e) ? 10 : dg_net_fail(e, msg);
        }
    dg_net_text(msg, "không phân giải được địa chỉ");
    return 5;
}
static void dg_net_abort(int64_t fd) {
    fd = dg_net_os(fd);
    if (fd < 0) return;
    shutdown((dg_sock)fd, 2);
#ifdef _WIN32
    if ((fd >> 2) < dg_capslots) {
        dg_slot_wake(&dg_slots[fd >> 2].r);
        dg_slot_wake(&dg_slots[fd >> 2].w);
    }
#endif
}
static void dg_net_finish(int64_t fd) {
    fd = dg_net_os(fd);
    if (fd >= 0) shutdown((dg_sock)fd, 1);
}
static void dg_net_close(int64_t handle) {
    int64_t fd = dg_net_os(handle);
    if (fd < 0) return;
    char part[4];
    dg_part_take(fd, part);
#ifdef _WIN32
    if ((fd >> 2) < dg_capslots) {
        dg_slot* sl = &dg_slots[fd >> 2];
        if (sl->poll) sl->poll->kind = DG_WAIT_DEAD;
        sl->poll = NULL;
        dg_slot_wake(&sl->r);
        dg_slot_wake(&sl->w);
    }
#else
    if (dg_evfd >= 0 && fd < dg_capslots) { /* tasks waiting on this fd wake up and see the error on retry */
#ifdef __linux__
        epoll_ctl(dg_evfd, EPOLL_CTL_DEL, (int)fd, NULL);
#endif
        dg_slot_retry(&dg_slots[fd]);
    }
#endif
    __atomic_store_n(dg_net_owner(fd, true), ((uint32_t)(handle >> 32) + 1) & DG_GEN_LAST, __ATOMIC_RELEASE);
    dg_sock_close((dg_sock)fd);
}
#endif
#endif

/* ---------------------------------------------------------------- std.python */
#ifdef DG_PY
typedef struct { double* data; int64_t len, cap; } dg_f64s;
static void dg_py_put(void* list, void* values) {
    dg_u8s* l = (dg_u8s*)list;
    const dg_f64s* xs = (const dg_f64s*)values;
    int64_t n = xs->len * 8;
    if (n == 0) return;
    if (l->cap - l->len < n) {
        int64_t cap = l->len + n > l->cap * 2 ? l->len + n : l->cap * 2;
        l->data = (uint8_t*)dg_realloc_n(l->data, cap, 1);
        l->cap = cap;
    }
    memcpy(l->data + l->len, xs->data, (size_t)n);
    l->len += n;
}
static int64_t dg_py_get(void* list, int64_t from, int64_t n, void* values) {
    const dg_u8s* l = (const dg_u8s*)list;
    dg_f64s* xs = (dg_f64s*)values;
    if (from < 0 || n < 0 || from > l->len || n > (l->len - from) / 8) return 0;
    if (xs->cap < n) {
        xs->data = (double*)dg_realloc_n(xs->data, n, 8);
        xs->cap = n;
    }
    if (n > 0) memcpy(xs->data, l->data + from, (size_t)n * 8);
    xs->len = n;
    return 1;
}
static int64_t dg_py_fail(const char* t, dg_str* msg) {
    dg_set_owned_str(msg, dg_str_copy_n(t, (int64_t)strlen(t)));
    return 1;
}
#if defined(__wasm__) || (defined(__linux__) && !defined(__GLIBC__))
static int64_t dg_py_call(dg_str lib, dg_str code, void* request, void* reply, dg_str* msg) {
    (void)lib; (void)code; (void)request; (void)reply;
    return dg_py_fail("không gọi được Python trên nền tảng này (trên Linux dùng --target linux-x64-gnu)", msg);
}
#else
#ifndef _WIN32
#include <dlfcn.h>
#include <arpa/inet.h>
#endif
typedef struct {
    int (*is_init)(void); void (*init)(int); void* (*save)(void); int (*enter)(void); void (*leave)(int);
    void* (*compile)(const char*, const char*, int); void* (*eval)(void*, void*, void*); void* (*builtins)(void);
    void* (*dict)(void); int (*dict_set)(void*, const char*, void*); void* (*dict_get)(void*, const char*);
    void* (*bytes)(const char*, intptr_t); int (*bytes_view)(void*, char**, intptr_t*);
    void* (*call)(void*, ...); void (*incref)(void*); void (*decref)(void*); void (*clear)(void);
} dg_py_api;
static dg_py_api dg_pya;
static void* dg_py_entry;
static dg_mutex dg_py_mx = DG_MUTEX_INIT;
static bool dg_py_symbols(dg_str lib) {
#ifdef _WIN32
    size_t n = 0;
    wchar_t* path = dg_proc_wide(lib.ptr, lib.len, &n);
    HMODULE h = path ? LoadLibraryExW(path, NULL, LOAD_WITH_ALTERED_SEARCH_PATH) : NULL;
    dg_free(path);
#define DG_PY_SYM(f, name) if (!(*(void**)&dg_pya.f = (void*)GetProcAddress(h, name))) return false
#else
    char* path = (char*)dg_pc_new(lib);
    void* h = path ? dlopen(path, RTLD_NOW | RTLD_GLOBAL) : NULL;
    dg_free(path);
#define DG_PY_SYM(f, name) if (!(*(void**)&dg_pya.f = dlsym(h, name))) return false
#endif
    if (!h) return false;
    DG_PY_SYM(is_init, "Py_IsInitialized"); DG_PY_SYM(init, "Py_InitializeEx"); DG_PY_SYM(save, "PyEval_SaveThread");
    DG_PY_SYM(enter, "PyGILState_Ensure"); DG_PY_SYM(leave, "PyGILState_Release"); DG_PY_SYM(compile, "Py_CompileString");
    DG_PY_SYM(eval, "PyEval_EvalCode"); DG_PY_SYM(builtins, "PyEval_GetBuiltins"); DG_PY_SYM(dict, "PyDict_New");
    DG_PY_SYM(dict_set, "PyDict_SetItemString"); DG_PY_SYM(dict_get, "PyDict_GetItemString");
    DG_PY_SYM(bytes, "PyBytes_FromStringAndSize"); DG_PY_SYM(bytes_view, "PyBytes_AsStringAndSize");
    DG_PY_SYM(call, "PyObject_CallFunctionObjArgs"); DG_PY_SYM(incref, "Py_IncRef"); DG_PY_SYM(decref, "Py_DecRef");
    DG_PY_SYM(clear, "PyErr_Clear");
#undef DG_PY_SYM
    return true;
}
static void* dg_py_boot(dg_str code) {
    char* text = (char*)dg_alloc((size_t)code.len + 1);
    memcpy(text, code.ptr, (size_t)code.len);
    text[code.len] = 0;
    void* entry = NULL;
    void* globals = dg_pya.dict();
    void* compiled = dg_pya.compile(text, "<dungeon>", 257);
    dg_free(text);
    if (globals && compiled && dg_pya.dict_set(globals, "__builtins__", dg_pya.builtins()) == 0) {
        void* done = dg_pya.eval(compiled, globals, globals);
        if (done) {
            entry = dg_pya.dict_get(globals, "call");
            if (entry) dg_pya.incref(entry);
            dg_pya.decref(done);
        }
    }
    dg_pya.clear();
    if (compiled) dg_pya.decref(compiled);
    if (globals) dg_pya.decref(globals);
    return entry;
}
static const char* dg_py_start(dg_str lib, dg_str code) {
    static bool tried, loaded;
    if (dg_py_entry) return NULL;
    if (!tried) {
        tried = true;
        loaded = dg_py_symbols(lib);
        if (loaded && !dg_pya.is_init()) {
            dg_pya.init(0);
            dg_pya.save();
        }
    }
    if (!loaded) return "không nạp được thư viện Python đã chọn lúc build";
    int gil = dg_pya.enter();
    dg_py_entry = dg_py_boot(code);
    dg_pya.leave(gil);
    return dg_py_entry ? NULL : "Python không chạy được mã khởi động (cần Python 3.8 trở lên)";
}
static int64_t dg_py_call(dg_str lib, dg_str code, void* request, void* reply, dg_str* msg) {
    const dg_u8s* in = (const dg_u8s*)request;
    dg_lock(&dg_py_mx);
    const char* bad = dg_py_start(lib, code);
    dg_unlock(&dg_py_mx);
    if (bad) return dg_py_fail(bad, msg);
    fflush(stdout);
    int gil = dg_pya.enter();
    void* arg = dg_pya.bytes((const char*)in->data, (intptr_t)in->len);
    void* res = arg ? dg_pya.call(dg_py_entry, arg, (void*)NULL) : NULL;
    char* data = NULL;
    intptr_t len = 0;
    bool ok = res && dg_pya.bytes_view(res, &data, &len) == 0;
    if (ok) dg_u8s_set(reply, data, (int64_t)len);
    else dg_pya.clear();
    if (res) dg_pya.decref(res);
    if (arg) dg_pya.decref(arg);
    dg_pya.leave(gil);
    return ok ? 0 : dg_py_fail("Python hết bộ nhớ hoặc lỗi nội bộ", msg);
}
#endif
#endif

/* ---------------------------------------------------------------- std.net TLS client */
/* A TLS stream is a connected `std.net` socket plus a state record kept here (looked up by the fd). Same
   contract as the TCP calls: 0 ok, 10 wants the socket readable, 11 wants it writable, 6 TLS error (message in
   `msg`), 1-5 as for TCP. The Dungeon side loops and awaits `dg_net_wait`. Windows: Schannel (SSPI), TLS 1.2+,
   the certificate is validated by this code (CertGetCertificateChain + CERT_CHAIN_POLICY_SSL with the host name)
   against the OS store, or only against the given PEM CA(s) through a chain engine with an exclusive root.
   Certificates are checked against the CRLs given to dg_tls_start (servers) or dg_tls_revoke (clients); nothing is downloaded. */
#ifdef DG_NET
#if defined(__wasm__)
static int64_t dg_tls_unsupported(dg_str* msg) {
    const char* t = "TLS chưa hỗ trợ trên nền tảng này";
    dg_set_owned_str(msg, dg_str_copy_n(t, (int64_t)strlen(t)));
    return 6;
}
static int64_t dg_tls_start(int64_t fd, dg_str name, dg_str ca, int64_t use_ca, dg_str crls, int64_t own, int64_t web, dg_str* msg) { (void)crls; (void)web; (void)own; (void)fd; (void)name; (void)ca; (void)use_ca; return dg_tls_unsupported(msg); }
static int64_t dg_tls_config(dg_str cert, dg_str key, dg_str clients, int64_t* id, dg_str* msg) { (void)clients; (void)cert; (void)key; (void)id; return dg_tls_unsupported(msg); }
static int64_t dg_tls_revoke(int64_t id, dg_str clients, dg_str crls, dg_str* msg) { (void)id; (void)clients; (void)crls; return dg_tls_unsupported(msg); }
static int64_t dg_tls_accept(int64_t fd, int64_t id, int64_t web, dg_str* msg) { (void)fd; (void)id; (void)web; return dg_tls_unsupported(msg); }
static int64_t dg_tls_handshake(int64_t fd, dg_str* msg) { (void)fd; return dg_tls_unsupported(msg); }
static int64_t dg_tls_read_bytes(int64_t fd, int64_t max, void* o, dg_str* msg) { (void)fd; (void)max; (void)o; return dg_tls_unsupported(msg); }
static int64_t dg_tls_write_bytes(int64_t fd, void* d, int64_t off, int64_t* n, dg_str* msg) { (void)fd; (void)d; (void)off; (void)n; return dg_tls_unsupported(msg); }
static int64_t dg_tls_read(int64_t fd, int64_t max, dg_str* o, dg_str* msg) { (void)fd; (void)max; (void)o; return dg_tls_unsupported(msg); }
static int64_t dg_tls_write(int64_t fd, dg_str d, int64_t off, int64_t* n, dg_str* msg) { (void)fd; (void)d; (void)off; (void)n; return dg_tls_unsupported(msg); }
static int64_t dg_tls_flush(int64_t fd, dg_str* msg) { (void)fd; return dg_tls_unsupported(msg); }
static void dg_tls_close(int64_t fd) { dg_net_close(fd); }
static void dg_tls_peer(int64_t fd, void* out) { (void)fd; dg_u8s_set(out, NULL, 0); }
static void dg_tls_sent(int64_t fd, int64_t which, void* out) { (void)fd; (void)which; dg_u8s_set(out, NULL, 0); }
static int64_t dg_tls_http2(int64_t fd) { (void)fd; return 0; }
#elif !defined(_WIN32)
typedef struct { int64_t fd, handle; void *ctx, *ssl; int hs, eof, server; unsigned char* pl; size_t pl_len, pl_off, pl_cap; } dg_tls;
static int64_t dg_tls_msg(dg_str* msg, const char* t) {
    dg_set_owned_str(msg, dg_str_copy_n(t, (int64_t)strlen(t)));
    return 6;
}
#if defined(DG_TLS_BUNDLED) || defined(__APPLE__) || (defined(__linux__) && !defined(__GLIBC__))
#define DG_WEAK extern __attribute__((weak))
DG_WEAK void* dgm_client(int fd, const char* host, const char* ca, size_t ca_len, const char* crls, size_t crls_len, void* own, int web, const char** why);
DG_WEAK int dgm_http2(void* s);
DG_WEAK void* dgm_config(const char* cert, size_t cert_len, const char* key, size_t key_len, const char* clients, size_t clients_len, const char** why);
DG_WEAK int dgm_revoke(void* config, const char* crls, size_t len);
DG_WEAK void dgm_config_free(void* config);
DG_WEAK void* dgm_server(void* config, int fd, int web);
DG_WEAK int dgm_handshake(void* s);
DG_WEAK int dgm_read(void* s, void* p, int n);
DG_WEAK int dgm_write(void* s, const void* p, int n);
DG_WEAK void dgm_close_notify(void* s);
DG_WEAK void dgm_error(void* s, char* b, size_t cap);
DG_WEAK void dgm_free(void* s);
DG_WEAK size_t dgm_peer(void* s, const unsigned char** der);
DG_WEAK size_t dgm_sent(void* s, size_t which, const unsigned char** der);
static const char* dg_tls_missing(void) { return dgm_client ? NULL : "chương trình được link mà không có mbedTLS"; }
static void dg_tls_drop(dg_tls* t) { if (t->ssl) dgm_free(t->ssl); }
static void dg_tls_cfg_drop(void** ctx) { dgm_config_free(*ctx); }
static int64_t dg_tls_status(dg_tls* t, int rc, dg_str* msg) {
    if (rc != -6) return -rc;
    char b[320];
    dgm_error(t->ssl, b, sizeof b);
    return dg_tls_msg(msg, b);
}
static const char* dg_tls_client(dg_tls* t, const char* host, dg_str ca, int64_t use_ca, dg_str crls, void* own, bool web) {
    const char* why = NULL;
    t->ssl = dgm_client((int)t->fd, host, use_ca ? ca.ptr : NULL, use_ca ? (size_t)ca.len : 0, crls.ptr, (size_t)crls.len, own, web, &why);
    return t->ssl ? NULL : why;
}
static const char* dg_tls_server_ctx(dg_str cert, dg_str key, dg_str clients, void** ctx) {
    const char* why = NULL;
    *ctx = dgm_config(cert.ptr, (size_t)cert.len, key.ptr, (size_t)key.len, clients.ptr, (size_t)clients.len, &why);
    return *ctx ? NULL : why;
}
static const char* dg_tls_renew(void** ctx, dg_str clients, dg_str crls) {
    (void)clients;
    return dgm_revoke(*ctx, crls.ptr, (size_t)crls.len) ? NULL : "không đọc được danh sách thu hồi (PEM, X509 CRL)";
}
static bool dg_tls_server(dg_tls* t, void* ctx, bool web) { return (t->ssl = dgm_server(ctx, (int)t->fd, web)) != NULL; }
static int dg_tls_step(dg_tls* t) { return dgm_handshake(t->ssl); }
static int dg_tls_recv_some(dg_tls* t, void* p, int n) { return dgm_read(t->ssl, p, n); }
static int dg_tls_send_some(dg_tls* t, const void* p, int n) { return dgm_write(t->ssl, p, n); }
static void dg_tls_bye(dg_tls* t) { dgm_close_notify(t->ssl); }
static bool dg_tls_chose_http2(dg_tls* t) { return dgm_http2(t->ssl) != 0; }
static void dg_tls_sent_der(dg_tls* t, int64_t which, void* out) {
    const unsigned char* der = NULL;
    size_t n = dgm_sent(t->ssl, (size_t)which, &der);
    dg_u8s_set(out, (const char*)der, (int64_t)n);
}
static void dg_tls_peer_der(dg_tls* t, void* out) {
    const unsigned char* der = NULL;
    size_t n = dgm_peer(t->ssl, &der);
    dg_u8s_set(out, (const char*)der, (int64_t)n);
}
#else
#include <dlfcn.h>
#include <arpa/inet.h>
typedef struct {
    void* (*client_method)(void); void* (*ctx_new)(void*); void (*ctx_free)(void*); long (*ctx_ctrl)(void*, int, long, void*);
    int (*ctx_default_paths)(void*); void* (*ctx_store)(void*); void* (*ssl_new)(void*); void (*ssl_free)(void*);
    int (*set_fd)(void*, int); long (*ssl_ctrl)(void*, int, long, void*); int (*set1_host)(void*, const char*); void* (*get0_param)(void*); int (*set1_ip)(void*, const char*);
    void (*set_verify)(void*, int, void*); int (*connect)(void*); int (*read)(void*, void*, int); int (*write)(void*, const void*, int);
    int (*shutdown)(void*); int (*get_error)(const void*, int); long (*verify_result)(const void*);
    unsigned long (*err_get)(void); void (*err_str)(unsigned long, char*, size_t); void (*err_clear)(void);
    void* (*bio_mem)(const void*, int); int (*bio_free)(void*); void* (*pem_x509)(void*, void*, void*, void*);
    int (*store_add)(void*, void*); int (*store_add_crl)(void*, void*); int (*store_flags)(void*, unsigned long); void* (*pem_crl)(void*, void*, void*, void*); void (*crl_free)(void*); void (*x509_free)(void*); const char* (*verify_str)(long);
    void* (*server_method)(void); int (*use_cert)(void*, void*); int (*use_key)(void*, void*); int (*check_key)(const void*); int (*accept)(void*); void* (*own_cert)(const void*); void* (*own_key)(const void*);
    int (*add_client_ca)(void*, void*); int (*session_context)(void*, const unsigned char*, unsigned int); void (*ctx_verify)(void*, int, void*);
    void* (*peer)(const void*); void* (*sent)(const void*); int (*sk_num)(const void*); void* (*sk_value)(const void*, int); int (*x509_der)(const void*, unsigned char**);
    void* (*pem_key)(void*, void*, int (*)(char*, int, int, void*), void*); void (*key_free)(void*);
    int (*offer)(void*, const unsigned char*, unsigned int); void (*chosen)(const void*, const unsigned char**, unsigned int*);
    void (*ctx_alpn)(void*, int (*)(void*, const unsigned char**, unsigned char*, const unsigned char*, unsigned int, void*), void*); int (*set_data)(void*, int, void*); void* (*get_data)(const void*, int);
} dg_tls_api;
static dg_tls_api dg_tlsa;
static void* dg_tls_open(const char* const* names) {
    for (; *names; names++) { void* h = dlopen(*names, RTLD_NOW | RTLD_LOCAL); if (h) return h; }
    return NULL;
}
static bool dg_tls_resolve(void) {
    static const char* const ssl_names[] = { "libssl.so.3", "libssl.so.1.1", "libssl.so", NULL };
    static const char* const cr_names[] = { "libcrypto.so.3", "libcrypto.so.1.1", "libcrypto.so", NULL };
    void* s = dg_tls_open(ssl_names);
    void* c = dg_tls_open(cr_names);
    if (!s || !c) return false;
    dg_tls_api* a = &dg_tlsa;
#define DG_SYM(h, f, name) if (!(*(void**)&a->f = dlsym(h, name))) return false
    DG_SYM(s, client_method, "TLS_client_method"); DG_SYM(s, ctx_new, "SSL_CTX_new"); DG_SYM(s, ctx_free, "SSL_CTX_free");
    DG_SYM(s, ctx_ctrl, "SSL_CTX_ctrl"); DG_SYM(s, ctx_default_paths, "SSL_CTX_set_default_verify_paths");
    DG_SYM(s, ctx_store, "SSL_CTX_get_cert_store"); DG_SYM(s, ssl_new, "SSL_new"); DG_SYM(s, ssl_free, "SSL_free");
    DG_SYM(s, set_fd, "SSL_set_fd"); DG_SYM(s, ssl_ctrl, "SSL_ctrl"); DG_SYM(s, set1_host, "SSL_set1_host"); DG_SYM(s, get0_param, "SSL_get0_param"); DG_SYM(c, set1_ip, "X509_VERIFY_PARAM_set1_ip_asc");
    DG_SYM(s, set_verify, "SSL_set_verify"); DG_SYM(s, connect, "SSL_connect"); DG_SYM(s, read, "SSL_read");
    DG_SYM(s, write, "SSL_write"); DG_SYM(s, shutdown, "SSL_shutdown"); DG_SYM(s, get_error, "SSL_get_error");
    DG_SYM(s, verify_result, "SSL_get_verify_result");
    DG_SYM(s, server_method, "TLS_server_method"); DG_SYM(s, use_cert, "SSL_CTX_use_certificate"); DG_SYM(s, use_key, "SSL_CTX_use_PrivateKey");
    DG_SYM(s, check_key, "SSL_CTX_check_private_key"); DG_SYM(s, own_cert, "SSL_CTX_get0_certificate"); DG_SYM(s, own_key, "SSL_CTX_get0_privatekey"); DG_SYM(s, accept, "SSL_accept");
    DG_SYM(s, add_client_ca, "SSL_CTX_add_client_CA"); DG_SYM(s, session_context, "SSL_CTX_set_session_id_context"); DG_SYM(s, ctx_verify, "SSL_CTX_set_verify");
    if (!(*(void**)&a->peer = dlsym(s, "SSL_get1_peer_certificate"))) DG_SYM(s, peer, "SSL_get_peer_certificate");
    DG_SYM(s, ctx_alpn, "SSL_CTX_set_alpn_select_cb"); DG_SYM(s, offer, "SSL_set_alpn_protos"); DG_SYM(s, chosen, "SSL_get0_alpn_selected"); DG_SYM(s, set_data, "SSL_set_ex_data"); DG_SYM(s, get_data, "SSL_get_ex_data");
    DG_SYM(c, x509_der, "i2d_X509"); DG_SYM(s, sent, "SSL_get_peer_cert_chain"); DG_SYM(c, sk_num, "OPENSSL_sk_num"); DG_SYM(c, sk_value, "OPENSSL_sk_value");
    DG_SYM(c, pem_key, "PEM_read_bio_PrivateKey"); DG_SYM(c, key_free, "EVP_PKEY_free");
    DG_SYM(c, err_get, "ERR_get_error"); DG_SYM(c, err_str, "ERR_error_string_n"); DG_SYM(c, err_clear, "ERR_clear_error");
    DG_SYM(c, bio_mem, "BIO_new_mem_buf"); DG_SYM(c, bio_free, "BIO_free"); DG_SYM(c, pem_x509, "PEM_read_bio_X509");
    DG_SYM(c, store_add_crl, "X509_STORE_add_crl"); DG_SYM(c, store_flags, "X509_STORE_set_flags"); DG_SYM(c, pem_crl, "PEM_read_bio_X509_CRL"); DG_SYM(c, crl_free, "X509_CRL_free");
    DG_SYM(c, store_add, "X509_STORE_add_cert"); DG_SYM(c, x509_free, "X509_free"); DG_SYM(c, verify_str, "X509_verify_cert_error_string");
#undef DG_SYM
    return true;
}
static int dg_tls_loaded;
static dg_mutex dg_tls_mx = DG_MUTEX_INIT;
static bool dg_tls_load(void) {
    int was = __atomic_load_n(&dg_tls_loaded, __ATOMIC_ACQUIRE);
    if (was) return was > 0;
    dg_lock(&dg_tls_mx);
    if (!dg_tls_loaded) __atomic_store_n(&dg_tls_loaded, dg_tls_resolve() ? 1 : -1, __ATOMIC_RELEASE);
    was = dg_tls_loaded;
    dg_unlock(&dg_tls_mx);
    return was > 0;
}
static const char* dg_tls_missing(void) { return dg_tls_load() ? NULL : "không nạp được OpenSSL (cần libssl/libcrypto 1.1+)"; }
static void dg_tls_drop(dg_tls* t) {
    if (t->ssl) dg_tlsa.ssl_free(t->ssl);
    if (t->ctx) dg_tlsa.ctx_free(t->ctx);
}
static void dg_tls_cfg_drop(void** ctx) { dg_tlsa.ctx_free(*ctx); }
/* OpenSSL's verdict for a failed call -> 10/11 (retry when the socket is ready), 3 (end of stream), 6 (error) */
static int64_t dg_tls_status(dg_tls* t, int rc, dg_str* msg) {
    int e = dg_tlsa.get_error(t->ssl, rc);
    if (e == 2) return 10;
    if (e == 3) return 11;
    if (e == 6) return 13; /* ZERO_RETURN: close_notify */
    unsigned long q = dg_tlsa.err_get();
    if ((e == 5 && q == 0 && rc == 0) || (e == 1 && (q & 0xFFF) == 294 /* UNEXPECTED_EOF_WHILE_READING */)) return 3;
    char b[320], d[200];
    d[0] = 0;
    if (q) dg_tlsa.err_str(q, d, sizeof d);
    else snprintf(d, sizeof d, "mã %d, errno %d", e, errno);
    long v = dg_tlsa.verify_result(t->ssl);
    if (v) snprintf(b, sizeof b, "%s (%s)", d, dg_tlsa.verify_str(v));
    else snprintf(b, sizeof b, "%s", d);
    return dg_tls_msg(msg, b);
}
static bool dg_tls_trust(void* ctx, dg_str ca, bool announce) {
    void* bio = dg_tlsa.bio_mem(ca.ptr, (int)ca.len);
    int count = 0;
    void* x;
    while (bio && (x = dg_tlsa.pem_x509(bio, NULL, NULL, NULL)) != NULL) {
        if (dg_tlsa.store_add(dg_tlsa.ctx_store(ctx), x) == 1 && (!announce || dg_tlsa.add_client_ca(ctx, x) == 1)) count++;
        dg_tlsa.x509_free(x);
    }
    if (bio) dg_tlsa.bio_free(bio);
    dg_tlsa.err_clear(); /* the loop ends on the "no start line" error at the end of the PEM text */
    return count > 0;
}
static bool dg_tls_deny(void* ctx, dg_str crls) {
    enum { NO_MORE_PEM = 108, CHECK_WHOLE_CHAIN = 0x4 | 0x8 };
    void* store = dg_tlsa.ctx_store(ctx);
    void* bio = dg_tlsa.bio_mem(crls.ptr, (int)crls.len);
    int count = 0;
    bool ok = bio != NULL;
    void* x;
    dg_tlsa.err_clear();
    while (ok && (x = dg_tlsa.pem_crl(bio, NULL, NULL, NULL)) != NULL) {
        ok = dg_tlsa.store_add_crl(store, x) == 1;
        dg_tlsa.crl_free(x);
        count++;
    }
    ok = ok && count > 0 && (dg_tlsa.err_get() & 0xFFF) == NO_MORE_PEM && dg_tlsa.store_flags(store, CHECK_WHOLE_CHAIN) == 1;
    if (bio) dg_tlsa.bio_free(bio);
    dg_tlsa.err_clear();
    return ok;
}
static const char* dg_tls_client(dg_tls* t, const char* nm, dg_str ca, int64_t use_ca, dg_str crls, void* own, bool web) {
    dg_tlsa.err_clear();
    t->ctx = dg_tlsa.ctx_new(dg_tlsa.client_method());
    if (!t->ctx) { return "SSL_CTX_new thất bại"; }
    dg_tlsa.ctx_ctrl(t->ctx, 123, 0x0303, NULL); /* SSL_CTRL_SET_MIN_PROTO_VERSION: TLS 1.2 */
    dg_tlsa.ctx_ctrl(t->ctx, 33, 3, NULL);       /* SSL_CTRL_MODE: partial writes, moving write buffer */
    if (use_ca) {
        if (!dg_tls_trust(t->ctx, ca, false)) return "không đọc được chứng chỉ CA (PEM)";
    } else if (dg_tlsa.ctx_default_paths(t->ctx) != 1) {
        return "không nạp được kho chứng chỉ gốc của hệ thống";
    }
    if (crls.len > 0 && !dg_tls_deny(t->ctx, crls)) return "không đọc được danh sách thu hồi (PEM, X509 CRL)";
    if (own) {
        void* chain = NULL;
        dg_tlsa.ctx_ctrl(own, 82, 0, &chain); /* SSL_CTRL_GET_EXTRA_CHAIN_CERTS */
        if (dg_tlsa.use_cert(t->ctx, dg_tlsa.own_cert(own)) != 1 || dg_tlsa.use_key(t->ctx, dg_tlsa.own_key(own)) != 1 ||
            (chain && dg_tlsa.ctx_ctrl(t->ctx, 88, 1, chain) != 1)) /* SSL_CTRL_CHAIN, set1: takes its own references */
            return "không dùng được chứng chỉ máy khách";
    }
    t->ssl = dg_tlsa.ssl_new(t->ctx);
    if (!t->ssl) { return "SSL_new thất bại"; }
    dg_tlsa.set_verify(t->ssl, 1, NULL); /* SSL_VERIFY_PEER */
    unsigned char ip[16];
    bool named = inet_pton(AF_INET, nm, ip) != 1 && inet_pton(AF_INET6, nm, ip) != 1;
    if ((named ? dg_tlsa.set1_host(t->ssl, nm) : dg_tlsa.set1_ip(dg_tlsa.get0_param(t->ssl), nm)) != 1) return "tên máy chủ TLS không hợp lệ";
    if (named) dg_tlsa.ssl_ctrl(t->ssl, 55, 0, (void*)nm); /* SSL_CTRL_SET_TLSEXT_HOSTNAME: SNI */
    if (web && dg_tlsa.offer(t->ssl, (const unsigned char*)"\x02h2\x08http/1.1", 12) != 0) return "không đặt được ALPN";
    if (dg_tlsa.set_fd(t->ssl, (int)t->fd) != 1) { return "SSL_set_fd thất bại"; }
    return NULL;
}
static int dg_tls_no_password(char* b, int n, int w, void* u) { (void)b; (void)n; (void)w; (void)u; return 0; }
enum { DG_ALPN_PICKED = 0, DG_ALPN_IGNORED = 3 };
static int dg_tls_pick(void* ssl, const unsigned char** out, unsigned char* out_len, const unsigned char* in, unsigned int n, void* u) {
    (void)u;
    static const char* const known[] = { "h2", "http/1.1" };
    for (int k = 0; k < 2 && dg_tlsa.get_data(ssl, 0); k++) {
        size_t len = strlen(known[k]);
        for (unsigned int at = 0; at < n && in[at] < n - at; at += in[at] + 1u) {
            if (in[at] != len || memcmp(in + at + 1, known[k], len) != 0) continue;
            *out = (const unsigned char*)known[k];
            *out_len = (unsigned char)len;
            return DG_ALPN_PICKED;
        }
    }
    return DG_ALPN_IGNORED;
}
static void* dg_tls_server_new(void) {
    dg_tlsa.err_clear();
    void* ctx = dg_tlsa.ctx_new(dg_tlsa.server_method());
    if (!ctx) return NULL;
    dg_tlsa.ctx_ctrl(ctx, 123, 0x0303, NULL); /* SSL_CTRL_SET_MIN_PROTO_VERSION: TLS 1.2 */
    dg_tlsa.ctx_ctrl(ctx, 33, 3, NULL);       /* SSL_CTRL_MODE: partial writes, moving write buffer */
    dg_tlsa.ctx_alpn(ctx, dg_tls_pick, NULL);
    return ctx;
}
static const char* dg_tls_require(void* ctx, dg_str clients) {
    if (!dg_tls_trust(ctx, clients, true)) return "không đọc được chứng chỉ CA của máy khách (PEM)";
    if (dg_tlsa.session_context(ctx, (const unsigned char*)"dg", 2) != 1) return "không tạo được phiên TLS";
    dg_tlsa.ctx_verify(ctx, 3, NULL); /* SSL_VERIFY_PEER | SSL_VERIFY_FAIL_IF_NO_PEER_CERT */
    return NULL;
}
static const char* dg_tls_renew(void** slot, dg_str clients, dg_str crls) {
    void* old = *slot;
    void* ctx = dg_tls_server_new();
    if (!ctx) return "SSL_CTX_new thất bại";
    void* chain = NULL;
    const char* why = NULL;
    dg_tlsa.ctx_ctrl(old, 82, 0, &chain); /* SSL_CTRL_GET_EXTRA_CHAIN_CERTS */
    if (dg_tlsa.use_cert(ctx, dg_tlsa.own_cert(old)) != 1 || dg_tlsa.use_key(ctx, dg_tlsa.own_key(old)) != 1 ||
        (chain && dg_tlsa.ctx_ctrl(ctx, 88, 1, chain) != 1)) /* SSL_CTRL_CHAIN, set1: takes its own references */
        why = "không dùng lại được chứng chỉ máy chủ";
    if (!why) why = dg_tls_require(ctx, clients);
    if (!why && !dg_tls_deny(ctx, crls)) why = "không đọc được danh sách thu hồi (PEM, X509 CRL)";
    dg_tlsa.err_clear();
    dg_tlsa.ctx_free(why ? ctx : old);
    if (!why) *slot = ctx;
    return why;
}
static const char* dg_tls_server_ctx(dg_str cert, dg_str key, dg_str clients, void** out) {
    void* ctx = dg_tls_server_new();
    if (!ctx) return "SSL_CTX_new thất bại";
    void* bio = dg_tlsa.bio_mem(cert.ptr, (int)cert.len);
    int count = 0;
    bool ok = true;
    void* x;
    while (bio && ok && (x = dg_tlsa.pem_x509(bio, NULL, NULL, NULL)) != NULL) {
        if (count++ == 0) {
            ok = dg_tlsa.use_cert(ctx, x) == 1;
            dg_tlsa.x509_free(x);
        } else if (dg_tlsa.ctx_ctrl(ctx, 14, 0, x) != 1) { /* SSL_CTRL_EXTRA_CHAIN_CERT takes ownership */
            ok = false;
            dg_tlsa.x509_free(x);
        }
    }
    if (bio) dg_tlsa.bio_free(bio);
    const char* why = count == 0 || !ok ? "không đọc được chứng chỉ máy chủ (PEM)" : NULL;
    if (!why) {
        bio = dg_tlsa.bio_mem(key.ptr, (int)key.len);
        void* k = bio ? dg_tlsa.pem_key(bio, NULL, dg_tls_no_password, NULL) : NULL;
        if (bio) dg_tlsa.bio_free(bio);
        if (!k) why = "không đọc được khóa riêng (PEM, không mật khẩu)";
        else {
            if (dg_tlsa.use_key(ctx, k) != 1 || dg_tlsa.check_key(ctx) != 1) why = "khóa riêng không khớp chứng chỉ";
            dg_tlsa.key_free(k);
        }
    }
    if (!why && clients.len > 0) why = dg_tls_require(ctx, clients);
    dg_tlsa.err_clear();
    if (why) dg_tlsa.ctx_free(ctx);
    else *out = ctx;
    return why;
}
static bool dg_tls_server(dg_tls* t, void* ctx, bool web) {
    dg_tlsa.err_clear();
    t->ssl = dg_tlsa.ssl_new(ctx);
    return t->ssl && (!web || dg_tlsa.set_data(t->ssl, 0, t) == 1) && dg_tlsa.set_fd(t->ssl, (int)t->fd) == 1;
}
static int dg_tls_step(dg_tls* t) {
    dg_tlsa.err_clear();
    return t->server ? dg_tlsa.accept(t->ssl) : dg_tlsa.connect(t->ssl);
}
static int dg_tls_recv_some(dg_tls* t, void* p, int n) { dg_tlsa.err_clear(); return dg_tlsa.read(t->ssl, p, n); }
static int dg_tls_send_some(dg_tls* t, const void* p, int n) { dg_tlsa.err_clear(); return dg_tlsa.write(t->ssl, p, n); }
static void dg_tls_bye(dg_tls* t) { dg_tlsa.err_clear(); dg_tlsa.shutdown(t->ssl); }
static bool dg_tls_chose_http2(dg_tls* t) {
    const unsigned char* name = NULL;
    unsigned int n = 0;
    dg_tlsa.chosen(t->ssl, &name, &n);
    return n == 2 && memcmp(name, "h2", 2) == 0;
}
static void dg_tls_der_of(const void* x, void* out) {
    int n = x ? dg_tlsa.x509_der(x, NULL) : 0;
    unsigned char* der = n > 0 ? (unsigned char*)malloc((size_t)n) : NULL;
    unsigned char* end = der;
    if (n > 0 && !der) dg_panic_oom();
    if (der) dg_u8s_set(out, (const char*)der, dg_tlsa.x509_der(x, &end));
    free(der);
}
static void dg_tls_peer_der(dg_tls* t, void* out) {
    void* x = dg_tlsa.peer(t->ssl);
    dg_tls_der_of(x, out);
    if (x) dg_tlsa.x509_free(x);
}
static void dg_tls_sent_der(dg_tls* t, int64_t which, void* out) {
    void* all = dg_tlsa.sent(t->ssl);
    if (all && which < dg_tlsa.sk_num(all)) dg_tls_der_of(dg_tlsa.sk_value(all, (int)which), out);
}
#endif
static DG_EXEC_OWN dg_tls** dg_tls_tab;
static DG_EXEC_OWN int64_t dg_tls_captab;
static DG_EXEC_OWN void** dg_tls_cfgs;
static DG_EXEC_OWN int64_t dg_tls_ncfg;
static void dg_tls_free(dg_tls* t) {
    dg_tls_drop(t);
    free(t->pl);
    free(t);
}
static dg_tls* dg_tls_entry(int64_t handle) {
    int64_t at = DG_SLOT(handle & 0xffffffff);
    dg_tls* t = at < dg_tls_captab ? dg_tls_tab[at] : NULL;
    return t && t->handle == handle ? t : NULL;
}
static int64_t dg_tls_cfg(int64_t id) {
    dg_exec_only();
    int64_t home = id >> 32, at = id & 0xffffffff;
    if (id < 0 || home == 0) return -1;
    if (home != (dg_x.id & 0x7fffffff)) dg_panic_cstr("cấu hình TLS này thuộc một thread khác: gọi `net.tls_config` trên thread dùng nó");
    return at < dg_tls_ncfg ? at : -1;
}
static int64_t dg_tls_cfg_id(int64_t at) { dg_tls_leave = dg_tls_end; return (dg_x.id & 0x7fffffff) << 32 | at; }
static dg_tls* dg_tls_find(int64_t handle) { return dg_net_os(handle) < 0 ? NULL : dg_tls_entry(handle); }
static void dg_tls_add(dg_tls* t) {
    int64_t at = DG_SLOT(t->fd);
    if (at >= dg_tls_captab) {
        int64_t cap = dg_tls_captab ? dg_tls_captab : 64;
        while (cap <= at) cap *= 2;
        dg_tls_tab = (dg_tls**)realloc(dg_tls_tab, (size_t)cap * sizeof *dg_tls_tab);
        if (!dg_tls_tab) dg_panic_oom();
        memset(dg_tls_tab + dg_tls_captab, 0, (size_t)(cap - dg_tls_captab) * sizeof *dg_tls_tab);
        dg_tls_captab = cap;
    }
    if (dg_tls_tab[at]) dg_tls_free(dg_tls_tab[at]);
    dg_tls_tab[at] = t;
    dg_tls_leave = dg_tls_end;
}
static int64_t dg_tls_start(int64_t fd, dg_str name, dg_str ca, int64_t use_ca, dg_str crls, int64_t own, int64_t web, dg_str* msg) {
    if (own != -1 && (own = dg_tls_cfg(own)) < 0) return dg_tls_msg(msg, "cấu hình TLS không hợp lệ");
    if (dg_net_os(fd) < 0 || dg_tls_find(fd)) return dg_tls_msg(msg, "kết nối này không hợp lệ hoặc đã dùng TLS");
    if (dg_tls_missing()) return dg_tls_msg(msg, dg_tls_missing());
    if (name.len == 0 || name.len > 253 || memchr(name.ptr, 0, (size_t)name.len)) return dg_tls_msg(msg, "tên máy chủ TLS không hợp lệ");
    if (use_ca && (ca.len <= 0 || ca.len > 0x7fffffff)) return dg_tls_msg(msg, "không đọc được chứng chỉ CA (PEM)");
    if (crls.len > 0x7fffffff) return dg_tls_msg(msg, "không đọc được danh sách thu hồi (PEM, X509 CRL)");
    char nm[254];
    memcpy(nm, name.ptr, (size_t)name.len);
    nm[name.len] = 0;
    signal(SIGPIPE, SIG_IGN); /* SSL_write on a closed peer must fail with an error, not kill the process */
    dg_tls* t = (dg_tls*)calloc(1, sizeof *t);
    if (!t) dg_panic_oom();
    t->fd = dg_net_os(fd);
    t->handle = fd;
    t->hs = 1;
    const char* why = dg_tls_client(t, nm, ca, use_ca, crls, own < 0 ? NULL : dg_tls_cfgs[own], web != 0);
    if (why) { dg_tls_free(t); return dg_tls_msg(msg, why); }
    dg_tls_add(t);
    return 0;
}
static int64_t dg_tls_config(dg_str cert, dg_str key, dg_str clients, int64_t* id, dg_str* msg) {
    dg_exec_only();
    if (dg_tls_missing()) return dg_tls_msg(msg, dg_tls_missing());
    if (cert.len <= 0 || cert.len > 0x7fffffff) return dg_tls_msg(msg, "không đọc được chứng chỉ máy chủ (PEM)");
    if (key.len <= 0 || key.len > 0x7fffffff) return dg_tls_msg(msg, "không đọc được khóa riêng (PEM, không mật khẩu)");
    if (clients.len > 0x7fffffff) return dg_tls_msg(msg, "không đọc được chứng chỉ CA của máy khách (PEM)");
    signal(SIGPIPE, SIG_IGN);
    void* ctx = NULL;
    const char* why = dg_tls_server_ctx(cert, key, clients, &ctx);
    if (why) return dg_tls_msg(msg, why);
    dg_tls_cfgs = (void**)realloc(dg_tls_cfgs, (size_t)(dg_tls_ncfg + 1) * sizeof *dg_tls_cfgs);
    if (!dg_tls_cfgs) dg_panic_oom();
    dg_tls_cfgs[dg_tls_ncfg] = ctx;
    *id = dg_tls_cfg_id(dg_tls_ncfg++);
    return 0;
}
static int64_t dg_tls_revoke(int64_t id, dg_str clients, dg_str crls, dg_str* msg) {
    if ((id = dg_tls_cfg(id)) < 0) return dg_tls_msg(msg, "cấu hình TLS không hợp lệ");
    if (crls.len <= 0 || crls.len > 0x7fffffff) return dg_tls_msg(msg, "không đọc được danh sách thu hồi (PEM, X509 CRL)");
    const char* why = dg_tls_renew(&dg_tls_cfgs[id], clients, crls);
    return why ? dg_tls_msg(msg, why) : 0;
}
static int64_t dg_tls_accept(int64_t fd, int64_t id, int64_t web, dg_str* msg) {
    if ((id = dg_tls_cfg(id)) < 0) return dg_tls_msg(msg, "cấu hình TLS không hợp lệ");
    if (dg_net_os(fd) < 0 || dg_tls_find(fd)) return dg_tls_msg(msg, "kết nối này không hợp lệ hoặc đã dùng TLS");
    dg_tls* t = (dg_tls*)calloc(1, sizeof *t);
    if (!t) dg_panic_oom();
    t->fd = dg_net_os(fd);
    t->handle = fd;
    t->hs = t->server = 1;
    if (!dg_tls_server(t, dg_tls_cfgs[id], web != 0)) { dg_tls_free(t); return dg_tls_msg(msg, "không tạo được phiên TLS"); }
    dg_tls_add(t);
    return 0;
}
static int64_t dg_tls_handshake(int64_t fd, dg_str* msg) {
    dg_tls* t = dg_tls_find(fd);
    if (!t) return dg_tls_msg(msg, "luồng TLS chưa khởi tạo");
    if (!t->hs) return 0;
    int rc = dg_tls_step(t);
    if (rc == 1) { t->hs = 0; return 0; }
    int64_t r = dg_tls_status(t, rc, msg);
    return r == 3 || r == 13 ? dg_tls_msg(msg, "bên kia đóng kết nối trong lúc bắt tay TLS") : r;
}
static int64_t dg_tls_take(int64_t fd, int64_t max, dg_str* out, void* bytes, dg_str* msg) {
    dg_tls* t = dg_tls_find(fd);
    if (!t) return dg_tls_msg(msg, "luồng TLS đã đóng");
    if (max < 1) max = 1;
    if (max > 65536) max = 65536;
    for (;;) {
        if (t->hs) {
            int64_t r = dg_tls_handshake(fd, msg);
            if (r) return r;
        }
        size_t avail = t->pl_len - t->pl_off;
        if (avail > 0 || t->eof) {
            size_t n = avail < (size_t)max ? avail : (size_t)max, k = n;
            const unsigned char* p = t->pl + t->pl_off;
            for (size_t j = 1; !bytes && j <= 3 && j <= n; j++) { /* whole characters only (see dg_net_read) */
                unsigned char b = p[n - j];
                if ((b & 0xC0) == 0x80) continue;
                size_t need = b >= 0xF0 ? 4 : b >= 0xE0 ? 3 : b >= 0xC0 ? 2 : 1;
                if (need > j) k = n - j;
                break;
            }
            if (k == 0 && n > 0) {
                k = dg_utf8_first(p[0]);
                if (k > avail && !t->eof) goto more;
                if (k > avail) k = avail;
            }
            if (bytes) dg_u8s_set(bytes, (const char*)p, (int64_t)k);
            else {
                dg_sb sb = { NULL, 0, 0 };
                dg_sb_lit(&sb, (const char*)p, (int64_t)k);
                dg_set_owned_str(out, dg_proc_text(&sb));
            }
            t->pl_off += k;
            if (t->pl_off == t->pl_len) t->pl_off = t->pl_len = 0;
            return 0;
        }
    more:
        if (t->pl_cap - t->pl_len < (size_t)max) {
            t->pl_cap = t->pl_len + (size_t)max;
            t->pl = (unsigned char*)realloc(t->pl, t->pl_cap);
            if (!t->pl) dg_panic_oom();
        }
        int n = dg_tls_recv_some(t, t->pl + t->pl_len, (int)max);
        if (n > 0) { t->pl_len += (size_t)n; continue; }
        int64_t r = dg_tls_status(t, n, msg);
        if (r == 13) { t->eof = 1; continue; }
        return r == 3 ? dg_tls_msg(msg, "kết nối TLS bị cắt trước khi bên kia báo hết dữ liệu") : r;
    }
}
static int64_t dg_tls_put(int64_t fd, const char* data, int64_t len, int64_t off, int64_t* n, dg_str* msg) {
    if (off < 0 || off > len) return dg_tls_msg(msg, "độ lệch ghi ngoài bộ đệm");
    dg_tls* t = dg_tls_find(fd);
    if (!t) return dg_tls_msg(msg, "luồng TLS đã đóng");
    if (t->hs) {
        int64_t r = dg_tls_handshake(fd, msg);
        if (r) return r;
    }
    int64_t chunk = len - off;
    if (chunk > 16384) chunk = 16384; /* one record; a retry after 10/11 passes the same length, as SSL_write requires */
    if (chunk == 0) { *n = 0; return 0; }
    int rc = dg_tls_send_some(t, data + off, (int)chunk);
    if (rc > 0) { *n = rc; return 0; }
    int64_t r = dg_tls_status(t, rc, msg);
    return r == 3 ? dg_tls_msg(msg, "kết nối TLS đã đóng") : r;
}
static int64_t dg_tls_flush(int64_t fd, dg_str* msg) {
    if (!dg_tls_find(fd)) return dg_tls_msg(msg, "luồng TLS đã đóng");
    return 0; /* OpenSSL keeps no queue of its own beyond the retried SSL_write */
}
static void dg_tls_close(int64_t fd) {
    dg_exec_only();
    dg_tls* t = dg_tls_entry(fd);
    if (t) {
        if (!t->hs && dg_net_os(fd) >= 0) dg_tls_bye(t); /* best-effort close_notify, never blocks */
        dg_tls_tab[t->fd] = NULL;
        dg_tls_free(t);
    }
    dg_net_close(fd);
}
#else
/* SCH_CREDENTIALS (Windows 10 1809+, selects TLS 1.3) is hidden behind an NTDDI check in mingw's schannel.h: own copies */
typedef struct { DWORD cAlpnIds; void* rgstrAlpnIds; DWORD grbitDisabledProtocols; DWORD cDisabledCrypto; void* pDisabledCrypto; DWORD dwFlags; } dg_tls_params;
typedef struct { DWORD dwVersion; DWORD dwCredFormat; DWORD cCreds; PCCERT_CONTEXT* paCred; HCERTSTORE hRootStore; DWORD cMappers; void** aphMappers; DWORD dwSessionLifespan; DWORD dwFlags; DWORD cTlsParameters; dg_tls_params* pTlsParameters; } dg_sch_credentials;
#ifndef SECBUFFER_APPLICATION_PROTOCOLS
#define SECBUFFER_APPLICATION_PROTOCOLS 18
#endif
#ifndef SP_PROT_TLS1_3_CLIENT
#define SP_PROT_TLS1_3_CLIENT 0x00002000
#endif
#ifndef SCH_USE_STRONG_CRYPTO
#define SCH_USE_STRONG_CRYPTO 0x00400000
#endif
typedef struct {
    int64_t fd, handle;
    CredHandle cred;
    CtxtHandle ctx;
    int has_cred, has_ctx;
    int hs, first, verified, eof, need_in, cred_retry, server, web;
    int64_t cfg;
    WCHAR* name;
    HCERTSTORE ca; /* NULL = the OS trust store */
    HCERTSTORE crls;
    SecPkgContext_StreamSizes sz;
    unsigned char *in, *out, *pl; /* ciphertext received / ciphertext to send / plaintext not yet read */
    size_t in_len, in_cap, out_len, out_off, out_cap, pl_len, pl_off, pl_cap;
} dg_tls;
typedef struct { CredHandle in, out; HCERTSTORE clients, crls; } dg_tls_identity;
static DG_EXEC_OWN dg_tls_identity* dg_tls_cfgs;
static DG_EXEC_OWN int64_t dg_tls_ncfg;
static DG_EXEC_OWN dg_tls** dg_tls_tab;
static DG_EXEC_OWN int64_t dg_tls_captab;
/* secur32 / crypt32 are loaded on the first TLS use (LoadLibraryEx from System32 only), not linked: the C
   program has no dead-code elimination, so a link-time dependency would burden every `std.net` program. The
   header prototypes stay; each call below goes through a pointer of the same name prefixed `dg_f_`. */
#define DG_TLS_FNS(X)     X(secur32, AcquireCredentialsHandleW) X(secur32, FreeCredentialsHandle) X(secur32, InitializeSecurityContextW)     X(secur32, DeleteSecurityContext) X(secur32, EncryptMessage) X(secur32, DecryptMessage)     X(secur32, QueryContextAttributesW) X(secur32, ApplyControlToken) X(secur32, FreeContextBuffer)     X(crypt32, CertOpenStore) X(crypt32, CertCloseStore) X(crypt32, CertAddEncodedCertificateToStore)     X(crypt32, CertCreateCertificateChainEngine) X(crypt32, CertFreeCertificateChainEngine)     X(crypt32, CertGetCertificateChain) X(crypt32, CertFreeCertificateChain)     X(crypt32, CertVerifyCertificateChainPolicy) X(crypt32, CertFreeCertificateContext) X(crypt32, CryptStringToBinaryA) X(secur32, AcceptSecurityContext) X(crypt32, CertSetCertificateContextProperty) X(crypt32, CryptFindCertificateKeyProvInfo) X(crypt32, CertAddCertificateContextToStore) X(crypt32, CertEnumCertificatesInStore) X(crypt32, CertDeleteCertificateFromStore) X(crypt32, CertAddEncodedCRLToStore) X(crypt32, CertFreeCRLContext) X(crypt32, CertFindCRLInStore) X(crypt32, CertVerifyCRLTimeValidity) X(crypt32, CertFindCertificateInCRL)
#define DG_TLS_DECL(lib, name) static void* dg_f_##name;
DG_TLS_FNS(DG_TLS_DECL)
#define AcquireCredentialsHandleW ((SECURITY_STATUS(SEC_ENTRY*)(SEC_WCHAR*, SEC_WCHAR*, unsigned long, void*, void*, SEC_GET_KEY_FN, void*, PCredHandle, PTimeStamp))dg_f_AcquireCredentialsHandleW)
#define FreeCredentialsHandle ((SECURITY_STATUS(SEC_ENTRY*)(PCredHandle))dg_f_FreeCredentialsHandle)
#define InitializeSecurityContextW ((SECURITY_STATUS(SEC_ENTRY*)(PCredHandle, PCtxtHandle, SEC_WCHAR*, unsigned long, unsigned long, unsigned long, PSecBufferDesc, unsigned long, PCtxtHandle, PSecBufferDesc, unsigned long*, PTimeStamp))dg_f_InitializeSecurityContextW)
#define DeleteSecurityContext ((SECURITY_STATUS(SEC_ENTRY*)(PCtxtHandle))dg_f_DeleteSecurityContext)
#define EncryptMessage ((SECURITY_STATUS(SEC_ENTRY*)(PCtxtHandle, unsigned long, PSecBufferDesc, unsigned long))dg_f_EncryptMessage)
#define DecryptMessage ((SECURITY_STATUS(SEC_ENTRY*)(PCtxtHandle, PSecBufferDesc, unsigned long, unsigned long*))dg_f_DecryptMessage)
#define QueryContextAttributesW ((SECURITY_STATUS(SEC_ENTRY*)(PCtxtHandle, unsigned long, void*))dg_f_QueryContextAttributesW)
#define ApplyControlToken ((SECURITY_STATUS(SEC_ENTRY*)(PCtxtHandle, PSecBufferDesc))dg_f_ApplyControlToken)
#define FreeContextBuffer ((SECURITY_STATUS(SEC_ENTRY*)(void*))dg_f_FreeContextBuffer)
#define CertOpenStore ((HCERTSTORE(WINAPI*)(LPCSTR, DWORD, HCRYPTPROV_LEGACY, DWORD, const void*))dg_f_CertOpenStore)
#define CertCloseStore ((BOOL(WINAPI*)(HCERTSTORE, DWORD))dg_f_CertCloseStore)
#define CertAddEncodedCertificateToStore ((BOOL(WINAPI*)(HCERTSTORE, DWORD, const BYTE*, DWORD, DWORD, PCCERT_CONTEXT*))dg_f_CertAddEncodedCertificateToStore)
#define CertCreateCertificateChainEngine ((BOOL(WINAPI*)(PCERT_CHAIN_ENGINE_CONFIG, HCERTCHAINENGINE*))dg_f_CertCreateCertificateChainEngine)
#define CertFreeCertificateChainEngine ((void(WINAPI*)(HCERTCHAINENGINE))dg_f_CertFreeCertificateChainEngine)
#define CertGetCertificateChain ((BOOL(WINAPI*)(HCERTCHAINENGINE, PCCERT_CONTEXT, LPFILETIME, HCERTSTORE, PCERT_CHAIN_PARA, DWORD, LPVOID, PCCERT_CHAIN_CONTEXT*))dg_f_CertGetCertificateChain)
#define CertFreeCertificateChain ((void(WINAPI*)(PCCERT_CHAIN_CONTEXT))dg_f_CertFreeCertificateChain)
#define CertVerifyCertificateChainPolicy ((BOOL(WINAPI*)(LPCSTR, PCCERT_CHAIN_CONTEXT, PCERT_CHAIN_POLICY_PARA, PCERT_CHAIN_POLICY_STATUS))dg_f_CertVerifyCertificateChainPolicy)
#define CertFreeCertificateContext ((BOOL(WINAPI*)(PCCERT_CONTEXT))dg_f_CertFreeCertificateContext)
#define CryptStringToBinaryA ((BOOL(WINAPI*)(LPCSTR, DWORD, DWORD, BYTE*, DWORD*, DWORD*, DWORD*))dg_f_CryptStringToBinaryA)
#define AcceptSecurityContext ((SECURITY_STATUS(SEC_ENTRY*)(PCredHandle, PCtxtHandle, PSecBufferDesc, unsigned long, unsigned long, PCtxtHandle, PSecBufferDesc, unsigned long*, PTimeStamp))dg_f_AcceptSecurityContext)
#define CertSetCertificateContextProperty ((BOOL(WINAPI*)(PCCERT_CONTEXT, DWORD, DWORD, const void*))dg_f_CertSetCertificateContextProperty)
#define CryptFindCertificateKeyProvInfo ((BOOL(WINAPI*)(PCCERT_CONTEXT, DWORD, void*))dg_f_CryptFindCertificateKeyProvInfo)
#define CertAddCertificateContextToStore ((BOOL(WINAPI*)(HCERTSTORE, PCCERT_CONTEXT, DWORD, PCCERT_CONTEXT*))dg_f_CertAddCertificateContextToStore)
#define CertEnumCertificatesInStore ((PCCERT_CONTEXT(WINAPI*)(HCERTSTORE, PCCERT_CONTEXT))dg_f_CertEnumCertificatesInStore)
#define CertDeleteCertificateFromStore ((BOOL(WINAPI*)(PCCERT_CONTEXT))dg_f_CertDeleteCertificateFromStore)
#define CertAddEncodedCRLToStore ((BOOL(WINAPI*)(HCERTSTORE, DWORD, const BYTE*, DWORD, DWORD, PCCRL_CONTEXT*))dg_f_CertAddEncodedCRLToStore)
#define CertFreeCRLContext ((BOOL(WINAPI*)(PCCRL_CONTEXT))dg_f_CertFreeCRLContext)
#define CertFindCRLInStore ((PCCRL_CONTEXT(WINAPI*)(HCERTSTORE, DWORD, DWORD, DWORD, const void*, PCCRL_CONTEXT))dg_f_CertFindCRLInStore)
#define CertVerifyCRLTimeValidity ((LONG(WINAPI*)(LPFILETIME, PCRL_INFO))dg_f_CertVerifyCRLTimeValidity)
#define CertFindCertificateInCRL ((BOOL(WINAPI*)(PCCERT_CONTEXT, PCCRL_CONTEXT, DWORD, void*, PCRL_ENTRY*))dg_f_CertFindCertificateInCRL)
static bool dg_tls_resolve(void) {
    HMODULE secur32 = LoadLibraryExA("secur32.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    HMODULE crypt32 = LoadLibraryExA("crypt32.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!secur32 || !crypt32) return false;
#define DG_TLS_LOAD(lib, name) if (!(dg_f_##name = (void*)GetProcAddress(lib, #name))) return false;
    DG_TLS_FNS(DG_TLS_LOAD)
    return true;
}
static int dg_tls_loaded;
static dg_mutex dg_tls_mx = DG_MUTEX_INIT;
static bool dg_tls_load(void) {
    int was = __atomic_load_n(&dg_tls_loaded, __ATOMIC_ACQUIRE);
    if (was) return was > 0;
    dg_lock(&dg_tls_mx);
    if (!dg_tls_loaded) __atomic_store_n(&dg_tls_loaded, dg_tls_resolve() ? 1 : -1, __ATOMIC_RELEASE);
    was = dg_tls_loaded;
    dg_unlock(&dg_tls_mx);
    return was > 0;
}
#define DG_TLS_ERR_CAP 4096

static int64_t dg_tls_msg(dg_str* msg, const char* t) {
    dg_set_owned_str(msg, dg_str_copy_n(t, (int64_t)strlen(t)));
    return 6;
}
static int64_t dg_tls_err(dg_str* msg, const char* fmt, unsigned long code) {
    char b[200];
    snprintf(b, sizeof b, fmt, code);
    dg_set_owned_str(msg, dg_str_copy_n(b, (int64_t)strlen(b)));
    return 6;
}
static void dg_tls_grow(unsigned char** p, size_t* cap, size_t need) {
    if (*cap >= need) return;
    size_t c = *cap ? *cap : 4096;
    while (c < need) c *= 2;
    unsigned char* q = (unsigned char*)realloc(*p, c);
    if (!q) dg_panic_oom();
    *p = q;
    *cap = c;
}
/* 0 = got bytes, 10 = would block, 3 = peer closed, else a TCP error code */
static int64_t dg_tls_recv(dg_tls* t, dg_str* msg) {
    dg_tls_grow(&t->in, &t->in_cap, t->in_len + 16384);
    int n = recv((dg_sock)t->fd, (char*)t->in + t->in_len, 16384, 0);
    if (n > 0) { t->in_len += (size_t)n; t->need_in = 0; return 0; }
    if (n == 0) return 3;
    int e = dg_net_errno();
    return dg_net_again(e) ? 10 : dg_net_fail(e, msg);
}
/* sends the pending ciphertext: 0 all sent, 11 would block */
static int64_t dg_tls_flush_out(dg_tls* t, dg_str* msg) {
    while (t->out_off < t->out_len) {
        size_t left = t->out_len - t->out_off;
        int w = send((dg_sock)t->fd, (const char*)t->out + t->out_off, (int)(left > (1u << 20) ? (1u << 20) : left), 0);
        if (w < 0) {
            int e = dg_net_errno();
            return dg_net_again(e) ? 11 : dg_net_fail(e, msg);
        }
        t->out_off += (size_t)w;
    }
    t->out_off = t->out_len = 0;
    return 0;
}
static void dg_tls_queue(dg_tls* t, const void* p, size_t n) {
    dg_tls_grow(&t->out, &t->out_cap, t->out_len + n);
    memcpy(t->out + t->out_len, p, n);
    t->out_len += n;
}
static const char* dg_tls_status_text(unsigned long s) {
    switch (s) {
    case 0x80090331: return "không thương lượng được phiên bản/bộ mã TLS (cần TLS 1.2 trở lên)";
    case 0x80090325: return "chứng chỉ không được tin cậy";
    case 0x80090322: return "tên máy chủ không khớp chứng chỉ";
    case 0x80090308: return "dữ liệu TLS không hợp lệ";
    case 0x80090326: return "máy chủ gửi cảnh báo TLS nghiêm trọng";
    default: return "";
    }
}
static int64_t dg_tls_fail_sec(dg_str* msg, const char* what, SECURITY_STATUS s) {
    char b[240];
    snprintf(b, sizeof b, "%s thất bại (0x%08lX) %s", what, (unsigned long)s, dg_tls_status_text((unsigned long)s));
    dg_set_owned_str(msg, dg_str_copy_n(b, (int64_t)strlen(b)));
    return 6;
}
typedef enum { DG_CERT_FINE, DG_CERT_REVOKED, DG_CERT_UNKNOWN } dg_cert_state;
static dg_cert_state dg_tls_state(HCERTSTORE crls, PCCERT_CONTEXT cert, PCCERT_CONTEXT issuer) {
    dg_cert_state found = DG_CERT_UNKNOWN;
    PCCRL_CONTEXT crl = NULL;
    while ((crl = CertFindCRLInStore(crls, X509_ASN_ENCODING, CRL_FIND_ISSUED_BY_SIGNATURE_FLAG, CRL_FIND_ISSUED_BY, issuer, crl)) != NULL) {
        PCRL_ENTRY entry = NULL;
        if (CertVerifyCRLTimeValidity(NULL, crl->pCrlInfo) != 0 || !dg_crl_covers(cert->pbCertEncoded, cert->cbCertEncoded, crl->pbCrlEncoded, crl->cbCrlEncoded)) continue;
        if (!CertFindCertificateInCRL(cert, crl, 0, NULL, &entry)) continue;
        found = DG_CERT_FINE;
        if (entry) { CertFreeCRLContext(crl); return DG_CERT_REVOKED; }
    }
    return found;
}
static dg_cert_state dg_tls_chain_state(HCERTSTORE crls, PCCERT_CHAIN_CONTEXT chain) {
    if (chain->cChain == 0 || chain->rgpChain[0]->cElement == 0) return DG_CERT_UNKNOWN;
    PCERT_CHAIN_ELEMENT* link = chain->rgpChain[0]->rgpElement;
    DWORD n = chain->rgpChain[0]->cElement;
    for (DWORD i = 0; i == 0 || i + 1 < n; i++) {
        dg_cert_state s = dg_tls_state(crls, link[i]->pCertContext, link[i + 1 < n ? i + 1 : i]->pCertContext);
        if (s != DG_CERT_FINE) return s;
    }
    return DG_CERT_FINE;
}
static int64_t dg_tls_verify(dg_tls* t, dg_str* msg) {
    PCCERT_CONTEXT cert = NULL;
    if (QueryContextAttributesW(&t->ctx, SECPKG_ATTR_REMOTE_CERT_CONTEXT, &cert) != SEC_E_OK || !cert)
        return dg_tls_msg(msg, t->server ? "máy khách không gửi chứng chỉ" : "máy chủ không gửi chứng chỉ");
    HCERTCHAINENGINE eng = NULL; /* NULL = the current user's default engine (OS store) */
    int64_t rc = 6;
    PCCERT_CHAIN_CONTEXT chain = NULL;
    if (t->ca) {
        CERT_CHAIN_ENGINE_CONFIG cfg;
        memset(&cfg, 0, sizeof cfg);
        cfg.cbSize = sizeof cfg;
        cfg.hExclusiveRoot = t->ca;
        if (!CertCreateCertificateChainEngine(&cfg, &eng)) {
            rc = dg_tls_err(msg, "không tạo được bộ kiểm tra chuỗi chứng chỉ (%lu)", GetLastError());
            goto done;
        }
    }
    char* usage[] = { (char*)(t->server ? szOID_PKIX_KP_CLIENT_AUTH : szOID_PKIX_KP_SERVER_AUTH) };
    CERT_CHAIN_PARA cp;
    memset(&cp, 0, sizeof cp);
    cp.cbSize = sizeof cp;
    cp.RequestedUsage.dwType = USAGE_MATCH_TYPE_AND;
    cp.RequestedUsage.Usage.cUsageIdentifier = 1;
    cp.RequestedUsage.Usage.rgpszUsageIdentifier = usage;
    if (!CertGetCertificateChain(eng, cert, NULL, cert->hCertStore, &cp, CERT_CHAIN_CACHE_END_CERT | CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL, NULL, &chain)) {
        rc = dg_tls_err(msg, "không dựng được chuỗi chứng chỉ (%lu)", GetLastError());
        goto done;
    }
    SSL_EXTRA_CERT_CHAIN_POLICY_PARA sp;
    memset(&sp, 0, sizeof sp);
    sp.cbSize = sizeof sp;
    sp.dwAuthType = t->server ? AUTHTYPE_CLIENT : AUTHTYPE_SERVER;
    sp.pwszServerName = t->name;
    CERT_CHAIN_POLICY_PARA pp;
    memset(&pp, 0, sizeof pp);
    pp.cbSize = sizeof pp;
    pp.pvExtraPolicyPara = &sp;
    CERT_CHAIN_POLICY_STATUS ps;
    memset(&ps, 0, sizeof ps);
    ps.cbSize = sizeof ps;
    if (!CertVerifyCertificateChainPolicy(CERT_CHAIN_POLICY_SSL, chain, &pp, &ps)) {
        rc = dg_tls_err(msg, "không kiểm tra được chứng chỉ máy chủ (%lu)", GetLastError());
        goto done;
    }
    if (ps.dwError == 0) {
        HCERTSTORE crls = t->server ? dg_tls_cfgs[t->cfg].crls : t->crls;
        dg_cert_state state = crls ? dg_tls_chain_state(crls, chain) : DG_CERT_FINE;
        const char* gone = t->server ? "chứng chỉ máy khách đã bị thu hồi" : "chứng chỉ máy chủ đã bị thu hồi";
        const char* unlisted = t->server ? "không có danh sách thu hồi còn hạn của nơi cấp chứng chỉ máy khách" : "không có danh sách thu hồi còn hạn của nơi cấp chứng chỉ máy chủ";
        rc = state == DG_CERT_FINE ? 0 : dg_tls_msg(msg, state == DG_CERT_REVOKED ? gone : unlisted);
        goto done;
    }
    if (t->server) { rc = dg_tls_err(msg, "chứng chỉ máy khách không được chấp nhận (0x%08lX)", ps.dwError); goto done; }
    switch (ps.dwError) {
    case 0x800B010F: rc = dg_tls_err(msg, "tên máy chủ không khớp chứng chỉ (0x%08lX)", ps.dwError); break;
    case 0x800B0109: rc = dg_tls_err(msg, "chứng chỉ máy chủ không được tin cậy: CA lạ (0x%08lX)", ps.dwError); break;
    case 0x800B0101: rc = dg_tls_err(msg, "chứng chỉ máy chủ đã hết hạn (0x%08lX)", ps.dwError); break;
    case 0x800B0100: case 0x800B0004: rc = dg_tls_err(msg, "chứng chỉ máy chủ không dùng được cho TLS (0x%08lX)", ps.dwError); break;
    default: rc = dg_tls_err(msg, "chứng chỉ máy chủ không hợp lệ (0x%08lX)", ps.dwError); break;
    }
done:
    if (chain) CertFreeCertificateChain(chain);
    if (eng) CertFreeCertificateChainEngine(eng);
    CertFreeCertificateContext(cert);
    return rc;
}
#define DG_TLS_ISC_FLAGS (ISC_REQ_SEQUENCE_DETECT | ISC_REQ_REPLAY_DETECT | ISC_REQ_CONFIDENTIALITY | ISC_RET_EXTENDED_ERROR | ISC_REQ_ALLOCATE_MEMORY | ISC_REQ_STREAM | ISC_REQ_MANUAL_CRED_VALIDATION)
static SECURITY_STATUS dg_tls_step(dg_tls* t, SecBufferDesc* in, SecBufferDesc* out) {
    DWORD attrs = 0;
    PCtxtHandle ctx = t->has_ctx ? &t->ctx : NULL;
    SECURITY_STATUS s;
    if (t->server) {
        s = AcceptSecurityContext(&t->cred, ctx, in, ASC_REQ_SEQUENCE_DETECT | ASC_REQ_REPLAY_DETECT | ASC_REQ_CONFIDENTIALITY | ASC_REQ_EXTENDED_ERROR | ASC_REQ_ALLOCATE_MEMORY | ASC_REQ_STREAM | (t->ca ? ASC_REQ_MUTUAL_AUTH : 0),
                                  0, &t->ctx, out, &attrs, NULL);
    } else {
        s = InitializeSecurityContextW(&t->cred, ctx, t->name, DG_TLS_ISC_FLAGS, 0, 0, t->first && !t->web ? NULL : in, 0, ctx ? NULL : &t->ctx, out, &attrs, NULL);
    }
    if (s == SEC_E_OK || s == SEC_I_CONTINUE_NEEDED) t->has_ctx = 1;
    return s;
}
/* One step of the handshake (also used for post-handshake messages, e.g. TLS 1.3 tickets): 0 = done. */
static int64_t dg_tls_hs(dg_tls* t, dg_str* msg) {
    for (;;) {
        int64_t r = dg_tls_flush_out(t, msg);
        if (r) return r;
        if (!t->hs) return 0;
        if (!t->first && (t->in_len == 0 || t->need_in)) {
            r = dg_tls_recv(t, msg);
            if (r == 3) return dg_tls_msg(msg, "bên kia đóng kết nối trong lúc bắt tay TLS");
            if (r) return r;
        }
        static const struct { ULONG size, kind; USHORT len; UCHAR names[12]; } web = { 18, 2, 12, { 2, 'h', '2', 8, 'h', 't', 't', 'p', '/', '1', '.', '1' } };
        SecBuffer ib[3] = { { (ULONG)t->in_len, SECBUFFER_TOKEN, t->in }, { 0, SECBUFFER_EMPTY, NULL }, { 22, SECBUFFER_APPLICATION_PROTOCOLS, (void*)&web } };
        bool offers = t->web && !t->has_ctx;
        SecBufferDesc id = { SECBUFFER_VERSION, offers ? (t->server ? 3 : 1) : 2, offers && !t->server ? &ib[2] : ib };
        SecBuffer ob[3] = { { 0, SECBUFFER_TOKEN, NULL }, { 0, SECBUFFER_ALERT, NULL }, { 0, SECBUFFER_EMPTY, NULL } };
        SecBufferDesc od = { SECBUFFER_VERSION, 3, ob };
        SECURITY_STATUS s = dg_tls_step(t, &id, &od);
        for (int i = 0; i < 3; i++) {
            if (!ob[i].pvBuffer) continue;
            if (ob[i].BufferType == SECBUFFER_TOKEN && ob[i].cbBuffer && s >= 0) dg_tls_queue(t, ob[i].pvBuffer, ob[i].cbBuffer);
            FreeContextBuffer(ob[i].pvBuffer);
        }
        if (s == SEC_E_INCOMPLETE_MESSAGE) { t->need_in = 1; continue; }
        if (s == SEC_I_INCOMPLETE_CREDENTIALS) { /* the server asks for a client certificate; we have none: carry on without */
            if (t->cred_retry++ < 3) continue;
            return dg_tls_msg(msg, "máy chủ yêu cầu chứng chỉ máy khách (dùng net.tls_connect_as)");
        }
        if (s != SEC_E_OK && s != SEC_I_CONTINUE_NEEDED) return dg_tls_fail_sec(msg, "bắt tay TLS", s);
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
            r = dg_tls_verify(t, msg);
            if (r) return r;
            t->verified = 1;
        }
        if (QueryContextAttributesW(&t->ctx, SECPKG_ATTR_STREAM_SIZES, &t->sz) != SEC_E_OK) return dg_tls_msg(msg, "không lấy được kích thước bản ghi TLS");
        t->hs = 0;
    }
}
static void dg_tls_free(dg_tls* t) {
    if (t->has_ctx) DeleteSecurityContext(&t->ctx);
    if (t->has_cred) FreeCredentialsHandle(&t->cred);
    if (t->ca && !t->server) CertCloseStore(t->ca, 0);
    if (t->crls) CertCloseStore(t->crls, 0);
    free(t->name);
    free(t->in);
    free(t->out);
    free(t->pl);
    free(t);
}
static dg_tls* dg_tls_entry(int64_t handle) {
    int64_t at = DG_SLOT(handle & 0xffffffff);
    dg_tls* t = at < dg_tls_captab ? dg_tls_tab[at] : NULL;
    return t && t->handle == handle ? t : NULL;
}
static int64_t dg_tls_cfg(int64_t id) {
    dg_exec_only();
    int64_t home = id >> 32, at = id & 0xffffffff;
    if (id < 0 || home == 0) return -1;
    if (home != (dg_x.id & 0x7fffffff)) dg_panic_cstr("cấu hình TLS này thuộc một thread khác: gọi `net.tls_config` trên thread dùng nó");
    return at < dg_tls_ncfg ? at : -1;
}
static int64_t dg_tls_cfg_id(int64_t at) { dg_tls_leave = dg_tls_end; return (dg_x.id & 0x7fffffff) << 32 | at; }
static dg_tls* dg_tls_find(int64_t handle) { return dg_net_os(handle) < 0 ? NULL : dg_tls_entry(handle); }
static void dg_tls_add(dg_tls* t) {
    int64_t at = DG_SLOT(t->fd);
    if (at >= dg_tls_captab) {
        int64_t cap = dg_tls_captab ? dg_tls_captab : 64;
        while (cap <= at) cap *= 2;
        dg_tls_tab = (dg_tls**)realloc(dg_tls_tab, (size_t)cap * sizeof *dg_tls_tab);
        if (!dg_tls_tab) dg_panic_oom();
        memset(dg_tls_tab + dg_tls_captab, 0, (size_t)(cap - dg_tls_captab) * sizeof *dg_tls_tab);
        dg_tls_captab = cap;
    }
    if (dg_tls_tab[at]) dg_tls_free(dg_tls_tab[at]);
    dg_tls_tab[at] = t;
    dg_tls_leave = dg_tls_end;
}
static const char* dg_tls_find_text(const char* p, const char* end, const char* what) {
    size_t n = strlen(what);
    for (; (size_t)(end - p) >= n; p++) if (memcmp(p, what, n) == 0) return p;
    return NULL;
}
/* DER of the next PEM block of `label` at *p (then moved past it); NULL = none left, or malformed (*bad set) */
static unsigned char* dg_tls_pem_next(const char** p, const char* end, const char* label, DWORD* len, bool* bad) {
    char mark[80];
    snprintf(mark, sizeof mark, "-----BEGIN %s-----", label);
    const char* b = dg_tls_find_text(*p, end, mark);
    if (!b) return NULL;
    snprintf(mark, sizeof mark, "-----END %s-----", label);
    const char* e = dg_tls_find_text(b, end, mark);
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
static bool dg_tls_chose_http2(dg_tls* t) {
    enum { APPLICATION_PROTOCOL = 35, NEGOTIATED = 1 };
    struct { ULONG status, kind; UCHAR size, name[255]; } got;
    memset(&got, 0, sizeof got);
    return QueryContextAttributesW(&t->ctx, APPLICATION_PROTOCOL, &got) == SEC_E_OK && got.status == NEGOTIATED && got.size == 2 && memcmp(got.name, "h2", 2) == 0;
}
static void dg_tls_peer_der(dg_tls* t, void* out) {
    PCCERT_CONTEXT cert = NULL;
    if (QueryContextAttributesW(&t->ctx, SECPKG_ATTR_REMOTE_CERT_CONTEXT, &cert) != SEC_E_OK || !cert) return;
    dg_u8s_set(out, (const char*)cert->pbCertEncoded, (int64_t)cert->cbCertEncoded);
    CertFreeCertificateContext(cert);
}
static void dg_tls_sent_der(dg_tls* t, int64_t which, void* out) {
    PCCERT_CONTEXT cert = NULL, one = NULL;
    if (QueryContextAttributesW(&t->ctx, SECPKG_ATTR_REMOTE_CERT_CONTEXT, &cert) != SEC_E_OK || !cert) return;
    while ((one = CertEnumCertificatesInStore(cert->hCertStore, one)) != NULL && which > 0) which--;
    if (one) {
        dg_u8s_set(out, (const char*)one->pbCertEncoded, (int64_t)one->cbCertEncoded);
        CertFreeCertificateContext(one);
    }
    CertFreeCertificateContext(cert);
}
/* PEM text -> in-memory store with every CERTIFICATE block; NULL when there is none or one is malformed */
static HCERTSTORE dg_tls_pem_store(const char* p, size_t n, PCCERT_CONTEXT* first) {
    HCERTSTORE st = CertOpenStore(CERT_STORE_PROV_MEMORY, 0, 0, 0, NULL);
    if (!st) return NULL;
    const char* end = p + n;
    int count = 0;
    bool bad = false;
    DWORD len = 0;
    unsigned char* der;
    while (!bad && (der = dg_tls_pem_next(&p, end, "CERTIFICATE", &len, &bad)) != NULL) {
        if (!CertAddEncodedCertificateToStore(st, X509_ASN_ENCODING, der, len, CERT_STORE_ADD_ALWAYS, count == 0 ? first : NULL)) bad = true;
        free(der);
        count++;
    }
    if (count == 0 || bad) {
        if (first && *first) CertFreeCertificateContext(*first);
        CertCloseStore(st, 0);
        return NULL;
    }
    return st;
}
static HCERTSTORE dg_tls_crl_store(const char* p, size_t n) {
    HCERTSTORE st = CertOpenStore(CERT_STORE_PROV_MEMORY, 0, 0, 0, NULL);
    if (!st) return NULL;
    const char* end = p + n;
    int count = 0;
    bool bad = false;
    DWORD len = 0;
    unsigned char* der;
    while (!bad && (der = dg_tls_pem_next(&p, end, "X509 CRL", &len, &bad)) != NULL) {
        PCCRL_CONTEXT crl = NULL;
        bad = !CertAddEncodedCRLToStore(st, X509_ASN_ENCODING, der, len, CERT_STORE_ADD_ALWAYS, &crl);
        for (DWORD i = 0; !bad && i < crl->pCrlInfo->cExtension; i++) bad = crl->pCrlInfo->rgExtension[i].fCritical && strcmp(crl->pCrlInfo->rgExtension[i].pszObjId, "2.5.29.28") != 0;
        if (crl) CertFreeCRLContext(crl);
        free(der);
        count++;
    }
    if (count > 0 && !bad) return st;
    CertCloseStore(st, 0);
    return NULL;
}
static SECURITY_STATUS dg_tls_cred(bool server, PCCERT_CONTEXT cert, HCERTSTORE clients, CredHandle* out) {
    TimeStamp ts;
    dg_sch_credentials sc;
    dg_tls_params tp;
    memset(&sc, 0, sizeof sc);
    memset(&tp, 0, sizeof tp);
    tp.grbitDisabledProtocols = server ? SP_PROT_SSL2_SERVER | SP_PROT_SSL3_SERVER | SP_PROT_TLS1_0_SERVER | SP_PROT_TLS1_1_SERVER
                                       : SP_PROT_SSL2_CLIENT | SP_PROT_SSL3_CLIENT | SP_PROT_TLS1_0_CLIENT | SP_PROT_TLS1_1_CLIENT; /* TLS 1.2+ only */
    sc.dwVersion = 5; /* SCH_CREDENTIALS_VERSION */
    sc.dwFlags = SCH_USE_STRONG_CRYPTO | (server ? 0 : SCH_CRED_NO_DEFAULT_CREDS) | (clients ? SCH_CRED_NO_SYSTEM_MAPPER : 0) | (server && !clients ? 0 : SCH_CRED_MANUAL_CRED_VALIDATION);
    sc.hRootStore = clients;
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
    lc.hRootStore = clients;
    lc.cCreds = sc.cCreds;
    lc.paCred = sc.paCred;
    return AcquireCredentialsHandleW(NULL, (SEC_WCHAR*)UNISP_NAME_W, dir, NULL, &lc, NULL, NULL, out, &ts);
}
#define DG_TLS_CHAIN 8
typedef struct { HANDLE turn; HCERTSTORE known; PCCERT_CONTEXT added[DG_TLS_CHAIN]; int n; } dg_tls_chain;
static bool dg_tls_same(const void* a, DWORD an, const void* b, DWORD bn) { return an == bn && memcmp(a, b, an) == 0; }
static bool dg_tls_chain_show(dg_tls_chain* k, HCERTSTORE chain, PCCERT_CONTEXT leaf) {
    bool ok = true;
    for (PCCERT_CONTEXT c = NULL; (c = CertEnumCertificatesInStore(chain, c)) != NULL;) {
        CERT_NAME_BLOB who = c->pCertInfo->Subject, by = c->pCertInfo->Issuer;
        if (!ok || dg_tls_same(who.pbData, who.cbData, by.pbData, by.cbData) ||
            dg_tls_same(c->pbCertEncoded, c->cbCertEncoded, leaf->pbCertEncoded, leaf->cbCertEncoded)) continue;
        if (!k->known) {
            k->turn = CreateMutexW(NULL, FALSE, L"Global\\dg-tls-chain");
            if (k->turn) WaitForSingleObject(k->turn, 10000);
            k->known = CertOpenStore((LPCSTR)10 /* CERT_STORE_PROV_SYSTEM_W */, 0, 0, CERT_SYSTEM_STORE_CURRENT_USER, L"CA");
        }
        if (k->known && k->n < DG_TLS_CHAIN && CertAddCertificateContextToStore(k->known, c, CERT_STORE_ADD_NEW, &k->added[k->n])) k->n++;
        else ok = k->known && k->n < DG_TLS_CHAIN && GetLastError() == (DWORD)CRYPT_E_EXISTS;
    }
    return ok;
}
static void dg_tls_chain_hide(dg_tls_chain* k) {
    while (k->n > 0) CertDeleteCertificateFromStore(k->added[--k->n]);
    if (k->known) CertCloseStore(k->known, 0);
    if (k->turn) { ReleaseMutex(k->turn); CloseHandle(k->turn); }
}
static void dg_tls_cfg_drop(dg_tls_identity* own) {
    FreeCredentialsHandle(&own->in);
    FreeCredentialsHandle(&own->out);
    if (own->clients) CertCloseStore(own->clients, 0);
    if (own->crls) CertCloseStore(own->crls, 0);
}
static int64_t dg_tls_config(dg_str cert, dg_str key, dg_str clients, int64_t* id, dg_str* msg) {
    dg_exec_only();
    if (!dg_tls_load()) return dg_tls_msg(msg, "không nạp được secur32/crypt32 (Schannel)");
    HMODULE nc = LoadLibraryExA("ncrypt.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!nc) return dg_tls_msg(msg, "không nạp được ncrypt.dll");
    SECURITY_STATUS(WINAPI* open_prov)(NCRYPT_PROV_HANDLE*, LPCWSTR, DWORD) = (void*)GetProcAddress(nc, "NCryptOpenStorageProvider");
    SECURITY_STATUS(WINAPI* import_key)(NCRYPT_PROV_HANDLE, NCRYPT_KEY_HANDLE, LPCWSTR, NCryptBufferDesc*, NCRYPT_KEY_HANDLE*, PBYTE, DWORD, DWORD) = (void*)GetProcAddress(nc, "NCryptImportKey");
    SECURITY_STATUS(WINAPI* delete_key)(NCRYPT_KEY_HANDLE, DWORD) = (void*)GetProcAddress(nc, "NCryptDeleteKey");
    SECURITY_STATUS(WINAPI* free_obj)(NCRYPT_HANDLE) = (void*)GetProcAddress(nc, "NCryptFreeObject");
    if (!open_prov || !import_key || !delete_key || !free_obj) return dg_tls_msg(msg, "không nạp được ncrypt.dll");
    bool bad = false;
    DWORD kn = 0;
    const char* kp = key.ptr;
    PCCERT_CONTEXT cc = NULL;
    HCERTSTORE chain = cert.len > 0 ? dg_tls_pem_store(cert.ptr, (size_t)cert.len, &cc) : NULL;
    if (!chain) return dg_tls_msg(msg, "không đọc được chứng chỉ máy chủ (PEM)");
    unsigned char* kd = key.len > 0 ? dg_tls_pem_next(&kp, key.ptr + key.len, "PRIVATE KEY", &kn, &bad) : NULL;
    if (!kd) {
        CertFreeCertificateContext(cc);
        CertCloseStore(chain, 0);
        return dg_tls_msg(msg, "không đọc được khóa riêng: cần PEM dạng PKCS#8 (BEGIN PRIVATE KEY), không mật khẩu");
    }
    NCRYPT_PROV_HANDLE prov = 0;
    NCRYPT_KEY_HANDLE k = 0;
    int64_t rc = 0;
    static wchar_t ksp[] = L"Microsoft Software Key Storage Provider";
    SECURITY_STATUS s = open_prov(&prov, ksp, 0);
    if (s == 0) {
        unsigned char rnd[16];
        wchar_t name[] = L"dg-tls-00000000000000000000000000000000";
        wchar_t* digits = name + sizeof name / sizeof *name - 1 - 2 * sizeof rnd;
        dg_os_random(rnd, sizeof rnd);
        for (int i = 0; i < 16; i++) {
            digits[2 * i] = L"0123456789abcdef"[rnd[i] >> 4];
            digits[2 * i + 1] = L"0123456789abcdef"[rnd[i] & 15];
        }
        NCryptBuffer nb = { sizeof name, 45 /* NCRYPTBUFFER_PKCS_KEY_NAME */, name };
        NCryptBufferDesc nd = { 0, 1, &nb };
        s = import_key(prov, 0, L"PKCS8_PRIVATEKEY", &nd, &k, kd, kn, 0x40 /* NCRYPT_SILENT_FLAG */);
        if (s == 0) {
            CRYPT_KEY_PROV_INFO pi;
            memset(&pi, 0, sizeof pi);
            pi.pwszContainerName = name;
            pi.pwszProvName = ksp;
            dg_tls_identity cred = { 0 };
            dg_tls_chain shown = { 0 };
            if (!CertSetCertificateContextProperty(cc, CERT_KEY_PROV_INFO_PROP_ID, 0, &pi) ||
                !CryptFindCertificateKeyProvInfo(cc, CRYPT_FIND_SILENT_KEYSET_FLAG, NULL)) rc = dg_tls_msg(msg, "khóa riêng không khớp chứng chỉ");
            else if (!dg_tls_chain_show(&shown, chain, cc)) rc = dg_tls_msg(msg, "không nạp được chứng chỉ trung gian vào kho của Windows");
            else if (clients.len > 0 && !(cred.clients = dg_tls_pem_store(clients.ptr, (size_t)clients.len, NULL))) rc = dg_tls_msg(msg, "không đọc được chứng chỉ CA của máy khách (PEM)");
            else if ((s = dg_tls_cred(true, cc, cred.clients, &cred.in)) != SEC_E_OK) rc = dg_tls_fail_sec(msg, "AcquireCredentialsHandle", s);
            else if ((s = dg_tls_cred(false, cc, NULL, &cred.out)) != SEC_E_OK) {
                FreeCredentialsHandle(&cred.in);
                rc = dg_tls_fail_sec(msg, "AcquireCredentialsHandle", s);
            }
            else {
                dg_tls_cfgs = (dg_tls_identity*)realloc(dg_tls_cfgs, (size_t)(dg_tls_ncfg + 1) * sizeof *dg_tls_cfgs);
                if (!dg_tls_cfgs) dg_panic_oom();
                dg_tls_cfgs[dg_tls_ncfg] = cred;
                *id = dg_tls_cfg_id(dg_tls_ncfg++);
            }
            if (rc && cred.clients) CertCloseStore(cred.clients, 0);
            dg_tls_chain_hide(&shown);
            delete_key(k, 0);
        }
        free_obj(prov);
    }
    if (rc == 0 && s != 0) rc = dg_tls_fail_sec(msg, "nạp khóa riêng", s);
    SecureZeroMemory(kd, kn);
    free(kd);
    CertFreeCertificateContext(cc);
    CertCloseStore(chain, 0);
    return rc;
}
static int64_t dg_tls_revoke(int64_t id, dg_str clients, dg_str crls, dg_str* msg) {
    (void)clients;
    if ((id = dg_tls_cfg(id)) < 0) return dg_tls_msg(msg, "cấu hình TLS không hợp lệ");
    HCERTSTORE fresh = crls.len > 0 ? dg_tls_crl_store(crls.ptr, (size_t)crls.len) : NULL;
    if (!fresh) return dg_tls_msg(msg, "không đọc được danh sách thu hồi (PEM, X509 CRL)");
    if (dg_tls_cfgs[id].crls) CertCloseStore(dg_tls_cfgs[id].crls, 0);
    dg_tls_cfgs[id].crls = fresh;
    return 0;
}
static int64_t dg_tls_accept(int64_t fd, int64_t id, int64_t web, dg_str* msg) {
    if ((id = dg_tls_cfg(id)) < 0) return dg_tls_msg(msg, "cấu hình TLS không hợp lệ");
    if (dg_net_os(fd) < 0 || dg_tls_find(fd)) return dg_tls_msg(msg, "kết nối này không hợp lệ hoặc đã dùng TLS");
    dg_tls* t = (dg_tls*)calloc(1, sizeof *t);
    if (!t) dg_panic_oom();
    t->fd = dg_net_os(fd);
    t->handle = fd;
    t->hs = t->server = 1;
    t->cred = dg_tls_cfgs[id].in;
    t->ca = dg_tls_cfgs[id].clients;
    t->cfg = id;
    t->verified = !t->ca;
    t->web = web != 0;
    dg_tls_add(t);
    return 0;
}
static int64_t dg_tls_start(int64_t fd, dg_str name, dg_str ca, int64_t use_ca, dg_str crls, int64_t own, int64_t web, dg_str* msg) {
    if (own != -1 && (own = dg_tls_cfg(own)) < 0) return dg_tls_msg(msg, "cấu hình TLS không hợp lệ");
    if (dg_net_os(fd) < 0 || dg_tls_find(fd)) return dg_tls_msg(msg, "kết nối này không hợp lệ hoặc đã dùng TLS");
    if (!dg_tls_load()) return dg_tls_msg(msg, "không nạp được secur32/crypt32 (Schannel)");
    if (name.len == 0 || name.len > 253 || memchr(name.ptr, 0, (size_t)name.len)) return dg_tls_msg(msg, "tên máy chủ TLS không hợp lệ");
    dg_tls* t = (dg_tls*)calloc(1, sizeof *t);
    if (!t) dg_panic_oom();
    t->fd = dg_net_os(fd);
    t->handle = fd;
    t->hs = 1;
    t->first = 1;
    t->web = web != 0;
    int wn = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, name.ptr, (int)name.len, NULL, 0);
    if (wn <= 0) { free(t); return dg_tls_msg(msg, "tên máy chủ TLS không phải UTF-8 hợp lệ"); }
    t->name = (WCHAR*)calloc((size_t)wn + 1, sizeof(WCHAR));
    if (!t->name) dg_panic_oom();
    MultiByteToWideChar(CP_UTF8, 0, name.ptr, (int)name.len, t->name, wn);
    if (use_ca) {
        t->ca = dg_tls_pem_store(ca.ptr, (size_t)ca.len, NULL);
        if (!t->ca) { dg_tls_free(t); return dg_tls_msg(msg, "không đọc được chứng chỉ CA (PEM)"); }
    }
    if (crls.len > 0 && !(t->crls = dg_tls_crl_store(crls.ptr, (size_t)crls.len))) { dg_tls_free(t); return dg_tls_msg(msg, "không đọc được danh sách thu hồi (PEM, X509 CRL)"); }
    if (own >= 0) t->cred = dg_tls_cfgs[own].out;
    else {
        SECURITY_STATUS s = dg_tls_cred(false, NULL, NULL, &t->cred);
        if (s != SEC_E_OK) { dg_tls_free(t); return dg_tls_fail_sec(msg, "AcquireCredentialsHandle", s); }
        t->has_cred = 1;
    }
    dg_tls_add(t);
    return 0;
}
static int64_t dg_tls_handshake(int64_t fd, dg_str* msg) {
    dg_tls* t = dg_tls_find(fd);
    if (!t) return dg_tls_msg(msg, "luồng TLS chưa khởi tạo");
    return dg_tls_hs(t, msg);
}
static int64_t dg_tls_take(int64_t fd, int64_t max, dg_str* out, void* bytes, dg_str* msg) {
    dg_tls* t = dg_tls_find(fd);
    if (!t) return dg_tls_msg(msg, "luồng TLS đã đóng");
    if (max < 1) max = 1;
    if (max > 65536) max = 65536;
    for (;;) {
        if (t->hs) {
            int64_t r = dg_tls_hs(t, msg);
            if (r) return r;
        }
        size_t avail = t->pl_len - t->pl_off;
        if (avail > 0 || t->eof) {
            size_t n = avail < (size_t)max ? avail : (size_t)max, k = n;
            const unsigned char* p = t->pl + t->pl_off;
            for (size_t j = 1; !bytes && j <= 3 && j <= n; j++) { /* whole characters only (see dg_net_read) */
                unsigned char b = p[n - j];
                if ((b & 0xC0) == 0x80) continue;
                size_t need = b >= 0xF0 ? 4 : b >= 0xE0 ? 3 : b >= 0xC0 ? 2 : 1;
                if (need > j) k = n - j;
                break;
            }
            if (k == 0 && n > 0) {
                k = dg_utf8_first(p[0]);
                if (k > avail && !t->eof) goto more;
                if (k > avail) k = avail;
            }
            if (bytes) dg_u8s_set(bytes, (const char*)p, (int64_t)k);
            else {
                dg_sb sb = { NULL, 0, 0 };
                dg_sb_lit(&sb, (const char*)p, (int64_t)k);
                dg_set_owned_str(out, dg_proc_text(&sb));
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
            if (s != SEC_E_OK && s != SEC_I_RENEGOTIATE && s != SEC_I_CONTEXT_EXPIRED) return dg_tls_fail_sec(msg, "giải mã TLS", s);
            size_t extra = 0;
            for (int i = 1; i < 4; i++) { /* [0] is the header on success but still the raw record on CONTEXT_EXPIRED */
                if (b[i].BufferType == SECBUFFER_DATA && b[i].cbBuffer) {
                    dg_tls_grow(&t->pl, &t->pl_cap, t->pl_len + b[i].cbBuffer);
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
        int64_t r = dg_tls_recv(t, msg);
        if (r == 3) return dg_tls_msg(msg, "kết nối TLS bị cắt trước khi bên kia báo hết dữ liệu");
        if (r) return r;
    }
}
static int64_t dg_tls_put(int64_t fd, const char* data, int64_t len, int64_t off, int64_t* n, dg_str* msg) {
    if (off < 0 || off > len) return dg_tls_msg(msg, "độ lệch ghi ngoài bộ đệm");
    dg_tls* t = dg_tls_find(fd);
    if (!t) return dg_tls_msg(msg, "luồng TLS đã đóng");
    if (t->hs) {
        int64_t r = dg_tls_hs(t, msg);
        if (r) return r;
    }
    int64_t r = dg_tls_flush_out(t, msg);
    if (r) return r;
    size_t chunk = (size_t)(len - off);
    if (chunk > t->sz.cbMaximumMessage) chunk = t->sz.cbMaximumMessage;
    size_t hdr = t->sz.cbHeader, trl = t->sz.cbTrailer;
    dg_tls_grow(&t->out, &t->out_cap, hdr + chunk + trl);
    if (chunk) memcpy(t->out + hdr, data + off, chunk);
    SecBuffer b[4] = { { (ULONG)hdr, SECBUFFER_STREAM_HEADER, t->out }, { (ULONG)chunk, SECBUFFER_DATA, t->out + hdr },
                       { (ULONG)trl, SECBUFFER_STREAM_TRAILER, t->out + hdr + chunk }, { 0, SECBUFFER_EMPTY, NULL } };
    SecBufferDesc d = { SECBUFFER_VERSION, 4, b };
    SECURITY_STATUS s = EncryptMessage(&t->ctx, 0, &d, 0);
    if (s != SEC_E_OK) return dg_tls_fail_sec(msg, "mã hóa TLS", s);
    t->out_off = 0;
    t->out_len = (size_t)b[0].cbBuffer + b[1].cbBuffer + b[2].cbBuffer;
    *n = (int64_t)chunk;
    r = dg_tls_flush_out(t, msg);
    return r == 11 ? 0 : r; /* the record is queued; the next call (or dg_tls_flush) sends the rest */
}
static int64_t dg_tls_flush(int64_t fd, dg_str* msg) {
    dg_tls* t = dg_tls_find(fd);
    if (!t) return dg_tls_msg(msg, "luồng TLS đã đóng");
    return dg_tls_flush_out(t, msg);
}
static void dg_tls_close(int64_t fd) {
    dg_exec_only();
    dg_tls* t = dg_tls_entry(fd);
    if (t) {
        while (dg_net_os(fd) >= 0 && t->out_off < t->out_len) { /* best effort: whatever is still queued goes out first */
            int w = send((dg_sock)t->fd, (const char*)t->out + t->out_off, (int)(t->out_len - t->out_off), 0);
            if (w <= 0) break;
            t->out_off += (size_t)w;
        }
        if (dg_net_os(fd) >= 0 && t->has_ctx && t->verified && !t->hs && t->out_off == t->out_len) { /* best-effort close_notify */
            DWORD type = SCHANNEL_SHUTDOWN;
            SecBuffer cb = { sizeof type, SECBUFFER_TOKEN, &type };
            SecBufferDesc cd = { SECBUFFER_VERSION, 1, &cb };
            if (ApplyControlToken(&t->ctx, &cd) == SEC_E_OK) {
                SecBuffer ob[2] = { { 0, SECBUFFER_TOKEN, NULL }, { 0, SECBUFFER_EMPTY, NULL } };
                SecBufferDesc od = { SECBUFFER_VERSION, 2, ob };
                SECURITY_STATUS s = dg_tls_step(t, NULL, &od);
                if (ob[0].pvBuffer) {
                    if (s >= 0 && ob[0].cbBuffer) send((dg_sock)t->fd, (const char*)ob[0].pvBuffer, (int)ob[0].cbBuffer, 0);
                    FreeContextBuffer(ob[0].pvBuffer);
                }
            }
        }
        dg_tls_tab[DG_SLOT(t->fd)] = NULL;
        dg_tls_free(t);
    }
    dg_net_close(fd);
}
#endif
#ifndef __wasm__
static bool dg_net_unhook(int64_t fd) {
#ifdef _WIN32
    enum { REPLACE_COMPLETION_PORT = 61 };
    dg_slot* sl = &dg_slots[DG_SLOT(fd)];
    if (sl->poll) {
        sl->poll->kind = DG_WAIT_REARM;
        CancelIoEx(sl->poll->info.h[0].h, (LPOVERLAPPED)&sl->poll->iosb);
        for (int i = 0; i < 100 && sl->poll; i++) dg_net_poll(100);
        if (sl->poll) return false;
    }
    struct { HANDLE port; void* key; } none = { NULL, NULL };
    dg_nt_status st;
    return dg_nt_set_file(dg_net_base((dg_sock)fd), &st, &none, sizeof none, REPLACE_COMPLETION_PORT) == 0;
#elif defined(__linux__)
    if (dg_evfd >= 0) epoll_ctl(dg_evfd, EPOLL_CTL_DEL, (int)fd, NULL);
    return true;
#else
    struct kevent e;
    for (int i = 0; i < 2 && dg_evfd >= 0; i++) {
        EV_SET(&e, (uintptr_t)fd, i ? EVFILT_WRITE : EVFILT_READ, EV_DELETE, 0, 0, NULL);
        kevent(dg_evfd, &e, 1, NULL, 0, NULL);
    }
    return true;
#endif
}
static int64_t dg_net_detach(int64_t handle, int64_t* out, void* held, dg_str* msg) {
    int64_t fd = dg_net_os(handle);
    if (fd < 0) return 3;
    if (dg_tls_entry(handle)) { dg_net_text(msg, "kết nối này đang dùng TLS: gọi `detach` trước khi bắt tay TLS"); return 5; }
    dg_slot_wake(&dg_slots[DG_SLOT(fd)].r);
    dg_slot_wake(&dg_slots[DG_SLOT(fd)].w);
    if (!dg_net_unhook(fd)) { dg_net_text(msg, "hệ điều hành không cho tách socket khỏi thread này"); return 5; }
    char part[4];
    dg_u8s_set(held, part, dg_part_take(fd, part));
    uint32_t gen = ((uint32_t)(handle >> 32) + 2) & DG_GEN_LAST;
    __atomic_store_n(dg_net_owner(fd, true), gen, __ATOMIC_RELEASE);
    *out = (int64_t)gen << 32 | fd;
    return 0;
}
static int64_t dg_net_attach(int64_t handle, void* held, int64_t* out, dg_str* msg) {
    dg_net_init();
    int64_t fd = handle & 0xffffffff;
    uint32_t gen = (uint32_t)(handle >> 32), next = (gen + 2) & DG_GEN_LAST;
    uint64_t* own = handle >= 0 && (gen & 1) ? dg_net_owner(fd, false) : NULL;
    uint64_t loose = gen;
    if (!own || !__atomic_compare_exchange_n(own, &loose, dg_net_mine(next), false, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) return 3;
    dg_slot_reserve(DG_SLOT(fd));
    handle = (int64_t)next << 32 | fd;
    int bad = dg_net_prep((dg_sock)fd);
    if (bad) { dg_net_close(handle); return dg_net_fail(bad, msg); }
    const dg_u8s* l = (const dg_u8s*)held;
    if (l->len > 0 && l->len <= 3) dg_part_put(fd, (const char*)l->data, (int)l->len);
    *out = handle;
    return 0;
}
static void dg_tls_end(void) {
    for (int64_t i = 0; i < dg_tls_captab; i++)
        if (dg_tls_tab[i]) dg_tls_close(dg_tls_tab[i]->handle);
    for (int64_t i = 0; i < dg_tls_ncfg; i++) dg_tls_cfg_drop(&dg_tls_cfgs[i]);
    free(dg_tls_cfgs);
    free(dg_tls_tab);
    dg_tls_cfgs = NULL;
    dg_tls_tab = NULL;
    dg_tls_ncfg = dg_tls_captab = 0;
    dg_tls_leave = NULL;
}
static void dg_net_end(void) {
    if (dg_tls_leave) dg_tls_leave();
    for (int64_t i = 0; i < dg_capslots; i++) {
        uint64_t* own = dg_net_owner(DG_SLOT_FD(i), false);
        uint32_t gen = own ? (uint32_t)__atomic_load_n(own, __ATOMIC_ACQUIRE) : 0;
        if ((gen & 1) && __atomic_load_n(own, __ATOMIC_ACQUIRE) == dg_net_mine(gen)) dg_net_close((int64_t)gen << 32 | DG_SLOT_FD(i));
    }
    for (int64_t i = 0; i < dg_dns_cap; i++) dg_net_resolve_free(i);
#ifdef _WIN32
    for (int i = 0; i < 100 && dg_npolls > 0; i++) dg_net_poll(100);
    dg_npolls = 0;
#else
    if (dg_evfd >= 0) close(dg_evfd);
    dg_evfd = -1;
#endif
    free(dg_slots);
    free(dg_dns_tab);
    free(dg_parts);
    dg_slots = NULL;
    dg_dns_tab = NULL;
    dg_parts = NULL;
    dg_capslots = dg_dns_cap = dg_nparts = dg_capparts = dg_nwaiters = 0;
}
static void dg_tls_peer(int64_t fd, void* out) {
    dg_tls* t = dg_tls_find(fd);
    dg_u8s_set(out, NULL, 0);
    if (t && !t->hs) dg_tls_peer_der(t, out);
}
static void dg_tls_sent(int64_t fd, int64_t which, void* out) {
    dg_tls* t = dg_tls_find(fd);
    dg_u8s_set(out, NULL, 0);
    if (t && !t->hs && !t->server && which >= 0) dg_tls_sent_der(t, which, out);
}
static int64_t dg_tls_http2(int64_t fd) {
    dg_tls* t = dg_tls_find(fd);
    return t && !t->hs && dg_tls_chose_http2(t);
}
static int64_t dg_tls_read(int64_t fd, int64_t max, dg_str* out, dg_str* msg) { return dg_tls_take(fd, max, out, NULL, msg); }
static int64_t dg_tls_read_bytes(int64_t fd, int64_t max, void* out, dg_str* msg) { return dg_tls_take(fd, max, NULL, out, msg); }
static int64_t dg_tls_write(int64_t fd, dg_str data, int64_t off, int64_t* n, dg_str* msg) { return dg_tls_put(fd, data.ptr, data.len, off, n, msg); }
static int64_t dg_tls_write_bytes(int64_t fd, void* data, int64_t off, int64_t* n, dg_str* msg) {
    const dg_u8s* l = (const dg_u8s*)data;
    return dg_tls_put(fd, (const char*)l->data, l->len, off, n, msg);
}
#endif
#endif
