#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    char *name;
    const char *city;
    int64_t age;
} User;

static User make(int64_t i) {
    char digits[24];
    int n = 0, k = 4;
    int64_t v = i % 100;
    do digits[n++] = (char)('0' + v % 10); while (v /= 10);
    char *name = malloc((size_t)n + 5);
    if (!name) abort();
    memcpy(name, "user", 4);
    while (n) name[k++] = digits[--n];
    name[k] = 0;
    return (User){name, "Hue", i % 90};
}

static int64_t score(User u) {
    size_t a = strlen(u.name), b = strlen(u.city);
    char *tag = malloc(a + b + 1);
    if (!tag) abort();
    memcpy(tag, u.name, a);
    memcpy(tag + a, u.city, b + 1);
    int64_t s = (int64_t)strlen(tag) + u.age;
    free(tag);
    free(u.name);
    return s;
}

int main(void) {
    int64_t total = 0;
    for (int64_t i = 0; i < 4000000; i++) total += score(make(i));
    printf("%lld\n", (long long)total);
    return 0;
}
