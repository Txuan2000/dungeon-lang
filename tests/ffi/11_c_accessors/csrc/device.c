#include "device.h"

volatile int interrupts = 5;
const volatile int status = 77;
volatile int matrix[2][3] = {{1, 2, 3}, {4, 5, 6}};
volatile Point cursor = {10, 20};

static Flags shared_flags = {.ready = 1, .delta = -3, .revision = 9};
static Packet shared_packet = {.kind = 1, .length = 100, .fixed = 4};
static Timer shared_timer = {.ticks = 1, .history = {1, 2, 3, 4}, .id = 6};
static Chip shared_chip = {.id = 33, .level = 2, .pins = {8, 9}, .uses = 1};
static Wide shared_wide = {.first = 11, .second = 12};

Flags flags_make(int delta) {
    Flags f = {.ready = 1, .delta = delta, .on = true, .mode = MODE_DONE, .revision = 6, .serial = 1ull << 39, .plain = 42, .at = {3, 4}, .ratios = {0.5f, 1.5f, 2.5f}, .label = "xin chào"};
    return f;
}
Flags *flags_shared(void) { return &shared_flags; }
int flags_total(Flags f) { return (int)f.ready + f.delta + f.on + (int)f.mode + f.plain + f.at.x + f.at.y; }

int packet_sum(const Packet *p) {
    int total = p->kind + (int)p->length + (int)p->weight + p->fixed + p->at.x + p->at.y;
    for (int i = 0; i < 3; i++) total += p->ports[i] + p->cells[1][i] + p->grid[1][i];
    return total;
}
Packet *packet_shared(void) { return &shared_packet; }
void packet_grow(Packet *p, int by) { p->length += (uint32_t)by; }

uint32_t register_raw(Register r) { return r.raw; }
Holder holder_make(void) {
    Holder h = {.reg = {.raw = 0x00020005u}, .flags = flags_make(1), .after = 8};
    return h;
}

Event event_key(int key) {
    Event e = {.kind = KEY, .data = {.key = key}, .code = 0x00070003, .match = 31};
    e.slots[1].deep = 5;
    e.slots[1].inner.id = 6;
    return e;
}
int event_slot(Event e, int i) { return e.slots[i].deep * 10 + e.slots[i].inner.id; }

Timer *timer_shared(void) { return &shared_timer; }
Chip *chip_shared(void) { return &shared_chip; }
Wide *wide_shared(void) { return &shared_wide; }
void tick(void) { interrupts++; shared_timer.ticks++; }
