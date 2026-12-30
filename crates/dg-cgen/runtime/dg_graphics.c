#include <math.h>
#include <stdatomic.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef __APPLE__
#include <pthread.h>
#endif
#define GLAD_GL_IMPLEMENTATION
#include "glad/gl.h"
#define GLFW_INCLUDE_NONE
#include "GLFW/glfw3.h"

enum { DGG_VERTICES = 6144, DGG_ARC = 128, DGG_TYPED = 64, DGG_SIDE = 16384 };

typedef struct { float x, y, u, v; uint8_t color[4]; } dgg_vertex;
typedef struct { GLuint name; int w, h; uint32_t gen; } dgg_texture;
typedef struct { float x, y; } dgg_point;

static struct {
    GLFWwindow* window;
    GLuint program, array, buffer, bound;
    GLint view;
    int w, h, pixels_w, pixels_h, largest;
    double now, step, wheel;
    int count, typed_from, typed_to;
    uint32_t typed[DGG_TYPED];
    uint8_t key_down[GLFW_KEY_LAST + 1], key_hit[GLFW_KEY_LAST + 1];
    uint8_t button_down[GLFW_MOUSE_BUTTON_LAST + 1], button_hit[GLFW_MOUSE_BUTTON_LAST + 1];
    dgg_vertex vertices[DGG_VERTICES];
} g;

static dgg_texture* dgg_textures;
static uint32_t dgg_texture_n;
static _Thread_local char dgg_why[512];
static _Atomic int dgg_taken;
static _Atomic int64_t dgg_live, dgg_owner, dgg_threads, dgg_windows;
static _Thread_local int64_t dgg_thread;

static int64_t dgg_me(void) {
    if (!dgg_thread) dgg_thread = atomic_fetch_add(&dgg_threads, 1) + 1;
    return dgg_thread;
}

static int dgg_mine(int64_t id) { return id != 0 && atomic_load(&dgg_live) == id && atomic_load(&dgg_owner) == dgg_me(); }

static const char* DGG_VERTEX =
    "#version 330 core\n"
    "layout(location=0) in vec2 at; layout(location=1) in vec2 from; layout(location=2) in vec4 tint;\n"
    "uniform vec2 view; out vec2 uv; out vec4 color;\n"
    "void main() { uv = from; color = tint; gl_Position = vec4(at.x / view.x * 2.0 - 1.0, 1.0 - at.y / view.y * 2.0, 0.0, 1.0); }\n";
static const char* DGG_FRAGMENT =
    "#version 330 core\n"
    "in vec2 uv; in vec4 color; uniform sampler2D image; out vec4 result;\n"
    "void main() { vec4 c = texture(image, uv); result = uv.x < 0.0 ? color : color * c; }\n";

static void dgg_on_error(int code, const char* text) {
    (void)code;
    snprintf(dgg_why, sizeof dgg_why, "%s", text ? text : "");
}

static void dgg_on_key(GLFWwindow* w, int key, int scan, int action, int mods) {
    (void)w; (void)scan; (void)mods;
    if (key < 0 || key > GLFW_KEY_LAST) return;
    g.key_down[key] = action != GLFW_RELEASE;
    if (action == GLFW_PRESS) g.key_hit[key] = 1;
}

static void dgg_on_button(GLFWwindow* w, int button, int action, int mods) {
    (void)w; (void)mods;
    if (button < 0 || button > GLFW_MOUSE_BUTTON_LAST) return;
    g.button_down[button] = action == GLFW_PRESS;
    if (action == GLFW_PRESS) g.button_hit[button] = 1;
}

static void dgg_on_char(GLFWwindow* w, unsigned int c) {
    (void)w;
    if (g.typed_to < DGG_TYPED) g.typed[g.typed_to++] = c;
}

static void dgg_on_wheel(GLFWwindow* w, double x, double y) {
    (void)w; (void)x;
    g.wheel += y;
}

static GLuint dgg_shader(GLenum kind, const char* text) {
    GLuint s = glCreateShader(kind);
    GLint ok = 0;
    glShaderSource(s, 1, &text, NULL);
    glCompileShader(s);
    glGetShaderiv(s, GL_COMPILE_STATUS, &ok);
    if (ok) return s;
    glGetShaderInfoLog(s, sizeof dgg_why, NULL, dgg_why);
    glDeleteShader(s);
    return 0;
}

