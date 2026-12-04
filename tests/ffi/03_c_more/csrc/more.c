#include "more.h"

float stats_sum(Stats s) {
    float t = 0;
    for (int i = 0; i < 4; i++) t += s.values[i];
    return t;
}

void stats_fill(Stats *s, float start) {
    for (int i = 0; i < 4; i++) s->values[i] = start + (float)i;
}

int sum_ints(int count, ...) {
    va_list ap;
    va_start(ap, count);
    int t = 0;
    for (int i = 0; i < count; i++) t += va_arg(ap, int);
    va_end(ap);
    return t;
}

int apply_twice(IntOp f, int x) {
    return f(f(x));
}
