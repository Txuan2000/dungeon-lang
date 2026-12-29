#include "gaps.h"

int counter = 5;
const int limit = 99;
int table[4] = { 1, 2, 3, 4 };
int grid[2][3] = { { 1, 2, 3 }, { 4, 5, 6 } };
int open_table[] = { 7, 8, 9 };
const char *title = "gaps";
const char *const names[3] = { "one", "two", "three" };
_Thread_local int per_thread = 40;
Point origin = { 3, 4 };

int counter_seen_by_c(void) { return counter; }

int sum_grid(int m[2][3]) {
    int s = 0;
    for (int i = 0; i < 2; i++)
        for (int j = 0; j < 3; j++) s += m[i][j];
    return s;
}
void scale_grid(int m[2][3], int by) {
    for (int i = 0; i < 2; i++)
        for (int j = 0; j < 3; j++) m[i][j] *= by;
}
int (*grid_row(int i))[3] { return &grid[i]; }
int first_letters(const char words[][8], int n) {
    int s = 0;
    for (int i = 0; i < n; i++) s = s * 256 + words[i][0];
    return s;
}

void set_flag(volatile int *p, int v) { *p = v; }
int get_flag(const volatile int *p) { return *p; }

int match(int value) { return value + 1; }
