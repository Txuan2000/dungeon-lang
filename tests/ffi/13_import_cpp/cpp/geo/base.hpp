#pragma once
#include <cstdint>

namespace geo {
enum class Kind : uint8_t { Round, Flat = 5, Spiky };
enum Color { RED, GREEN = 7, BLUE };

struct Point {
    int x;
    double y;
};

struct Segment {
    Point from;
    Point to;
    Color color;
};
}
