#include <stdint.h>
#include <stddef.h>

typedef struct Vec2 {
    float x;
    float y;
} Vec2;

#define VEC2_ZERO 0

typedef struct Grid {
    float cells[2][2];
    int size[3];
} Grid;

typedef struct Box {
    int id;
    Vec2 corner;
} Box;

#define GRID_START ((Grid){ {{1, 0}, {0, 1.5f}}, {1, 2, -3} })
#define BOX_START ((Box){ 7, {2.5f, -4} })
#define NOT_A_VALUE { 1, 2 }
#define NEEDS_A_LOCAL ((Vec2){ missing_name, 1 })

Vec2 vec2_add(Vec2 a, Vec2 b);
void vec2_scale(Vec2 *v, float k);
const char *greet(void);
