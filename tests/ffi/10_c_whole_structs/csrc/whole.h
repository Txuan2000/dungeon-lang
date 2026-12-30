#pragma once

#pragma pack(push, 1)
typedef struct Packet { char kind; int size; } Packet;
#pragma pack(pop)
Packet packet_make(int size);
int packet_size(Packet p);
void packet_grow(Packet *p, int by);

typedef struct Flags { unsigned ready : 1; unsigned level : 5; } Flags;
Flags flags_make(int level);
int flags_level(Flags f);

typedef struct Wide { _Alignas(64) int first; int second; } Wide;
Wide *wide_shared(void);
int wide_second(const Wide *w);
