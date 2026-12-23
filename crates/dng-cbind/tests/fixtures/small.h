typedef _Bool bool;
typedef __SIZE_TYPE__ size_t;
typedef signed char int8_t; typedef short int16_t; typedef unsigned short uint16_t; typedef int int32_t; typedef unsigned int uint32_t; typedef long long int64_t; typedef unsigned long long uint64_t; typedef unsigned char uint8_t;

typedef struct Vec2 { float x; float y; } Vec2;
typedef struct { int w; int h; } Size;
struct Tagged { double d; };
typedef struct Handle Handle;
struct Db;
typedef enum { RED = 0, GREEN = 1, NEG = -3 } ColorKind;
enum Flags { FLAG_A = 1, FLAG_B = 4 };
typedef unsigned int Key;
typedef void (*Callback)(int code);

typedef struct Ints {
    char c; signed char sc; unsigned char uc;
    short s; unsigned short us;
    int i; unsigned int ui;
    long l; unsigned long ul;
    long long ll; unsigned long long ull;
    int8_t i8; uint16_t u16; int32_t i32; uint64_t u64;
    size_t sz; long long pd; bool b; float f; double d;
} Ints;

typedef struct Mixed {
    int count;
    float data[4];
    union { int i; float f; } u;
    Callback cb;
    int ref;
    Vec2 *pts;
    const char *name;
} Mixed;

void init(int width, int height, const char *title);
const char *get_name(int id);
char *dup_name(const char *s);
bool is_ready(void);
void move_vec(Vec2 *v, const Vec2 *by);
void use_size(Size s, Size *out);
void *alloc(size_t n);
void take_handle(Handle *h);
struct Db *db_open(const char *path);
int db_close(struct Db *db);
void list_names(char **names, int count);
void set_cb(Callback cb);
void log_msg(int level, const char *fmt, ...);
static inline int sq(int x) { return x * x; }
void match(int x);
void params(int type, int in, float self);
unsigned long ulong_fn(long a, long long b, size_t c);
long double ld_fn(long double x);
Key get_key(void);
ColorKind get_kind(enum Flags f);
void use_mixed(Mixed *m);
void _hidden(void);
uint8_t *bytes(void);
int8_t small_ret(int16_t a, uint32_t b, int64_t c);

#define MAX_X 42
#define NEG_ONE -1
#define PI_F 3.14159f
#define E_D 2.718
#define NAME "abc"
#define ORIGIN (Vec2){ 1.0f, 2.0f }
#define ORIGIN2 (Vec2){ .x = 3.0f, .y = -4.5f }
#define SQ(x) ((x)*(x))
#define HEXV 0xFF
#define BIGU 4000000000u
#define _PRIVATE 1
#define as 5
void unnamed(int, float);
union U { int i; float f; };
void take_union(union U u);
typedef struct OnlyArr { int a[2]; } OnlyArr;
struct _Priv { int x; };
int Tagged(void);
const unsigned char *ustr(const unsigned char *s);
void *const_void(const void *p);
typedef struct Matrix { float m[16]; } Matrix;
typedef struct Rig { Matrix mats[2]; char tag[32]; Vec2 grid[3][2]; int *ptrs[2]; Size sz[2]; } Rig;
typedef union { int i; float f; } Num;
typedef struct HasNum { Num n; int k; } HasNum;
void use_rig(Rig *r);
void use_num(Num n);
typedef __builtin_va_list va_list;
void vlog(const char *fmt, va_list ap);
typedef void (*VCallback)(const char *fmt, va_list ap);
void set_vcb(VCallback cb);
void on_event(void (*cb)(int code, const char *msg));
int sort_with(int (*cmp)(const void *a, const void *b), Vec2 *items, int n);
typedef void (*AudioCb)(void *data, unsigned int frames);
void set_audio(int h, AudioCb cb);
void pair_cb(void (*cb)(Vec2 v, Vec2 *p, long double x));
typedef struct _iobuf FILE;
void log_to(FILE *f, const char *msg);
typedef struct Sys { int fd; Size size; } Sys;
void use_sys(Sys *s);

/* integer macro expressions */
#define M_MASK (0xF0u | 0x0Fu)
#define M_SHIFT (1 << 4)
#define M_SUM (3 + 4)
#define M_REF (M_SUM * 2 - 1)
#define M_CAST ((int)5)
#define M_CHAR 'a'
#define M_NEG (-(2 + 3))
#define M_NOT (~0xF0u & 0xFFu)
