#include "board.h"

volatile uint32_t interrupts = 3;
static Control the_control = {.speed = 100};
static Frame the_frame = {.length = 7, .ports = {1, 2, 3}};
static Point the_point = {1, 2};

Control *control(void) { return &the_control; }
Frame *frame(void) { return &the_frame; }
Point *point(void) { return &the_point; }
void point_move(Point *p, int by) { p->x += by; }
