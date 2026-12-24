#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

typedef struct Point {
  double x;
  double y;
} Point;

struct Point shapes_mid(struct Point a, struct Point b);

int64_t shapes_threads(int32_t count);

int32_t shapes_distinct(const int32_t *data, uintptr_t len);

int32_t shapes_caught(int32_t divisor);
