#include "vec2.h"

Vec2 vec2_add(Vec2 a, Vec2 b) {
    Vec2 result = {a.x + b.x, a.y + b.y};
    return result;
}

void vec2_scale(Vec2 *v, float k) {
    v->x *= k;
    v->y *= k;
}

const char *greet(void) {
    return "Hello from C";
}
