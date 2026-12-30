#include "shapes.hpp"
#include <stdexcept>

namespace geo {
static int living = 0;

Shape::Shape(std::string name) : name_(std::move(name)) { living++; }
Shape::~Shape() { living--; }
void Shape::rename(const std::string& name) {
    if (name.empty()) throw std::invalid_argument("tên rỗng");
    name_ = name;
}
int Shape::alive() noexcept { return living; }

Square::Square(double side) : Square(side, "square") {}
Square::Square(double side, std::string name) : Shape(std::move(name)), side_(side) {
    if (side < 0) throw std::out_of_range("cạnh âm");
}
double Square::area() const { return side_ * side_; }
void Square::grow(double by) { side_ += by; }
void Square::grow(int times, double by) { side_ += times * by; }
std::vector<double> Square::sides() const { return {side_, side_, side_, side_}; }
Square Square::doubled() const {
    Square copy(side_ * 2, name() + "x2");
    return copy;
}

std::unique_ptr<Token> make_token(int id) {
    std::unique_ptr<Token> made(new Token());
    made->id = id;
    return made;
}
int spend(std::unique_ptr<Token> token) { return token ? token->id : -1; }

double total_area(const Shape& a, const Shape& b) { return a.area() + b.area(); }
Point middle(const Point& a, const Point& b) noexcept { return {(a.x + b.x) / 2, (a.y + b.y) / 2}; }
void shift(Point& p, int dx) { p.x += dx; }
Segment join(Point from, Point to, Color color) { return {from, to, color}; }
int64_t parse(std::string_view text) { return std::stoll(std::string(text)); }
std::vector<int32_t> squares(int count) {
    std::vector<int32_t> all;
    for (int i = 1; i <= count; i++) all.push_back(i * i);
    return all;
}
double sum(const std::vector<double>& all) {
    double total = 0;
    for (double d : all) total += d;
    return total;
}
std::string repeat(const std::string& text, size_t times) {
    std::string out;
    while (times--) out += text;
    return out;
}
std::string with_zero() { return std::string("a\0b", 3); }
Kind next(Kind kind) { return kind == Kind::Round ? Kind::Flat : Kind::Spiky; }
bool same(const char* a, const char* b) { return std::string(a) == b; }
unsigned char first(char c) { return static_cast<unsigned char>(c); }
void odd_throw() { throw 7; }
int count_words(const std::map<std::string, int>& words) { return static_cast<int>(words.size()); }
void each(std::function<void(int)> call) { call(1); }
}

namespace other {
int64_t parse(int value) { return value * 2; }
}

int plain(int a, int b) { return a + b; }
