#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
int main(void) {
    size_t len = 0, cap = 16;
    char* s = malloc(cap);
    for (int64_t i = 0; i < 200000; i++) {
        if (len + 3 > cap) { cap *= 2; s = realloc(s, cap); }
        memcpy(s + len, "ab", 2); len += 2;
        if (i % 3 == 0) s[len++] = 'c';
    }
    printf("%lld\n", (long long)len);
    free(s);
    return 0;
}
