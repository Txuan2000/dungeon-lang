#include "cases.h"
#include <stdlib.h>
#include <string.h>
#include <ctype.h>

uint8_t  c_add_u8(uint8_t a, uint8_t b) { return (uint8_t)(a + b); }
int16_t  c_neg_i16(int16_t a) { return (int16_t)-a; }
uint32_t c_mul_u32(uint32_t a, uint32_t b) { return a * b; }
int64_t  c_big_i64(void) { return -9000000000000LL; }
uint64_t c_big_u64(void) { return 18000000000000000000ULL; }
double   c_half(double x) { return x / 2.0; }
float    c_third(float x) { return x / 3.0f; }
bool     c_is_even(int x) { return x % 2 == 0; }
char     c_upper(char c) { return (char)toupper((unsigned char)c); }

Vec2 c_vec_add(Vec2 a, Vec2 b) { Vec2 r = { a.x + b.x, a.y + b.y }; return r; }
Rect c_make_rect(float x, float y, float w, float h, int id) { Rect r = { { x, y }, { w, h }, id }; return r; }
float c_rect_area(Rect r) { return r.size.x * r.size.y; }

const char* c_greeting(void) { return "hello from C"; }
size_t c_strlen(const char* s) { return strlen(s); }
int c_count_char(const char* s, char c) { int n = 0; for (; *s; s++) if (*s == c) n++; return n; }

void c_divmod(int a, int b, int* q, int* r) { *q = a / b; *r = a % b; }
int c_sum_array(const int* xs, int n) { int s = 0; for (int i = 0; i < n; i++) s += xs[i]; return s; }
void c_fill_array(int* xs, int n, int v) { for (int i = 0; i < n; i++) xs[i] = v; }
int* c_find(int* xs, int n, int v) { for (int i = 0; i < n; i++) if (xs[i] == v) return &xs[i]; return NULL; }

struct Counter { int value; };
Counter* c_counter_new(int start) { Counter* c = (Counter*)malloc(sizeof *c); c->value = start; return c; }
void c_counter_add(Counter* c, int n) { c->value += n; }
int c_counter_get(const Counter* c) { return c->value; }
void c_counter_free(Counter* c) { free(c); }

int c_fold(const int* xs, int n, int init, BinOp f) { int acc = init; for (int i = 0; i < n; i++) acc = f(acc, xs[i]); return acc; }
void c_each(const int* xs, int n, Visit f, void* user) { for (int i = 0; i < n; i++) f(xs[i], user); }
int c_call_op(BinOp f, int a, int b) { return f(a, b); }
int c_call_narrow(Narrow f, int wide) { return f((int8_t)wide, (uint16_t)(wide * 3), (bool)(wide & 256)) * 1000; }
static int add(int a, int b) { return a + b; }
static int mul(int a, int b) { return a * b; }
Ops c_ops(void) { Ops o = { add, mul, 0 }; return o; }
Ops c_ops_empty(void) { Ops o = { NULL, NULL, 0 }; return o; }
int c_apply(Ops o, int a, int b) { return (o.add ? o.add(a, b) : 0) + (o.mul ? o.mul(a, b) : 0); }
BinOp c_pick(int which) { return which == 0 ? add : which == 1 ? mul : NULL; }

Color c_next_color(Color c) { return c == COLOR_RED ? COLOR_GREEN : c == COLOR_GREEN ? COLOR_BLUE : COLOR_RED; }
int c_mode_value(enum Mode m) { return m == MODE_ON ? 100 : 0; }

int c_factor(void) { return CASES_FACTOR; }
int c_feature_on(void) {
#ifdef CASES_ON
    return 1;
#else
    return 0;
#endif
}
