#include <stdint.h>
#include <stdio.h>
#include <string.h>

typedef struct {
    enum { CIRCLE, LABEL, BOX } tag;
    union {
        int64_t r;
        const char *text;
        struct { int64_t a, b; } box;
    } u;
} Shape;

static Shape pick(int64_t i) {
    if (i % 16 == 0) return (Shape){LABEL, {.text = "abc"}};
    if (i % 2 == 0) return (Shape){CIRCLE, {.r = i % 10}};
    return (Shape){BOX, {.box = {i % 5, i % 7}}};
}

static int64_t area(Shape s) {
    switch (s.tag) {
    case CIRCLE: return 3 * s.u.r * s.u.r;
    case LABEL: return (int64_t)strlen(s.u.text);
    default: return s.u.box.a * s.u.box.b;
    }
}

int main(void) {
    int64_t total = 0;
    for (int64_t i = 0; i < 60000000; i++) total += area(pick(i));
    printf("%lld\n", (long long)total);
    return 0;
}