static int dgg_prepare(void) {
    GLuint v = dgg_shader(GL_VERTEX_SHADER, DGG_VERTEX), f = v ? dgg_shader(GL_FRAGMENT_SHADER, DGG_FRAGMENT) : 0;
    GLint ok = 0;
    if (!f) { if (v) glDeleteShader(v); return 0; }
    g.program = glCreateProgram();
    glAttachShader(g.program, v);
    glAttachShader(g.program, f);
    glLinkProgram(g.program);
    glDeleteShader(v);
    glDeleteShader(f);
    glGetProgramiv(g.program, GL_LINK_STATUS, &ok);
    if (!ok) { glGetProgramInfoLog(g.program, sizeof dgg_why, NULL, dgg_why); return 0; }
    g.view = glGetUniformLocation(g.program, "view");
    glGenVertexArrays(1, &g.array);
    glBindVertexArray(g.array);
    glGenBuffers(1, &g.buffer);
    glBindBuffer(GL_ARRAY_BUFFER, g.buffer);
    glBufferData(GL_ARRAY_BUFFER, sizeof g.vertices, NULL, GL_STREAM_DRAW);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, sizeof(dgg_vertex), (void*)offsetof(dgg_vertex, x));
    glVertexAttribPointer(1, 2, GL_FLOAT, GL_FALSE, sizeof(dgg_vertex), (void*)offsetof(dgg_vertex, u));
    glVertexAttribPointer(2, 4, GL_UNSIGNED_BYTE, GL_TRUE, sizeof(dgg_vertex), (void*)offsetof(dgg_vertex, color));
    for (GLuint i = 0; i < 3; i++) glEnableVertexAttribArray(i);
    glUseProgram(g.program);
    glEnable(GL_BLEND);
    glBlendFuncSeparate(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA, GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
    glGetIntegerv(GL_MAX_TEXTURE_SIZE, &g.largest);
    return 1;
}

static void dgg_measure(void) {
    glfwGetWindowSize(g.window, &g.w, &g.h);
    glfwGetFramebufferSize(g.window, &g.pixels_w, &g.pixels_h);
    if (g.w > 0 && g.h > 0) glUniform2f(g.view, (float)g.w, (float)g.h);
    glViewport(0, 0, g.pixels_w, g.pixels_h);
}

static void dgg_shut(void) {
    if (g.window) glfwDestroyWindow(g.window);
    g.window = NULL;
    glfwTerminate();
    atomic_store(&dgg_taken, 0);
}

const char* dgg_open(const char* title, int64_t w, int64_t h, int64_t* id) {
    if (w < 1 || h < 1 || w > DGG_SIDE || h > DGG_SIDE) return "kích thước cửa sổ phải từ 1 tới 16384";
#ifdef __APPLE__
    if (!pthread_main_np()) return "macOS chỉ cho mở cửa sổ từ thread chính";
#endif
    if (atomic_exchange(&dgg_taken, 1)) return "chương trình đang có một cửa sổ khác";
    memset(&g, 0, sizeof g);
    dgg_why[0] = 0;
    glfwSetErrorCallback(dgg_on_error);
    if (!glfwInit()) { atomic_store(&dgg_taken, 0); return dgg_why[0] ? dgg_why : "không khởi động được GLFW"; }
    glfwWindowHint(GLFW_CONTEXT_VERSION_MAJOR, 3);
    glfwWindowHint(GLFW_CONTEXT_VERSION_MINOR, 3);
    glfwWindowHint(GLFW_OPENGL_PROFILE, GLFW_OPENGL_CORE_PROFILE);
    glfwWindowHint(GLFW_OPENGL_FORWARD_COMPAT, GLFW_TRUE);
    glfwWindowHint(GLFW_SAMPLES, 4);
    g.window = glfwCreateWindow((int)w, (int)h, title, NULL, NULL);
    if (!g.window) { dgg_shut(); return dgg_why[0] ? dgg_why : "không tạo được cửa sổ"; }
    glfwMakeContextCurrent(g.window);
    int version = gladLoadGL(glfwGetProcAddress);
    if (version < GLAD_MAKE_VERSION(3, 3)) { dgg_shut(); return "card đồ họa hoặc driver không có OpenGL 3.3"; }
    if (!dgg_prepare()) { dgg_shut(); return dgg_why[0] ? dgg_why : "driver đồ họa không dịch được shader"; }
    glfwSwapInterval(1);
    glfwSetKeyCallback(g.window, dgg_on_key);
    glfwSetMouseButtonCallback(g.window, dgg_on_button);
    glfwSetCharCallback(g.window, dgg_on_char);
    glfwSetScrollCallback(g.window, dgg_on_wheel);
    dgg_measure();
    *id = atomic_fetch_add(&dgg_windows, 1) + 1;
    atomic_store(&dgg_owner, dgg_me());
    atomic_store(&dgg_live, *id);
    return NULL;
}

