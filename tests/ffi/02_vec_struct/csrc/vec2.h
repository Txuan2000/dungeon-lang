#include <stdint.h>
#include <stddef.h>

typedef struct Vec2 {
    float x;
    float y;
} Vec2;

#define VEC2_ZERO 0

Vec2 vec2_add(Vec2 a, Vec2 b);
void vec2_scale(Vec2 *v, float k);
const char *greet(void);
