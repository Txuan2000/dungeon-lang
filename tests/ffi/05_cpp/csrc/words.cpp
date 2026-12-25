#include "words.h"

#include <map>
#include <new>
#include <stdexcept>
#include <string>

struct Words {
    std::map<std::string, int32_t> counts;
    std::string joined;

    void add(const std::string &word) {
        if (word.empty()) throw std::invalid_argument("empty word");
        ++counts[word];
    }
};

Words *words_new(void) noexcept {
    return new (std::nothrow) Words();
}

void words_free(Words *w) noexcept {
    delete w;
}

int32_t words_add(Words *w, const char *word) noexcept {
    try {
        w->add(word);
        return 0;
    } catch (const std::invalid_argument &) {
        return 1;
    } catch (...) {
        return 2;
    }
}

int32_t words_count(const Words *w, const char *word) noexcept {
    try {
        auto it = w->counts.find(word);
        return it == w->counts.end() ? 0 : it->second;
    } catch (...) {
        return -1;
    }
}

const char *words_joined(Words *w) noexcept {
    try {
        w->joined.clear();
        for (const auto &[word, count] : w->counts) w->joined += word + "=" + std::to_string(count) + ";";
        return w->joined.c_str();
    } catch (...) {
        return "";
    }
}
