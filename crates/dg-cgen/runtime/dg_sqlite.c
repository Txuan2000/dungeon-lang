#ifndef _WIN32
#define _POSIX_C_SOURCE 200809L
#endif
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#else
#include <time.h>
#endif
#include "sqlite3.h"

typedef struct { unsigned char* p; size_t len, cap; int full; } dgs_buf;
typedef struct { dgs_buf cells, floats, bytes; } dgs_values;

static void dgs_put(dgs_buf* b, const void* p, size_t n) {
    if (b->full || n == 0) return;
    if (b->cap - b->len < n) {
        size_t cap = b->cap + b->cap / 2 + n + 64;
        unsigned char* more = (unsigned char*)realloc(b->p, cap);
        if (!more) { b->full = 1; return; }
        b->p = more;
        b->cap = cap;
    }
    memcpy(b->p + b->len, p, n);
    b->len += n;
}

static void dgs_cell(dgs_values* out, int64_t kind, int64_t value) {
    int64_t two[2] = { kind, value };
    dgs_put(&out->cells, two, sizeof two);
}

static int dgs_bind(sqlite3_stmt* st, int n, const dgs_values* in) {
    const int64_t* cells = (const int64_t*)in->cells.p;
    size_t at = 0, floats = in->floats.len / sizeof(double);
    if (in->cells.len != (size_t)n * 2 * sizeof *cells) return SQLITE_MISUSE;
    for (int i = 0; i < n; i++) {
        int64_t kind = cells[2 * i], v = cells[2 * i + 1];
        int rc = SQLITE_MISUSE;
        if (kind == 0) rc = sqlite3_bind_null(st, i + 1);
        else if (kind == 1) rc = sqlite3_bind_int64(st, i + 1, v);
        else if (kind == 2 && v >= 0 && (uint64_t)v < floats) rc = sqlite3_bind_double(st, i + 1, ((const double*)in->floats.p)[v]);
        else if ((kind == 3 || kind == 4) && v >= 0 && (uint64_t)v <= in->bytes.len - at) {
            const char* data = v ? (const char*)in->bytes.p + at : "";
            rc = kind == 3 ? sqlite3_bind_text64(st, i + 1, data, (sqlite3_uint64)v, SQLITE_STATIC, SQLITE_UTF8) : sqlite3_bind_blob64(st, i + 1, data, (sqlite3_uint64)v, SQLITE_STATIC);
            at += (size_t)v;
        }
        if (rc != SQLITE_OK) return rc;
    }
    return SQLITE_OK;
}

static void dgs_row(sqlite3_stmt* st, int columns, dgs_values* out) {
    for (int i = 0; i < columns; i++) {
        int type = sqlite3_column_type(st, i);
        if (type == SQLITE_INTEGER) dgs_cell(out, 1, sqlite3_column_int64(st, i));
        else if (type == SQLITE_FLOAT) {
            double d = sqlite3_column_double(st, i);
            dgs_cell(out, 2, (int64_t)(out->floats.len / sizeof d));
            dgs_put(&out->floats, &d, sizeof d);
        } else if (type == SQLITE_TEXT || type == SQLITE_BLOB) {
            const void* data = type == SQLITE_TEXT ? (const void*)sqlite3_column_text(st, i) : sqlite3_column_blob(st, i);
            int n = sqlite3_column_bytes(st, i);
            if (n > 0 && !data) { out->bytes.full = 1; return; }
            dgs_cell(out, type == SQLITE_TEXT ? 3 : 4, n);
            dgs_put(&out->bytes, data, (size_t)n);
        } else dgs_cell(out, 0, 0);
    }
}

static int dgs_full(const dgs_values* v) { return v->cells.full || v->floats.full || v->bytes.full; }

void dgs_free(dgs_values* v) {
    free(v->cells.p);
    free(v->floats.p);
    free(v->bytes.p);
    memset(v, 0, sizeof *v);
}

static char* dgs_text(const char* p) {
    size_t n = strlen(p) + 1;
    char* s = (char*)malloc(n);
    if (s) memcpy(s, p, n);
    return s;
}

static int64_t dgs_now_ms(void) {
#ifdef _WIN32
    return (int64_t)GetTickCount64();
#else
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
#endif
}

enum { DGS_GIVE_UP_MS = 5000, DGS_STARVED_MS = 500, DGS_FILES = 64 };
static atomic_int dgs_starved[DGS_FILES];
static _Thread_local atomic_int* dgs_starved_here;

static atomic_int* dgs_starved_on(sqlite3* c) {
    const char* path = sqlite3_db_filename(c, "main");
    uint32_t h = 2166136261u;
    while (path && *path) h = (h ^ (unsigned char)*path++) * 16777619u;
    return &dgs_starved[h % DGS_FILES];
}

