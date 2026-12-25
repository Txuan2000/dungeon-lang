#ifndef CASES_H
#define CASES_H
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>

/* macro constants */
#define CASES_MAX 100
#define CASES_NEG (-7)
#define CASES_PI 3.25
#define CASES_NAME "cases-lib"
#define CASES_MASK (0xF0u | 0x0Fu)
#define CASES_SHIFT (1 << 4)
#define CASES_DERIVED (CASES_MAX * 2 + CASES_SHIFT)
#define CASES_CHAR 'z'
#define CASES_AREA (CASES_PI * 2 * 2)
#define CASES_BIG (CASES_MAX > 50 && CASES_PI < 4)
#define CASES_STEP (CASES_BIG ? 0.5f : 1)

/* enums: typedef'd and tagged, with explicit values */
typedef enum Color { COLOR_RED, COLOR_GREEN = 5, COLOR_BLUE } Color;
enum Mode { MODE_OFF = 0, MODE_ON = 1 };

/* scalar widths */
uint8_t  c_add_u8(uint8_t a, uint8_t b);
int16_t  c_neg_i16(int16_t a);
uint32_t c_mul_u32(uint32_t a, uint32_t b);
int64_t  c_big_i64(void);
uint64_t c_big_u64(void);
double   c_half(double x);
float    c_third(float x);
bool     c_is_even(int x);
char     c_upper(char c);

/* structs: by value in, by value out, nested */
typedef struct Vec2 { float x, y; } Vec2;
typedef struct Rect { Vec2 pos; Vec2 size; int id; } Rect;
Vec2 c_vec_add(Vec2 a, Vec2 b);
Rect c_make_rect(float x, float y, float w, float h, int id);
float c_rect_area(Rect r);

/* strings */
const char* c_greeting(void);
size_t c_strlen(const char* s);
int c_count_char(const char* s, char c);

/* pointers: out params, arrays, null */
void c_divmod(int a, int b, int* q, int* r);
int c_sum_array(const int* xs, int n);
void c_fill_array(int* xs, int n, int v);
int* c_find(int* xs, int n, int v);   /* NULL when absent */

/* opaque handle with a lifecycle */
typedef struct Counter Counter;
Counter* c_counter_new(int start);
void c_counter_add(Counter* c, int n);
int c_counter_get(const Counter* c);
void c_counter_free(Counter* c);

/* callbacks: plain and with a user-data pointer */
typedef int (*BinOp)(int, int);
typedef void (*Visit)(int value, void* user);
int c_fold(const int* xs, int n, int init, BinOp f);
void c_each(const int* xs, int n, Visit f, void* user);
int c_call_op(BinOp f, int a, int b);
typedef int8_t (*Narrow)(int8_t, uint16_t, bool);
int c_call_narrow(Narrow f, int wide);

/* function pointers stored in a struct (a vtable): built in C, built in Dungeon, called from both sides */
typedef struct Ops { BinOp add; BinOp mul; int calls; } Ops;
Ops c_ops(void);                      /* both pointers set */
Ops c_ops_empty(void);                /* both pointers NULL */
int c_apply(Ops o, int a, int b);     /* C calls o.add(a, b) + o.mul(a, b), NULL-safe */
BinOp c_pick(int which);              /* a function pointer as a result */

/* enums in and out */
Color c_next_color(Color c);
int c_mode_value(enum Mode m);

/* values that depend on c-deps settings */
int c_factor(void);       /* CASES_FACTOR from `defines` */
int c_feature_on(void);   /* CASES_ON from `defines` */

/* static inline in a header: bound like any function, the call reaches the inline definition */
static inline int c_sq(int x) { return x * x; }
static inline void c_swap(int* a, int* b) { int t = *a; *a = *b; *b = t; }

/* a second source file in the same dep */
int c_from_second_file(void);
#endif
