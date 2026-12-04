#include "counter.h"

static int32_t count = 0;

int32_t counter_add(int32_t amount) {
    count += amount;
    return count;
}

int32_t counter_get(void) {
    return count;
}