static void dgg_flush(void) {
    if (g.count == 0) return;
    glBufferData(GL_ARRAY_BUFFER, sizeof g.vertices, NULL, GL_STREAM_DRAW);
    glBufferSubData(GL_ARRAY_BUFFER, 0, (GLsizeiptr)(sizeof g.vertices[0] * (size_t)g.count), g.vertices);
    glDrawArrays(GL_TRIANGLES, 0, g.count);
    g.count = 0;
}

int dgg_close(int64_t id) {
    if (!dgg_mine(id)) return 0;
    for (uint32_t i = 0; i < dgg_texture_n; i++) {
        if (dgg_textures[i].name) { dgg_textures[i].name = 0; dgg_textures[i].gen++; }
    }
    atomic_store(&dgg_live, 0);
    dgg_shut();
    return 1;
}

int dgg_frame(int64_t id) {
    if (!dgg_mine(id)) return -1;
    dgg_flush();
    if (g.now > 0) glfwSwapBuffers(g.window);
    memset(g.key_hit, 0, sizeof g.key_hit);
    memset(g.button_hit, 0, sizeof g.button_hit);
    g.typed_from = g.typed_to = 0;
    g.wheel = 0;
    if (glfwGetWindowAttrib(g.window, GLFW_ICONIFIED)) glfwWaitEventsTimeout(0.1);
    else glfwPollEvents();
    dgg_measure();
    double now = glfwGetTime();
    g.step = g.now > 0 ? now - g.now : 0;
    g.now = now > 0 ? now : 1e-9;
    return !glfwWindowShouldClose(g.window);
}

int dgg_clear(int64_t id, uint32_t rgba) {
    if (!dgg_mine(id)) return 0;
    g.count = 0;
    glClearColor((float)(rgba >> 24) / 255.0f, (float)(rgba >> 16 & 255) / 255.0f, (float)(rgba >> 8 & 255) / 255.0f, (float)(rgba & 255) / 255.0f);
    glClear(GL_COLOR_BUFFER_BIT);
    return 1;
}

static void dgg_put(float x, float y, float u, float v, uint32_t rgba) {
    dgg_vertex* p = &g.vertices[g.count++];
    p->x = x; p->y = y; p->u = u; p->v = v;
    for (int i = 0; i < 4; i++) p->color[i] = (uint8_t)(rgba >> (24 - 8 * i));
}

static void dgg_triangle(dgg_point a, dgg_point b, dgg_point c, uint32_t rgba) {
    if (g.count + 3 > DGG_VERTICES) dgg_flush();
    dgg_put(a.x, a.y, -1, -1, rgba);
    dgg_put(b.x, b.y, -1, -1, rgba);
    dgg_put(c.x, c.y, -1, -1, rgba);
}

static void dgg_four(dgg_point a, dgg_point b, dgg_point c, dgg_point d, uint32_t rgba) {
    dgg_triangle(a, b, c, rgba);
    dgg_triangle(a, c, d, rgba);
}

static int dgg_quarter(float r) {
    int n = 2 + (int)(1.2f * sqrtf(r));
    return n > DGG_ARC ? DGG_ARC : n;
}

static dgg_point dgg_corner(const float* v, float r, int i, int quarter) {
    int side = i / (quarter + 1), step = i % (quarter + 1);
    float turn = ((float)side + (float)step / (float)quarter) * 1.57079632679f;
    float x = side == 0 || side == 3 ? v[0] + v[2] - r : v[0] + r, y = side < 2 ? v[1] + v[3] - r : v[1] + r;
    dgg_point p = { x + r * cosf(turn), y + r * sinf(turn) };
    return p;
}

