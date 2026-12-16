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

/* enums in and out */
Color c_next_color(Color c);
int c_mode_value(enum Mode m);

/* values that depend on c-deps settings */
int c_factor(void);       /* CASES_FACTOR from `defines` */
int c_feature_on(void);   /* CASES_ON from `defines` */

/* a second source file in the same dep */
int c_from_second_file(void);
#endif
