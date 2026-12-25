#include "words.h"

uint32_t checksum(const char *text) {
    uint32_t sum = 0;
    while (*text) sum = sum * 31 + (unsigned char)*text++;
    return sum;
}
