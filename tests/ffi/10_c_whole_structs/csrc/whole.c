#include "whole.h"

Packet packet_make(int size) { Packet p = { 'p', size }; return p; }
int packet_size(Packet p) { return p.size; }
void packet_grow(Packet *p, int by) { p->size += by; }

Flags flags_make(int level) { Flags f = { 1, (unsigned)level }; return f; }
int flags_level(Flags f) { return f.ready ? (int)f.level : -1; }

Wide *wide_shared(void) { static Wide w = { 10, 20 }; return &w; }
int wide_second(const Wide *w) { return w->second; }
