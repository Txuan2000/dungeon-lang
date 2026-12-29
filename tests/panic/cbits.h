#ifndef CBITS_H
#define CBITS_H
typedef struct Bits { unsigned level : 3; int delta : 4; } Bits;
typedef struct Timer { volatile int history[4]; int id; } Timer;
#pragma pack(push, 1)
typedef struct Packet { char kind; short ports[3]; } Packet;
#pragma pack(pop)
#endif