static float dgg_radius(float r, float w, float h) {
    float most = (w < h ? w : h) / 2;
    return r < 0 ? 0 : r > most ? most : r;
}

int dgg_shape(int64_t id, int64_t kind, const double* in, uint32_t rgba) {
    float v[6];
    if (!dgg_mine(id)) return 0;
    for (int i = 0; i < 6; i++) {
        if (!(fabs(in[i]) <= 1e6)) return 1;
        v[i] = (float)in[i];
    }
    if (kind == 0) {
        dgg_point a = { v[0], v[1] }, b = { v[2], v[3] }, c = { v[4], v[5] };
        dgg_triangle(a, b, c, rgba);
    } else if (kind == 1) {
        float dx = v[2] - v[0], dy = v[3] - v[1], size = sqrtf(dx * dx + dy * dy);
        if (!(size > 0) || v[4] <= 0) return 1;
        float nx = -dy / size * v[4] / 2, ny = dx / size * v[4] / 2;
        dgg_point a = { v[0] + nx, v[1] + ny }, b = { v[2] + nx, v[3] + ny }, c = { v[2] - nx, v[3] - ny }, d = { v[0] - nx, v[1] - ny };
        dgg_four(a, b, c, d, rgba);
    } else {
        if (v[2] <= 0 || v[3] <= 0) return 1;
        float r = dgg_radius(v[4], v[2], v[3]), t = dgg_radius(v[5], v[2], v[3]);
        if (kind == 2 && r <= 0) {
            dgg_point a = { v[0], v[1] }, b = { v[0] + v[2], v[1] }, c = { v[0] + v[2], v[1] + v[3] }, d = { v[0], v[1] + v[3] };
            dgg_four(a, b, c, d, rgba);
            return 1;
        }
        int quarter = dgg_quarter(r), n = 4 * (quarter + 1);
        float in_box[4] = { v[0] + t, v[1] + t, v[2] - 2 * t, v[3] - 2 * t }, in_r = r > t ? r - t : 0;
        dgg_point middle = { v[0] + v[2] / 2, v[1] + v[3] / 2 }, last = dgg_corner(v, r, n - 1, quarter), last_in = dgg_corner(in_box, in_r, n - 1, quarter);
        for (int i = 0; i < n; i++) {
            dgg_point p = dgg_corner(v, r, i, quarter);
            if (kind == 2) dgg_triangle(middle, last, p, rgba);
            else {
                dgg_point q = dgg_corner(in_box, in_r, i, quarter);
                dgg_four(last, p, q, last_in, rgba);
                last_in = q;
            }
            last = p;
        }
    }
    return 1;
}

static dgg_texture* dgg_find(int64_t handle) {
    uint32_t at = (uint32_t)handle;
    if (handle < 0 || at >= dgg_texture_n || dgg_textures[at].gen != (uint32_t)(handle >> 32) || !dgg_textures[at].name) return NULL;
    return &dgg_textures[at];
}

int dgg_load(int64_t id, const uint8_t* pixels, int64_t w, int64_t h, int smooth, int64_t* handle) {
    if (!dgg_mine(id)) return 0;
    *handle = -1;
    if (w < 1 || h < 1 || w > g.largest || h > g.largest) return 1;
    uint32_t at = 0;
    while (at < dgg_texture_n && (dgg_textures[at].name || dgg_textures[at].gen > 0x7ffffffe)) at++;
    if (at == dgg_texture_n) {
        uint32_t n = dgg_texture_n ? dgg_texture_n * 2 : 16;
        dgg_texture* more = n > 1u << 24 ? NULL : (dgg_texture*)realloc(dgg_textures, n * sizeof *more);
        if (!more) return 1;
        memset(more + dgg_texture_n, 0, (n - dgg_texture_n) * sizeof *more);
        dgg_textures = more;
        dgg_texture_n = n;
    }
    dgg_flush();
    for (int i = 0; i < 16 && glGetError() != GL_NO_ERROR; i++) {}
    GLuint name = 0;
    GLint filter = smooth ? GL_LINEAR : GL_NEAREST;
    glGenTextures(1, &name);
    glBindTexture(GL_TEXTURE_2D, name);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, filter);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, filter);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, (GLsizei)w, (GLsizei)h, 0, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
    g.bound = name;
    if (!name || glGetError() != GL_NO_ERROR) {
        if (name) glDeleteTextures(1, &name);
        g.bound = 0;
        return 1;
    }
    dgg_textures[at].name = name;
    dgg_textures[at].w = (int)w;
    dgg_textures[at].h = (int)h;
    *handle = (int64_t)dgg_textures[at].gen << 32 | at;
    return 1;
}

