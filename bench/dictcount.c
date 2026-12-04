#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#define CAP 262144 /* open addressing, power of two */
int main(void) {
    int64_t* keys = malloc(CAP * sizeof *keys);
    int64_t* vals = calloc(CAP, sizeof *vals);
    char* used = calloc(CAP, 1);
    int64_t x = 12345, n = 0, best = 0;
    for (int64_t i = 0; i < 3000000; i++) {
        x = (x * 1103515245 + 12345) % 2147483648LL;
        int64_t k = x % 100003;
        uint64_t h = ((uint64_t)k * 0x9E3779B97F4A7C15ull) >> 46;
        while (used[h] && keys[h] != k) h = (h + 1) & (CAP - 1);
        if (!used[h]) { used[h] = 1; keys[h] = k; n++; }
        vals[h]++;
    }
    for (int64_t h = 0; h < CAP; h++) if (used[h] && vals[h] > best) best = vals[h];
    printf("%lld\n%lld\n", (long long)n, (long long)best);
    return 0;
}
