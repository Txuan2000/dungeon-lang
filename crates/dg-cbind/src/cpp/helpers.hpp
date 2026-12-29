#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <stdexcept>
#include <string>
#include <string_view>
#include <type_traits>
#include <utility>
#include <vector>
#if defined(__wasm__)
#define DGCPP_TLS
#else
#define DGCPP_TLS thread_local
#endif
namespace {
DGCPP_TLS bool dgcpp_failed;
DGCPP_TLS std::string dgcpp_why, dgcpp_text;
DGCPP_TLS int64_t dgcpp_items;
[[noreturn]] void dgcpp_die(const char* why) {
    std::fflush(stdout);
    std::fprintf(stderr, "panic: %s\n", why);
    std::fflush(stderr);
    std::_Exit(101);
}
[[maybe_unused]] void dgcpp_fail(const char* why) noexcept {
    dgcpp_failed = true;
    dgcpp_why = why ? why : "";
}
[[noreturn]] void dgcpp_refuse(const char* why) {
#if defined(__cpp_exceptions)
    throw std::invalid_argument(why);
#else
    dgcpp_die(why);
#endif
}
template <class T> T& dgcpp_ref(T* p) {
    if (!p) dgcpp_refuse("tham chiếu C++ nhận con trỏ null");
    return *p;
}
template <class E, class V> E dgcpp_enum(V value, int64_t least, int64_t most) {
    int64_t wide = static_cast<int64_t>(value);
    if (wide < least || wide > most) dgcpp_refuse("giá trị ngoài phạm vi của enum C++");
    return static_cast<E>(value);
}
template <class To, class From> To dgcpp_number(From from) {
    static_assert(std::is_arithmetic<From>::value && sizeof(To) == sizeof(From), "number");
    static_assert(std::is_floating_point<To>::value == std::is_floating_point<From>::value, "number");
    static_assert(std::is_signed<To>::value == std::is_signed<From>::value, "number");
    return static_cast<To>(from);
}
template <class To, class From> To dgcpp_same(const From& from) {
    static_assert(sizeof(To) == sizeof(From) && alignof(To) == alignof(From), "layout");
    static_assert(std::is_trivially_copyable<From>::value && std::is_trivially_copyable<To>::value, "layout");
    To to;
    std::memcpy(static_cast<void*>(&to), &from, sizeof to);
    return to;
}
[[maybe_unused]] const char* dgcpp_give(std::string text) {
    if (text.find('\0') != std::string::npos) dgcpp_refuse("chuỗi C++ có byte 0");
    dgcpp_text = std::move(text);
    return dgcpp_text.c_str();
}
template <class T> T* dgcpp_give_items(std::vector<T> items) {
    static DGCPP_TLS std::vector<T> kept;
    kept = std::move(items);
    dgcpp_items = static_cast<int64_t>(kept.size());
    return kept.data();
}
}
#if defined(__cpp_exceptions)
#define DGCPP_TRY dgcpp_failed = false; try {
#define DGCPP_CATCH(answer) } catch (const std::exception& e) { answer(e.what()); } catch (...) { answer("ngoại lệ C++ không rõ kiểu"); }
#else
#define DGCPP_TRY dgcpp_failed = false; {
#define DGCPP_CATCH(answer) }
#endif
