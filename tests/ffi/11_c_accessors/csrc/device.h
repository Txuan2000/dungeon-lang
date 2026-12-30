#pragma once
#include <stdbool.h>
#include <stdint.h>

typedef enum { MODE_IDLE, MODE_BUSY, MODE_DONE } Mode;
typedef struct Point { int x, y; } Point;
typedef struct Flags {
    unsigned ready : 1;
    int delta : 5;
    bool on : 1;
    Mode mode : 2;
    unsigned revision : 4;
    uint64_t serial : 40;
    unsigned : 3;
    int plain;
    Point at;
    float ratios[3];
    const char *label;
} Flags;
Flags flags_make(int delta);
Flags *flags_shared(void);
int flags_total(Flags f);

#pragma pack(push, 1)
typedef struct Packet {
    uint8_t kind;
    uint32_t length;
    uint16_t ports[3];
    double weight;
    int fixed;
    Point at;
    uint8_t grid[2][3];
    int16_t cells[2][3];
} Packet;
#pragma pack(pop)
int packet_sum(const Packet *p);
Packet *packet_shared(void);
void packet_grow(Packet *p, int by);

typedef union Register {
    uint32_t raw;
    struct { uint32_t enable : 1, speed : 7; };
    struct { uint32_t low : 16, high : 16; } half;
} Register;
uint32_t register_raw(Register r);

typedef struct Holder { Register reg; Flags flags; int after; } Holder;
Holder holder_make(void);

typedef struct Event {
    enum { KEY = 1, MOUSE } kind;
    union { int key; struct { short x, y; } mouse; } data;
    union { int code; struct { short low, high; }; };
    struct { int deep; struct { int id; } inner; } slots[2];
    int match;
} Event;
Event event_key(int key);
int event_slot(Event e, int i);

typedef struct Timer { volatile uint32_t ticks; volatile int history[4]; int id; } Timer;
Timer *timer_shared(void);

typedef struct Chip { const unsigned id : 6; unsigned level : 4; const int pins[2]; int uses; } Chip;
Chip *chip_shared(void);

typedef struct Wide { _Alignas(64) int first; int second; } Wide;
Wide *wide_shared(void);

extern volatile int interrupts;
extern const volatile int status;
extern volatile int matrix[2][3];
extern volatile Point cursor;
void tick(void);