static int dgs_wait_for_lock(void* starved, int earlier_tries) {
    static _Thread_local int64_t since;
    if (earlier_tries == 0) since = dgs_now_ms();
    int64_t waited = dgs_now_ms() - since;
    if (waited >= DGS_GIVE_UP_MS) return 0;
    if (waited >= DGS_STARVED_MS && !dgs_starved_here) {
        dgs_starved_here = (atomic_int*)starved;
        atomic_fetch_add(dgs_starved_here, 1);
    }
    sqlite3_sleep(1);
    return 1;
}

static void dgs_statement_ended(sqlite3* c, int wrote) {
    if (dgs_starved_here) {
        atomic_fetch_sub(dgs_starved_here, 1);
        dgs_starved_here = NULL;
    }
    if (!wrote || !sqlite3_get_autocommit(c)) return;
    atomic_int* starved = dgs_starved_on(c);
    for (int i = 0; i < 4 && atomic_load(starved) > 0; i++) sqlite3_sleep(1);
}

int dgs_open(const char* path, void** db, char** why) {
    sqlite3* c = NULL;
    int rc = sqlite3_open_v2(path, &c, SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_FULLMUTEX, NULL);
    if (rc == SQLITE_OK) rc = sqlite3_extended_result_codes(c, 1);
    if (rc == SQLITE_OK) rc = sqlite3_busy_handler(c, dgs_wait_for_lock, dgs_starved_on(c));
    if (rc == SQLITE_OK) rc = sqlite3_db_config(c, SQLITE_DBCONFIG_DEFENSIVE, 1, (int*)NULL);
    if (rc == SQLITE_OK) rc = sqlite3_db_config(c, SQLITE_DBCONFIG_TRUSTED_SCHEMA, 0, (int*)NULL);
    if (rc == SQLITE_OK) { *db = c; return 0; }
    *why = dgs_text(c ? sqlite3_errmsg(c) : sqlite3_errstr(rc));
    sqlite3_close_v2(c);
    return rc;
}

void dgs_close(void* db) { sqlite3_close_v2((sqlite3*)db); }

int dgs_query(void* db, const char* sql, const dgs_values* in, dgs_values* out, int64_t* columns, char** why) {
    sqlite3* c = (sqlite3*)db;
    sqlite3_stmt* st = NULL;
    const char* tail = NULL;
    const char* wrong = NULL;
    int64_t given = (int64_t)(in->cells.len / (2 * sizeof(int64_t)));
    sqlite3_mutex_enter(sqlite3_db_mutex(c));
    int rc = sqlite3_prepare_v2(c, sql, -1, &st, &tail);
    if (rc == SQLITE_OK) {
        while (*tail == ' ' || *tail == '\n' || *tail == '\r' || *tail == '\t' || *tail == ';') tail++;
        if (!st) wrong = "câu lệnh rỗng";
        else if (*tail) wrong = "query() chỉ chạy một câu lệnh; dùng script() cho nhiều câu";
        else if (given != sqlite3_bind_parameter_count(st)) wrong = "số giá trị không khớp số dấu ? trong câu lệnh";
        rc = wrong ? SQLITE_MISUSE : dgs_bind(st, (int)given, in);
    }
    if (rc == SQLITE_OK) {
        int n = sqlite3_column_count(st);
        *columns = n;
        while ((rc = sqlite3_step(st)) == SQLITE_ROW && !dgs_full(out)) dgs_row(st, n, out);
        rc = dgs_full(out) ? SQLITE_NOMEM : rc == SQLITE_DONE ? SQLITE_OK : rc;
    }
    if (rc != SQLITE_OK) *why = dgs_text(wrong ? wrong : dgs_full(out) ? sqlite3_errstr(rc) : sqlite3_errmsg(c));
    int wrote = st && !sqlite3_stmt_readonly(st);
    sqlite3_finalize(st);
    dgs_statement_ended(c, wrote);
    sqlite3_mutex_leave(sqlite3_db_mutex(c));
    if (rc != SQLITE_OK) dgs_free(out);
    return rc;
}

int dgs_script(void* db, const char* sql, char** why) {
    sqlite3* c = (sqlite3*)db;
    char* e = NULL;
    sqlite3_mutex_enter(sqlite3_db_mutex(c));
    int rc = sqlite3_exec(c, sql, NULL, NULL, &e);
    dgs_statement_ended(c, 1);
    sqlite3_mutex_leave(sqlite3_db_mutex(c));
    if (rc != SQLITE_OK) *why = dgs_text(e ? e : sqlite3_errstr(rc));
    sqlite3_free(e);
    return rc;
}

int64_t dgs_changes(void* db) { return sqlite3_changes64((sqlite3*)db); }
int64_t dgs_last_id(void* db) { return sqlite3_last_insert_rowid((sqlite3*)db); }
