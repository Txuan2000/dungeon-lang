#ifndef GAPS_H
#define GAPS_H
#include <stddef.h>
#include <stdint.h>

extern int counter;
extern const int limit;
extern int table[4];
extern int grid[2][3];
extern int open_table[];
extern const char *title;
extern const char *const names[3];
extern _Thread_local int per_thread;

typedef struct Point { int x, y; } Point;
extern Point origin;
int counter_seen_by_c(void);

int sum_grid(int m[2][3]);
void scale_grid(int m[2][3], int by);
int (*grid_row(int i))[3];
int first_letters(const char words[][8], int n);

void set_flag(volatile int *p, int v);
int get_flag(const volatile int *p);

int match(int value);

#define WRAPPED (0u - 1u)
#define HASH (2166136261u * 16777619u)
#define SHIFTED (-8 >> 1)
#define POINT_SIZE sizeof(Point)
#define COUNT (sizeof(uint16_t[7]) / sizeof(uint16_t))
#define ALL_BITS (~0ull)
#define LOWEST (-9223372036854775807ll - 1)
#define JOINED "join" "ed \"text\""
#endif
