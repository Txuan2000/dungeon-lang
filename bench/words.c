#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static char *copy(const char *s, size_t n) {
    char *p = malloc(n + 1);
    if (!p) abort();
    memcpy(p, s, n);
    p[n] = 0;
    return p;
}

static char *first(const char *line) {
    char **parts = NULL;
    size_t n = 0, cap = 0;
    for (;;) {
        const char *end = strchr(line, ' ');
        size_t len = end ? (size_t)(end - line) : strlen(line);
        if (n == cap) {
            cap = cap ? cap * 2 : 4;
            parts = realloc(parts, cap * sizeof *parts);
            if (!parts) abort();
        }
        parts[n++] = copy(line, len);
        if (!end) break;
        line = end + 1;
    }
    char *w = copy(parts[0], strlen(parts[0]));
    for (size_t i = 0; i < n; i++) free(parts[i]);
    free(parts);
    return w;
}

int main(void) {
    const char *lines[] = {"the quick fox", "a b c d", "hello world", "x"};
    int64_t n = 0;
    for (int i = 0; i < 1500000; i++)
        for (int j = 0; j < 4; j++) {
            char *w = first(lines[j]);
            if (!strcmp(w, "hello") || w[0] == 't') n += (int64_t)strlen(w);
            free(w);
        }
    printf("%lld\n", (long long)n);
    return 0;
}
