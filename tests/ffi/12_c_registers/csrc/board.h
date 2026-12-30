#pragma once
#include <stdint.h>

typedef struct Control { volatile uint32_t enable : 1, speed : 7; } Control;
#pragma pack(push, 1)
typedef struct Frame { uint8_t kind; uint32_t length; uint16_t ports[3]; } Frame;
#pragma pack(pop)
typedef struct Point { int x, y; } Point;

extern volatile uint32_t interrupts;
Control *control(void);
Frame *frame(void);
Point *point(void);
void point_move(Point *p, int by);
