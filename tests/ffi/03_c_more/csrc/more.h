#include <stdarg.h>

typedef struct Stats {
    float values[4];
    char name[8];
    int count;
} Stats;

typedef union Num {
    int i;
    float f;
} Num;

typedef int (*IntOp)(int);

float stats_sum(Stats s);
void stats_fill(Stats *s, float start);
int sum_ints(int count, ...);
int apply_twice(IntOp f, int x);