int dgg_unload(int64_t id, int64_t handle) {
    if (!dgg_mine(id)) return 0;
    dgg_texture* t = dgg_find(handle);
    if (!t) return -1;
    dgg_flush();
    if (g.bound == t->name) g.bound = 0;
    glDeleteTextures(1, &t->name);
    t->name = 0;
    t->gen++;
    return 1;
}

int dgg_image(int64_t id, int64_t handle, const double* in, uint32_t rgba) {
    float v[8];
    if (!dgg_mine(id)) return 0;
    dgg_texture* t = dgg_find(handle);
    if (!t) return -1;
    for (int i = 0; i < 8; i++) {
        if (!(fabs(in[i]) <= 1e6)) return 1;
        v[i] = (float)in[i];
    }
    if (g.bound != t->name || g.count + 6 > DGG_VERTICES) dgg_flush();
    if (g.bound != t->name) {
        glBindTexture(GL_TEXTURE_2D, t->name);
        g.bound = t->name;
    }
    float w = (float)t->w, h = (float)t->h;
    float u0 = fminf(fmaxf(v[0] / w, 0), 1), v0 = fminf(fmaxf(v[1] / h, 0), 1), u1 = fminf(fmaxf((v[0] + v[2]) / w, 0), 1), v1 = fminf(fmaxf((v[1] + v[3]) / h, 0), 1);
    float x0 = v[4], y0 = v[5], x1 = v[4] + v[6], y1 = v[5] + v[7];
    dgg_put(x0, y0, u0, v0, rgba);
    dgg_put(x1, y0, u1, v0, rgba);
    dgg_put(x1, y1, u1, v1, rgba);
    dgg_put(x0, y0, u0, v0, rgba);
    dgg_put(x1, y1, u1, v1, rgba);
    dgg_put(x0, y1, u0, v1, rgba);
    return 1;
}

int dgg_seen(int64_t id, int64_t* w, int64_t* h) {
    if (!dgg_mine(id)) return 0;
    *w = g.pixels_w;
    *h = g.pixels_h;
    return 1;
}

void dgg_capture(uint8_t* pixels) {
    size_t row = (size_t)g.pixels_w * 4;
    dgg_flush();
    if (g.pixels_w < 1 || g.pixels_h < 1) return;
    memset(pixels, 0, row * (size_t)g.pixels_h);
    glPixelStorei(GL_PACK_ALIGNMENT, 1);
    glReadPixels(0, 0, g.pixels_w, g.pixels_h, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
    for (int y = 0; y < g.pixels_h / 2; y++) {
        uint8_t *a = pixels + row * (size_t)y, *b = pixels + row * (size_t)(g.pixels_h - 1 - y);
        for (size_t i = 0; i < row; i++) { uint8_t c = a[i]; a[i] = b[i]; b[i] = c; }
    }
    for (size_t i = 3; i < row * (size_t)g.pixels_h; i += 4) pixels[i] = 255;
}

int dgg_ask(int64_t id, int64_t what, int64_t code, double* out) {
    double x = 0, y = 0;
    int button = code >= 0 && code <= GLFW_MOUSE_BUTTON_LAST, key = code >= 0 && code <= GLFW_KEY_LAST;
    if (!dgg_mine(id)) return 0;
    if (what == 3 || what == 4) glfwGetCursorPos(g.window, &x, &y);
    *out = what == 0 ? g.w : what == 1 ? g.h : what == 2 ? g.step : what == 3 ? x : what == 4 ? y : what == 5 ? g.wheel
        : what == 6 && button ? g.button_down[code] : what == 7 && button ? g.button_hit[code]
        : what == 8 && key ? g.key_down[code] : what == 9 && key ? g.key_hit[code]
        : what == 10 && g.typed_from < g.typed_to ? g.typed[g.typed_from++] : 0;
    return 1;
}
