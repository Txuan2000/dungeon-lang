#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

static int64_t *window(int64_t i) {
    int64_t *w = malloc(3 * sizeof *w);
    if (!w) abort();
    w[0] = i;
    w[1] = i + 1;
    w[2] = i + 2;
    return w;
}

static int64_t sum(int64_t i) {
    int64_t *w = window(i), s = 0;
    for (int k = 0; k < 3; k++) s += w[k];
    free(w);
    return s;
}

int main(void) {
    int64_t total = 0;
    for (int64_t i = 0; i < 20000000; i++) total += sum(i) % 7;
    printf("%lld\n", (long long)total);
    return 0;
}
