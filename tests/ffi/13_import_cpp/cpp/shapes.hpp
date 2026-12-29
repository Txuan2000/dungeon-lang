#pragma once
#include "geo/base.hpp"
#include <functional>
#include <map>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

namespace geo {
class Shape {
public:
    explicit Shape(std::string name);
    virtual ~Shape();
    virtual double area() const = 0;
    const std::string& name() const noexcept { return name_; }
    void rename(const std::string& name);
    static int alive() noexcept;

private:
    std::string name_;
};

class Square : public Shape {
public:
    explicit Square(double side);
    Square(double side, std::string name);
    double area() const override;
    void grow(double by);
    void grow(int times, double by);
    std::vector<double> sides() const;
    Square doubled() const;

private:
    double side_;
};

class Token {
public:
    Token(const Token&) = delete;
    int id = 3;
    int number() const { return id; }

private:
    Token() = default;
    friend std::unique_ptr<Token> make_token(int id);
};

std::unique_ptr<Token> make_token(int id);
int spend(std::unique_ptr<Token> token);
Token peek_token();

double total_area(const Shape& a, const Shape& b);
Point middle(const Point& a, const Point& b) noexcept;
void shift(Point& p, int dx);
Segment join(Point from, Point to, Color color);
int64_t parse(std::string_view text);
std::vector<int32_t> squares(int count);
double sum(const std::vector<double>& all);
std::string repeat(const std::string& text, size_t times);
std::string with_zero();
Kind next(Kind kind);
bool same(const char* a, const char* b);
unsigned char first(char c);
void odd_throw();
int count_words(const std::map<std::string, int>& words);
void each(std::function<void(int)> call);
template <class T> T biggest(T a, T b) { return a > b ? a : b; }
}

namespace other {
int64_t parse(int value);
}

int plain(int a, int b = 2);
