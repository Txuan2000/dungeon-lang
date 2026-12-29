#pragma once
#include <map>
#include <string>

namespace cf {
class Box {
public:
    Box(int v) : v_(v) {}
    int get() const { return v_; }
    int open = 1;

private:
    int v_;
};

int twice(int v);
int words(const std::map<std::string, int>& all);
}
