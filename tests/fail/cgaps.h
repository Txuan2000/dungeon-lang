#ifndef CGAPS_H
#define CGAPS_H
#include <stdarg.h>
#include <stdatomic.h>

extern int counter;
extern volatile int interrupts;
extern void (*hook)(int);
static int local_state = 3;

long double precise(long double x);
__int128 huge(void);
_Complex double root(void);
typedef float v4 __attribute__((vector_size(16)));
v4 add_v4(v4 a);
void log_args(const char *fmt, va_list args);
void set_logger(void (*cb)(const char *, ...));
volatile int *device_register(void);
void add_one(atomic_int *p);
inline int plain_inline(int a) { return a; }

typedef struct Bits { unsigned a : 3; } Bits;
typedef struct Point { int x; } Point;
typedef struct Locked { const int id; int uses; } Locked;
Locked locked_make(void);
Locked *locked_shared(void);
Bits bits_make(void);
typedef struct Reading { int id; long double value; } Reading;
Reading reading_make(void);
typedef struct Tail { int n; int data[]; } Tail;
Tail *tail_new(void);
typedef struct Wide { _Alignas(64) int a; } Wide;
Wide wide_make(void);
typedef struct { int a; } Hidden __attribute__((aligned(64)));
Hidden hidden_make(void);
typedef int Count;
#define SLOTS 4

#define ADD(a, b) ((a) + (b))
#define REPEAT do { } while (0)
#endif
