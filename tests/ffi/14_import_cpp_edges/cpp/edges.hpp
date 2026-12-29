#pragma once
#define HIDDEN "hidden.hpp"
#include HIDDEN
#include <cstdint>
#include <cstdio>
#include <memory>
#include <string>
#include <utility>
#include <vector>
#if defined(__ARM_NEON) && defined(__x86_64__)
#include <arm_neon.h>
#endif
#if !defined(__ARM_NEON) && defined(__aarch64__)
#include <immintrin.h>
#endif

class Counted {
public:
    Counted() { ++alive; }
    ~Counted() { --alive; }
    int get() const { return 5; }
    static int left() noexcept { return alive; }

private:
    static inline int alive = 0;
};
inline int peek(const std::unique_ptr<Counted>& p) { return p ? p->get() : -1; }

class Cell {
public:
    int& at(int) { return value; }
    const int& at(int) const { return other; }
    int which() { return 10; }
    int which() const { return 20; }

private:
    int value = 1;
    int other = 2;
};

struct Holder {
    union {
        int whole;
        float part;
    };
    int tag = 4;
    int read_tag() const { return tag; }
};

#pragma pack(push, 1)
struct Packed {
    char c;
    int i;
};
#pragma pack(pop)
inline int packed_sum(const Packed& p) { return p.c + p.i; }

struct Wide {
    alignas(16) int x;
    int y, z, w;
};
inline int wide_sum(const Wide& w) { return w.x + w.w; }

struct Base {
    virtual ~Base() {}
    int base() const { return 3; }
};
struct Middle : Base {};
struct Twice : Middle, Base {
    int own() const { return 6; }
};

struct Maker {
    int id = 1;
    static int make() { return 100; }
    Maker() {}
};
inline int Maker_make() { return 200; }
namespace c {
namespace d {
inline int f(int x) { return x + 1; }
}
}
namespace c_d {
inline int f(int x) { return x + 2; }
}
struct Config {
    int a;
};
inline int Config(int x) { return x; }

struct Result {
    int code;
};
inline struct Result result_of(int code) { return {code}; }
inline int panic(int x) { return x; }
inline int range(int x) { return x; }
inline std::vector<int> firsts(int count) { return std::vector<int>(static_cast<size_t>(count), 8); }
inline int length(const std::string& text) { return static_cast<int>(text.size()); }

struct Limits {
    int restrict_(int restrict) const { return restrict; }
};

enum Flags { None = 0, High = 0x80000000u };
enum Huge { Far = 1LL << 40 };
enum Below : char { Minus = static_cast<char>(-1), Least = static_cast<char>(-128) };
enum Floor : int64_t { Bottom = INT64_MIN };
enum Color { Red, Green, Blue };
inline int color_index(Color c) {
    switch (c) {
    case Red: return 10;
    case Green: return 11;
    case Blue: return 12;
    }
    return 13;
}

class Outer {
    struct Secret {
        int a;
    };

public:
    struct Open {
        int a;
    };
    int open(Open o) const { return o.a; }
};

inline int moved(int&& x) { return x + 1; }
inline int moved(const std::string& s) { return static_cast<int>(s.size()); }
