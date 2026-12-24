//! IR -> C11 backend (+ embedded C runtime). Owner: backend agent.
//!
//! Naming scheme of generated C (everything prefixed so it never collides with C keywords,
//! libc or the runtime):
//! - ADT `i`            -> `dng_t{i}_{sanitized name}`
//! - list[T]            -> `dng_l{n}` (n = interning order); list[str] / list[char] are the
//!   runtime's `dng_list_str` / `dng_list_char`
//! - func `i`           -> `dng_f{i}_{sanitized name}`; extern_c funcs call the runtime symbol
//! - local `i`          -> `l{i}_{sanitized name}`; temporaries `dng_tmp{n}`
//! - per-type helpers   -> `dng_drop_K`, `dng_clone_K`, `dng_fmt_K` (+ lists: `dng_push_K`,
//!   `dng_remove_K`, `dng_insert_K`, `dng_clear_K`), K = type key
//!   (`str`, `i64`, `t3_Player`, `l0`, `list_str`, ...)
//! - struct/tuple field `i` -> `f{i}`; enum payload -> `u.v{variant}.f{i}`
//! - C struct (`TypeDef.c_name`) -> `typedef <c_name> dng_t{i}_..;` (header's definition),
//!   fields by their C names; POD (clone = copy, drop = nothing)
//! - c_abi funcs call the header symbol directly (no prototype emitted)
#![forbid(unsafe_code)]

use dng_ir::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;

mod clif;
mod rtsplit;
pub use clif::{tkey, AdtLayout, Layouts, Wrap, WrapOp};

const RUNTIME: &str = include_str!("../runtime/dng_rt.h");

/// Returns one self-contained C translation unit (runtime included, `int main` included)
/// that compiles with `zig cc -std=c11` for every supported target, with no warnings-as-errors.
pub fn emit_c(program: &dng_ir::Program) -> String {
    emit(program, "", None, false)
}

/// `emit_c` for debug builds: the program also keeps a shadow stack of active Dungeon functions and
/// prints it (`trong f (x.dng:3)` / `gọi từ g (x.dng:8)`) after the location of a panic. Release
/// builds use `emit_c`: the same code with the stack macros empty, so no run-time cost.
pub fn emit_c_debug(program: &dng_ir::Program) -> String {
    emit(program, "", None, true)
}

/// Python function symbols (and `DATA` symbols) of `python3.dll` the generated glue calls. The
/// CLI writes them into the import library's `.def` on Windows; a test keeps this in step with
/// the glue text.
pub const PY_FUNCS: &[&str] = &[
    "PyModule_Create2",
    "PyLong_AsLongLong",
    "PyLong_FromLongLong",
    "PyFloat_AsDouble",
    "PyFloat_FromDouble",
    "PyUnicode_AsUTF8String",
    "PyBytes_AsStringAndSize",
    "PyUnicode_FromStringAndSize",
    "PyList_New",
    "PyList_Size",
    "PyList_GetItem",
    "PyList_SetItem",
    "PyBool_FromLong",
    "PyObject_IsTrue",
    "Py_DecRef",
    "Py_BuildValue",
    "PyErr_Occurred",
    "PyErr_Clear",
    "PyErr_SetString",
    "PyTuple_Size",
    "PyTuple_GetItem",
    "PyTuple_New",
    "PyTuple_SetItem",
    "PyDict_New",
    "PyDict_Size",
    "PyDict_Next",
    "PyDict_SetItem",
    "PyDict_SetItemString",
    "PyDict_GetItemString",
];
pub const PY_DATA: &[&str] = &["PyExc_TypeError", "PyExc_RuntimeError"];

const PY_DECLS: &str = r#"
/* CPython extension (stable ABI) */
#ifdef _WIN32
#define DNG_PYDATA __declspec(dllimport) extern
#define DNG_PYEXPORT __declspec(dllexport)
#else
#define DNG_PYDATA extern
#define DNG_PYEXPORT __attribute__((visibility("default")))
#endif
typedef struct _object { ptrdiff_t ob_refcnt; void* ob_type; } PyObject;
typedef PyObject* (*PyCFunction)(PyObject*, PyObject*);
typedef struct { const char* ml_name; PyCFunction ml_meth; int ml_flags; const char* ml_doc; } PyMethodDef;
typedef struct { PyObject ob_base; PyObject* (*m_init)(void); ptrdiff_t m_index; PyObject* m_copy; } PyModuleDef_Base;
typedef struct PyModuleDef { PyModuleDef_Base m_base; const char* m_name; const char* m_doc; ptrdiff_t m_size; PyMethodDef* m_methods; void* m_slots; void* m_traverse; void* m_clear; void* m_free; } PyModuleDef;
DNG_PYDATA PyObject* PyExc_TypeError;
DNG_PYDATA PyObject* PyExc_RuntimeError;
PyObject* PyModule_Create2(PyModuleDef*, int);
long long PyLong_AsLongLong(PyObject*);
PyObject* PyLong_FromLongLong(long long);
double PyFloat_AsDouble(PyObject*);
PyObject* PyFloat_FromDouble(double);
PyObject* PyUnicode_AsUTF8String(PyObject*);
int PyBytes_AsStringAndSize(PyObject*, char**, ptrdiff_t*);
PyObject* PyUnicode_FromStringAndSize(const char*, ptrdiff_t);
PyObject* PyList_New(ptrdiff_t);
ptrdiff_t PyList_Size(PyObject*);
PyObject* PyList_GetItem(PyObject*, ptrdiff_t);
int PyList_SetItem(PyObject*, ptrdiff_t, PyObject*);
PyObject* PyBool_FromLong(long);
int PyObject_IsTrue(PyObject*);
void Py_DecRef(PyObject*);
PyObject* Py_BuildValue(const char*, ...);
PyObject* PyErr_Occurred(void);
void PyErr_Clear(void);
void PyErr_SetString(PyObject*, const char*);
ptrdiff_t PyTuple_Size(PyObject*);
PyObject* PyTuple_GetItem(PyObject*, ptrdiff_t);
PyObject* PyTuple_New(ptrdiff_t);
int PyTuple_SetItem(PyObject*, ptrdiff_t, PyObject*);
PyObject* PyDict_New(void);
ptrdiff_t PyDict_Size(PyObject*);
int PyDict_Next(PyObject*, ptrdiff_t*, PyObject**, PyObject**);
int PyDict_SetItem(PyObject*, PyObject*, PyObject*);
int PyDict_SetItemString(PyObject*, const char*, PyObject*);
PyObject* PyDict_GetItemString(PyObject*, const char*);
/* unicode object -> owned dng_str (UTF-8 copy); -1 with an error set on failure. */
static int dng_py_str(PyObject* o, dng_str* out) {
    PyObject* u = PyUnicode_AsUTF8String(o);
    if (!u) return -1;
    char* p = NULL; ptrdiff_t n = 0;
    if (PyBytes_AsStringAndSize(u, &p, &n) < 0) { Py_DecRef(u); return -1; }
    dng_sb sb = { NULL, 0, 0 };
    dng_sb_lit(&sb, p, (int64_t)n);
    dng_drop_str(out);
    *out = dng_sb_finish(&sb);
    Py_DecRef(u);
    return 0;
}
/* Converters: `dng_pyin_K(obj, &value)` builds an owned value (0, or -1 with an exception set and
   nothing left owned), `dng_pyout_K(&value)` a new reference (NULL with an error set). The scalar
   ones are here, composite ones are generated per type. */
static int dng_pyin_i64(PyObject* o, int64_t* d) {
    long long v = PyLong_AsLongLong(o);
    if (v == -1 && PyErr_Occurred()) return -1;
    *d = v; return 0;
}
static int dng_pyin_f64(PyObject* o, double* d) {
    double v = PyFloat_AsDouble(o);
    if (v == -1.0 && PyErr_Occurred()) return -1;
    *d = v; return 0;
}
static int dng_pyin_bool(PyObject* o, bool* d) {
    int v = PyObject_IsTrue(o);
    if (v < 0) return -1;
    *d = v != 0; return 0;
}
static int dng_pyin_str(PyObject* o, dng_str* d) { return dng_py_str(o, d); }
static PyObject* dng_pyout_i64(const int64_t* v) { return PyLong_FromLongLong(*v); }
static PyObject* dng_pyout_f64(const double* v) { return PyFloat_FromDouble(*v); }
static PyObject* dng_pyout_bool(const bool* v) { return PyBool_FromLong(*v); }
static PyObject* dng_pyout_str(const dng_str* v) { return PyUnicode_FromStringAndSize(v->len ? v->ptr : "", v->len); }
static int dng_py_is_none(PyObject* o) {
    PyObject* none = Py_BuildValue("");
    int r = o == none;
    Py_DecRef(none);
    return r;
}
static void dng_py_err(const char* what, const char* name) {
    char msg[320]; size_t n = strlen(name);
    if (n > 200) { n = 200; while (n > 0 && ((unsigned char)name[n] & 0xC0) == 0x80) n--; }
    snprintf(msg, sizeof msg, "%s `%.*s`", what, (int)n, name);
    PyErr_SetString(PyExc_TypeError, msg);
}
/* `o` is a dict with a key outside `names`: TypeError naming it. */
static void dng_py_unknown_key(PyObject* o, const char* const* names, int n, const char* sname) {
    PyObject* k; PyObject* v; ptrdiff_t pos = 0;
    while (PyDict_Next(o, &pos, &k, &v)) {
        PyObject* u = PyUnicode_AsUTF8String(k);
        char* p = NULL; ptrdiff_t len = 0;
        if (!u) { PyErr_Clear(); dng_py_err("khóa phải là str, trong", sname); return; }
        if (PyBytes_AsStringAndSize(u, &p, &len) < 0) { Py_DecRef(u); return; }
        int known = 0;
        for (int i = 0; i < n; i++) if ((ptrdiff_t)strlen(names[i]) == len && memcmp(names[i], p, (size_t)len) == 0) known = 1;
        if (!known) {
            char buf[256]; size_t m = (size_t)len < 120 ? (size_t)len : 120;
            while (m > 0 && m < (size_t)len && ((unsigned char)p[m] & 0xC0) == 0x80) m--;
            memcpy(buf, p, m); buf[m] = 0;
            Py_DecRef(u);
            char what[300]; snprintf(what, sizeof what, "khóa lạ `%s` của", buf);
            dng_py_err(what, sname);
            return;
        }
        Py_DecRef(u);
    }
    dng_py_err("khóa lạ của", sname);
}
"#;

/// Like `emit_c` for a program with `exports` (`dng build --python`): no `main`; instead the
/// CPython extension entry point `PyInit_<module>` (stable ABI only, no Python.h; see
/// `Gen::py_glue`). `module` must be a C identifier.
pub fn emit_c_python(program: &dng_ir::Program, module: &str) -> String {
    emit(program, module, None, false)
}

/// The *helper unit* of the Cranelift debug backend (`dng-clif`): runtime, every per-type helper,
/// the non-static `dng_w_*` wrappers in `wraps` and layout `_Static_assert`s, but no user
/// function bodies; `main` calls `dng_clif_entry` (defined by the Cranelift object).
pub fn emit_helper_unit(program: &dng_ir::Program, wraps: &[Wrap]) -> String {
    emit(program, "", Some(wraps), true)
}

pub struct HelperUnits {
    pub helper: String,
    pub separate_runtime: Option<String>,
}

pub fn emit_helper_unit_split(program: &dng_ir::Program, wraps: &[Wrap]) -> HelperUnits {
    static SPLIT: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    let (declarations, definitions) = SPLIT.get_or_init(|| rtsplit::split(RUNTIME));
    let unit = emit_helper_unit(program, wraps);
    let (before, after) = unit
        .split_once(RUNTIME)
        .expect("helper unit embeds the runtime");
    let (features, _) = before
        .split_once("#if defined(_WIN32)")
        .expect("helper unit starts with the feature macros, then helper_prelude");
    HelperUnits {
        helper: format!("{before}{declarations}{after}"),
        separate_runtime: Some(format!(
            "{features}#define DNG_CUSTOM_SJLJ 1\n{definitions}"
        )),
    }
}

/// Helper unit of the LLVM IR release backend (`dng-llvm`): like `emit_helper_unit` but without
/// the debug backtrace (the release C build has none, so panics print the same text).
pub fn emit_helper_unit_release(program: &dng_ir::Program, wraps: &[Wrap]) -> String {
    emit(program, "", Some(wraps), false)
}

fn emit(program: &dng_ir::Program, module: &str, helper: Option<&[Wrap]>, bt: bool) -> String {
    let mut g = Gen {
        p: program,
        lists: Vec::new(),
        list_ids: HashMap::new(),
        dicts: Vec::new(),
        dict_ids: HashMap::new(),
        arrays: Vec::new(),
        array_ids: HashMap::new(),
        cbs: BTreeSet::new(),
        tmp: 0,
        threads: false,
        arcs: false,
        tramps: BTreeSet::new(),
        thread_helpers: BTreeMap::new(),
        hoist: String::new(),
        reg: cleanup_funcs(program),
        cur_reg: false,
        bt,
        loc: "NULL".into(),
        cons: HashSet::new(),
        sub: HashMap::new(),
    };
    for td in &program.types {
        for t in field_tys(td) {
            g.cty(t);
        }
    }
    if let Some(ws) = helper {
        g.intern_all(ws);
    }
    let mut bodies = String::new();
    let mut protos = String::new();
    for (i, f) in program.funcs.iter().enumerate() {
        if f.c_abi || (helper.is_some() && f.extern_c.is_none()) {
            continue; // the header declares it / user bodies are Cranelift's
        }
        // Runtime (`dng_*`) externs are defined above with their own, possibly looser (`void*`)
        // signature; a generated prototype with the program's list type would conflict.
        if !f.extern_c.as_deref().is_some_and(|n| n.starts_with("dng_")) {
            protos.push_str(&g.func_sig(i, f));
            protos.push_str(";\n");
        }
        if f.extern_c.is_none() {
            g.func(i, f, &mut bodies);
        }
    }
    if let Some(ws) = helper {
        bodies = g.wrappers(ws);
        // the Cranelift code calls these (it has no access to the runtime's TLS)
        if bt {
            bodies.push_str("void dng_bt_enter(const char* f) { DNG_BT_ENTER(f); }\nvoid dng_bt_leave(void) { DNG_BT_LEAVE(); }\nvoid dng_bt_site(const char* l) { dng_bt_site_v = l; }\n");
        }
    }
    let glue = if program.exports.is_empty() {
        String::new()
    } else {
        g.py_glue(module)
    };
    // Trampolines: a capture-less function called as a closure gets the env param it ignores.
    // C callbacks: a static C-ABI wrapper per `CFnPtr` target (same params as the IR fn).
    for fid in std::mem::take(&mut g.cbs) {
        let f = &program.funcs[fid];
        let ret = g.cty(&f.ret);
        let ps: Vec<String> = f
            .params
            .iter()
            .enumerate()
            .map(|(i, &l)| format!("{} a{i}", g.cty(&f.locals[l].ty)))
            .collect();
        let args: Vec<String> = (0..ps.len()).map(|i| format!("a{i}")).collect();
        let void = matches!(f.ret, Ty::Unit | Ty::Never);
        let cname = g.func_cname(fid);
        let args = args.join(", ");
        let params = if ps.is_empty() {
            "void".into()
        } else {
            ps.join(", ")
        };
        // Called by C inside a `c_abi` call: catch a panic (see `dng_cb_jmp` in the runtime) and return
        // zero to C; called with no c_abi call in flight (another thread): call directly.
        let _ = writeln!(
            protos,
            "static {ret} dng_cb{fid}({params}) {{ {}",
            if void {
                format!("
#ifdef DNG_NO_CB_CATCH
{cname}({args}); }}
#else
if (dng_cabi_depth <= 0) {{ {cname}({args}); return; }} if (dng_cb_pend) return; jmp_buf jb; jmp_buf* prev = dng_cb_jmp; dng_frame* pb = dng_cb_base; dng_cb_base = dng_fr_top; DNG_BT_SAVE(); if (setjmp(jb)) {{ dng_cb_jmp = prev; dng_cb_base = pb; DNG_BT_RESTORE(); return; }} dng_cb_jmp = &jb; {cname}({args}); dng_cb_jmp = prev; dng_cb_base = pb; }}
#endif")
            } else {
                format!("
#ifdef DNG_NO_CB_CATCH
return {cname}({args}); }}
#else
{ret} zero; memset(&zero, 0, sizeof zero); if (dng_cabi_depth <= 0) return {cname}({args}); if (dng_cb_pend) return zero; jmp_buf jb; jmp_buf* prev = dng_cb_jmp; dng_frame* pb = dng_cb_base; dng_cb_base = dng_fr_top; DNG_BT_SAVE(); if (setjmp(jb)) {{ dng_cb_jmp = prev; dng_cb_base = pb; DNG_BT_RESTORE(); return zero; }} dng_cb_jmp = &jb; {ret} r = {cname}({args}); dng_cb_jmp = prev; dng_cb_base = pb; return r; }}
#endif")
            }
        );
    }
    for fid in std::mem::take(&mut g.tramps) {
        let f = &program.funcs[fid];
        let sig = g.closure_sig(fid, f);
        let args: Vec<String> = f.params.iter().map(|&l| Gen::local_name(f, l)).collect();
        let ret = if matches!(f.ret, Ty::Unit | Ty::Never) {
            ""
        } else {
            "return "
        };
        let _ = writeln!(
            protos,
            "{sig} {{ (void)dng_env; {ret}{}({}); }}",
            g.func_cname(fid),
            args.join(", ")
        );
    }
    // Helpers (may intern nothing new: element lists were interned before their list).
    let mut helpers: String = g.thread_helpers.values().cloned().collect();
    let mut hprotos = String::new();
    for id in 0..program.types.len() {
        g.adt_helpers(id, &mut hprotos, &mut helpers);
    }
    let (mut i, mut j) = (0, 0);
    while i < g.lists.len() || j < g.dicts.len() {
        if i < g.lists.len() {
            g.list_helpers(i, &mut hprotos, &mut helpers);
            i += 1;
        } else {
            g.dict_helpers(j, &mut hprotos, &mut helpers);
            j += 1;
        }
    }
    let mut a = 0;
    while a < g.arrays.len() {
        g.array_helpers(a, &mut hprotos, &mut helpers);
        a += 1;
    }

    let mut out = String::with_capacity(RUNTIME.len() + bodies.len() * 2);
    let os_random = program.funcs.iter().any(|f| {
        f.extern_c
            .as_deref()
            .is_some_and(|n| n.starts_with("dng_random_") || n == "dng_proc_run")
    });
    let net = program.funcs.iter().any(|f| {
        f.extern_c
            .as_deref()
            .is_some_and(|n| n.starts_with("dng_net_"))
    });
    if net {
        g.threads = true; // sockets are futures of the async executor
    }
    if g.threads || g.arcs || os_random {
        out.push_str("#define DNG_WINDOWS_H 1\n"); // Windows: threads / OS random / std.process need <windows.h>
    }
    if !program.exports.is_empty() && helper.is_none() {
        out.push_str("#define DNG_PYEXT 1\n");
    }
    if g.threads {
        out.push_str("#define DNG_THREADS 1\n");
    } else if g.arcs {
        out.push_str("#ifndef __wasm__\n#define DNG_THREADS 1\n#endif\n");
    }
    if net {
        out.push_str("#define DNG_NET 1\n");
    }
    if bt {
        out.push_str("#define DNG_BT 1\n");
    }
    if helper.is_some() {
        out.push_str(g.helper_prelude());
    }
    out.push_str(RUNTIME);
    for h in &program.c_headers {
        let _ = writeln!(out, "#include \"{h}\"");
    }
    out.push_str("\n/* types */\n");
    for (id, td) in program.types.iter().enumerate() {
        let n = g.adt_cname(id);
        match &td.c_name {
            Some(c) => {
                let _ = writeln!(out, "typedef {c} {n};");
            }
            None => {
                let _ = writeln!(out, "typedef struct {n} {n};");
            }
        }
    }
    let lists: Vec<_> = g
        .lists
        .iter()
        .filter(|(_, k)| !k.starts_with("list_"))
        .cloned()
        .collect();
    let dicts = g.dicts.clone();
    for key in lists.iter().map(|l| &l.1).chain(dicts.iter().map(|d| &d.2)) {
        let _ = writeln!(out, "typedef struct dng_{key} dng_{key};");
    }
    // Lists and dicts hold only pointers, so forward-declared element types suffice.
    for (_, _, key) in &g.arrays {
        let _ = writeln!(out, "typedef struct dng_{key} dng_{key};");
    }
    for (elem, key) in &lists {
        let _ = writeln!(
            out,
            "struct dng_{key} {{ {}* data; int64_t len; int64_t cap; }};",
            g.cty(elem)
        );
    }
    for (k, v, key) in &dicts {
        let (k, v) = (g.cty(k), g.cty(v));
        let _ = writeln!(
            out,
            "struct dng_{key} {{ {k}* keys; {v}* vals; int64_t len; int64_t used; int64_t cap; int64_t* idx; int64_t icap; uint64_t* dead; }};"
        );
    }
    for (elem, n, key) in g.arrays.clone() {
        let _ = writeln!(out, "struct dng_{key} {{ {} v[{n}]; }};", g.cty(&elem));
    }
    // A header/IR length mismatch of a C array field is a compile error.
    for td in &program.types {
        if let (Some(c), TypeDefKind::Struct { fields, .. }) = (&td.c_name, &td.kind) {
            for (name, t) in fields {
                if let Ty::Array(elem, n) = t {
                    let e = g.cty(elem);
                    let _ = writeln!(
                        out,
                        "_Static_assert(sizeof((({c}*)0)->{name}) == {n} * sizeof({e}), \"{c}.{name}: array length differs from the header\");"
                    );
                }
            }
        }
    }
    for id in g.adt_order() {
        if program.types[id].c_name.is_none() {
            out.push_str(&g.adt_def(id));
        }
    }
    if helper.is_some() {
        out.push_str(&g.static_asserts());
    }
    out.push_str("\n/* helper prototypes */\n");
    out.push_str(&hprotos);
    out.push_str("\n/* function prototypes */\n");
    out.push_str(&protos);
    out.push_str("\n/* helpers */\n");
    out.push_str(&helpers);
    out.push_str("\n/* functions */\n");
    out.push_str(&bodies);
    if helper.is_some() {
        out.push_str(&g.helper_main());
    } else if !program.exports.is_empty() {
        out.push_str(&glue);
    } else if program.tests.is_empty() {
        let _ = write!(
            out,
            "\nint main(void) {{\n    dng_rt_init();\n    {}();\n    return dng_rt_exit();\n}}\n",
            g.func_cname(program.entry)
        );
    } else {
        // Test mode: `exe <i>` runs tests[i] only.
        let names: Vec<String> = program.tests.iter().map(|t| g.func_cname(t.1)).collect();
        let _ = write!(
            out,
            "\nstatic void (*const dng_tests[])(void) = {{ {} }};\nint main(int argc, char** argv) {{\n    dng_rt_init();\n    char* end = NULL;\n    long i = argc > 1 ? strtol(argv[1], &end, 10) : -1;\n    if (argc < 2 || end == argv[1] || *end || i < 0 || i >= {}) {{\n        fprintf(stderr, \"dng: chỉ số test không hợp lệ\\n\");\n        return 2;\n    }}\n    dng_tests[i]();\n    return dng_rt_exit();\n}}\n",
            names.join(", "),
            names.len()
        );
    }
    out
}

/// Every operand a statement reads (Format parts excluded: they borrow).
fn rv_ops(rv: &Rvalue) -> Vec<&Operand> {
    use Rvalue::*;
    match rv {
        Use(a) | Un(_, a) | Cast(a, _) | CloView(a) => vec![a],
        Bin(_, a, b) => vec![a, b],
        Call(_, v)
        | Builtin(_, v, _)
        | Struct(_, v)
        | Variant(_, _, v)
        | List(_, v)
        | Closure(_, v)
        | CloNew(_, v)
        | Array(_, v) => v.iter().collect(),
        CallFn(c, v) | CallCFn(c, v) => std::iter::once(c).chain(v).collect(),
        Dict(_, _, kv) => kv.iter().flat_map(|(k, v)| [k, v]).collect(),
        Ref(_) | Clone(_) | CFnPtr(_) | Tag(_) | Format(_) | Zero(_) => vec![],
    }
}

fn stmt_ops(s: &Stmt) -> Vec<&Operand> {
    match s {
        Stmt::Assign(_, rv) | Stmt::Eval(rv) => rv_ops(rv),
        Stmt::Return(Some(o)) | Stmt::If { cond: o, .. } => vec![o],
        _ => vec![],
    }
}

fn walk_stmts<'s>(ss: &'s [Stmt], v: &mut dyn FnMut(&'s Stmt)) {
    for s in ss {
        v(s);
        match s {
            Stmt::If { then, els, .. } => {
                walk_stmts(then, v);
                walk_stmts(els, v);
            }
            Stmt::Loop(b) => walk_stmts(b, v),
            Stmt::Switch { cases, default, .. } => {
                for (_, b) in cases {
                    walk_stmts(b, v);
                }
                walk_stmts(default, v);
            }
            _ => {}
        }
    }
}

fn place_root(p: &Place) -> LocalId {
    match p {
        Place::Local(l) => *l,
        Place::Deref(i)
        | Place::Field(i, _)
        | Place::VariantField(i, ..)
        | Place::Index(i, _)
        | Place::IndexU(i, _) => place_root(i),
    }
}

/// Functions that register their owned locals in the cleanup-frame stack: those reachable from a
/// Python export or a C callback, i.e. the only code a panic can abort without ending the process.
/// Other programs pay nothing (the registration keeps locals in memory, so it is not free).
fn cleanup_funcs(p: &Program) -> HashSet<FuncId> {
    let refs = |f: &Func| {
        let mut v = vec![];
        walk_stmts(&f.body, &mut |s| {
            if let Stmt::Assign(_, rv) | Stmt::Eval(rv) = s {
                if let Rvalue::Call(g, _)
                | Rvalue::Closure(g, _)
                | Rvalue::CloNew(g, _)
                | Rvalue::CFnPtr(g) = rv
                {
                    v.push((*g, matches!(rv, Rvalue::CFnPtr(_))));
                }
            }
        });
        v
    };
    let mut work: Vec<FuncId> = p.exports.iter().map(|e| e.1).collect();
    for f in &p.funcs {
        work.extend(refs(f).into_iter().filter(|r| r.1).map(|r| r.0));
    }
    let mut seen = HashSet::new();
    while let Some(i) = work.pop() {
        if seen.insert(i) {
            work.extend(refs(&p.funcs[i]).into_iter().map(|r| r.0));
        }
    }
    seen.retain(|&i| p.funcs[i].extern_c.is_none() && !p.funcs[i].c_abi);
    seen
}

fn field_tys(td: &TypeDef) -> Vec<&Ty> {
    match &td.kind {
        TypeDefKind::Struct { fields, .. } => fields.iter().map(|(_, t)| t).collect(),
        TypeDefKind::Enum { variants } => variants.iter().flat_map(|(_, ts)| ts.iter()).collect(),
    }
}

/// Valid C identifier fragment: ASCII alnum kept, non-ASCII -> `_uXXXX`, rest -> `_`.
fn sanitize(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            o.push(c);
        } else if c.is_ascii() {
            o.push('_');
        } else {
            let _ = write!(o, "_u{:04X}", c as u32);
        }
        if o.len() >= 48 {
            break;
        }
    }
    o
}

/// C string literal body (octal escapes for anything non-printable / non-ASCII; `?` escaped
/// so trigraphs in -std=c11 never fire).
fn c_lit(s: &str) -> String {
    let mut o = String::from("\"");
    for b in s.bytes() {
        match b {
            b'"' | b'\\' | b'?' => {
                o.push('\\');
                o.push(b as char);
            }
            0x20..=0x7e => o.push(b as char),
            _ => {
                let _ = write!(o, "\\{:03o}", b);
            }
        }
    }
    o.push('"');
    o
}

fn int_key(k: IntTy) -> &'static str {
    match k {
        IntTy::I8 => "i8",
        IntTy::I16 => "i16",
        IntTy::I32 => "i32",
        IntTy::I64 => "i64",
        IntTy::U8 => "u8",
        IntTy::U16 => "u16",
        IntTy::U32 => "u32",
        IntTy::U64 => "u64",
    }
}

fn int_cty(k: IntTy) -> String {
    format!("{}int{}_t", if k.signed() { "" } else { "u" }, k.bits())
}

/// (min, max) as C expressions.
fn int_range(k: IntTy) -> (String, String) {
    let b = k.bits();
    if k.signed() {
        (format!("INT{b}_MIN"), format!("INT{b}_MAX"))
    } else {
        ("0".into(), format!("UINT{b}_MAX"))
    }
}

fn peel(t: &Ty) -> &Ty {
    match t {
        Ty::Ref(i) => peel(i),
        t => t,
    }
}

/// Dereference an expression through every Ref layer of its type.
fn deref_all(mut e: String, mut t: &Ty) -> (String, Ty) {
    while let Ty::Ref(i) = t {
        e = format!("(*{e})");
        t = i;
    }
    (e, t.clone())
}

struct Gen<'a> {
    p: &'a Program,
    lists: Vec<(Ty, String)>, // (element type, key)
    list_ids: HashMap<Ty, usize>,
    dicts: Vec<(Ty, Ty, String)>, // (key type, value type, key)
    dict_ids: HashMap<(Ty, Ty), usize>,
    arrays: Vec<(Ty, u32, String)>, // (element type, length, key)
    array_ids: HashMap<Ty, usize>,
    /// `CFnPtr` targets: each gets a `dng_cb{id}` C-ABI wrapper.
    cbs: BTreeSet<FuncId>,
    tmp: usize,
    /// A thread type is used: the runtime is compiled with `DNG_THREADS`.
    threads: bool,
    arcs: bool,
    /// Capture-less functions used as closures: need a `(void** env, params...)` trampoline.
    tramps: BTreeSet<FuncId>,
    /// Per-type thread/channel helpers (`dng_dropv_K`, `dng_run_K`) by name -> definition.
    thread_helpers: BTreeMap<String, String>,
    /// Closure environments of the current function, declared at its top (frame lifetime).
    hoist: String,
    /// Functions that register their owned locals in the cleanup-frame stack (see `cleanup_funcs`).
    reg: HashSet<FuncId>,
    /// Current function is registered: `Return` pops the frame, consumed temps are zeroed.
    cur_reg: bool,
    /// Debug build: functions maintain the backtrace shadow stack (`DNG_BT` in the runtime).
    bt: bool,
    /// C expression for the source location of the statement being emitted (a string literal, or `L` in a
    /// clif wrapper, or `NULL`); set by the compile-time `SetLoc` marker, passed to every op that can panic.
    loc: String,
    /// Registered locals of the current function that the IR never drops (moved-from temps).
    cons: HashSet<LocalId>,
    /// Consumed temp -> name of the copy a statement reads instead (the temp is zeroed first).
    sub: HashMap<LocalId, String>,
}

impl<'a> Gen<'a> {
    // ------------------------------------------------------------ types

    fn adt_key(&self, id: TypeId) -> String {
        format!("t{id}_{}", sanitize(&self.p.types[id].name))
    }
    fn adt_cname(&self, id: TypeId) -> String {
        format!("dng_{}", self.adt_key(id))
    }
    fn func_cname(&self, id: FuncId) -> String {
        let f = &self.p.funcs[id];
        match &f.extern_c {
            Some(sym) => sanitize(sym),
            None => format!("dng_f{id}_{}", sanitize(&f.name)),
        }
    }

    /// CPython extension glue (stable ABI, Py_LIMITED_API 0x03080000). Everything Python-side is
    /// declared here by hand (layouts of PyObject/PyModuleDef/PyMethodDef are frozen by the
    /// stable ABI), so the build needs no Python install. One METH_VARARGS wrapper per export:
    /// args are converted (wrong type/arity -> TypeError, int outside i64 -> OverflowError, both
    /// raised by CPython), the Dungeon fn is called, its result converted and dropped. `None` is
    /// made with `Py_BuildValue("")` (works on 3.8; `_Py_NoneStruct` would need a data import).
    /// Types (`py_conv` makes one converter pair per type): int/float/bool/str; `list[T]` <-> list;
    /// `dict[int|str, T]` <-> dict; tuple <-> tuple; `Option[T]` <-> `None`/T (T not an Option);
    /// a struct <-> dict keyed by field name (missing/unknown key -> TypeError naming it).
    /// Str arguments are copied out with `PyUnicode_AsUTF8String` + `PyBytes_AsStringAndSize` (stable ABI
    /// since 3.2; `PyUnicode_AsUTF8AndSize` only since 3.10) into owned strs dropped after the call.
    /// stdout is flushed after each call so Dungeon `print` output interleaves with Python's.
    /// A Dungeon panic inside an export (on the calling thread) raises `RuntimeError("panic: <msg>")`
    /// instead: `setjmp` before the call, and the runtime's panic path drops the cleanup frames of
    /// the aborted call (`dng_fr_unwind`), then `longjmp`s while the thread-local `dng_py_jmp` is
    /// set (`DNG_PYEXT`). The wrapper's own arguments are dropped at `fail:`.
    /// Panics on other threads still print `panic: ...` and exit the process with 101.
    /// `PyInit_` does not touch the console code page (only an executable's `main` does).
    /// shortcut: list/dict items are borrowed while converted, so a `__index__` that mutates the same
    /// container can dangle; fix by Py_IncRef around the conversion.
    fn py_glue(&mut self, module: &str) -> String {
        let p = self.p;
        let mut o = String::from(PY_DECLS);
        let mut done = HashSet::new();
        for (_, fid) in &p.exports {
            let f = &p.funcs[*fid];
            let tys: Vec<Ty> = f
                .params
                .iter()
                .map(|&l| peel(&f.locals[l].ty).clone())
                .chain(std::iter::once(f.ret.clone()))
                .collect();
            for t in tys {
                if t != Ty::Unit {
                    self.py_conv(&t, &mut done, &mut o);
                }
            }
        }
        let mut table = String::new();
        for (i, (name, fid)) in p.exports.iter().enumerate() {
            let f = &p.funcs[*fid];
            let n = f.params.len();
            let mut b = format!("static PyObject* dng_py_{i}(PyObject* self, PyObject* args) {{\n    (void)self;\n    PyObject* res = NULL;\n    PyObject* o = NULL;\n    (void)o;\n");
            let mut body = format!("    if (PyTuple_Size(args) != {n}) {{ PyErr_SetString(PyExc_TypeError, \"{name}() cần đúng {n} đối số\"); return NULL; }}\n");
            let mut cleanup = String::new();
            let mut call_args = vec![];
            for (k, &l) in f.params.iter().enumerate() {
                let (byref, ty) = match &f.locals[l].ty {
                    Ty::Ref(t) => (true, (**t).clone()),
                    t => (false, t.clone()),
                };
                let (c, key) = (self.cty(&ty), self.key(&ty));
                let _ = writeln!(b, "    {c} a{k} = {{0}};");
                let _ = writeln!(body, "    o = PyTuple_GetItem(args, {k});");
                let _ = writeln!(body, "    if (dng_pyin_{key}(o, &a{k}) < 0) goto fail;");
                let d = self.drop_stmt(&ty, &format!("a{k}"));
                let _ = writeln!(cleanup, "    {d}");
                call_args.push(format!("{}a{k}", if byref { "&" } else { "" }));
            }
            let call = format!("{}({})", self.func_cname(*fid), call_args.join(", "));
            body.push_str("    jmp_buf jb;\n    jmp_buf* prev = dng_py_jmp;\n    dng_frame* pb = dng_py_base;\n    DNG_BT_SAVE();\n    if (setjmp(jb)) { dng_py_jmp = prev; dng_py_base = pb; DNG_BT_RESTORE(); PyErr_SetString(PyExc_RuntimeError, dng_py_msg); goto fail; }\n    dng_py_jmp = &jb;\n    dng_py_base = dng_fr_top;\n");
            match &f.ret {
                Ty::Unit => {
                    let _ = writeln!(
                        body,
                        "    {call};\n    dng_py_jmp = prev;\n    dng_py_base = pb;\n    fflush(stdout);\n    res = Py_BuildValue(\"\");"
                    );
                }
                t => {
                    let (c, key, d) = (self.cty(t), self.key(t), self.drop_stmt(t, "r"));
                    let _ = writeln!(
                        body,
                        "    {c} r = {call};\n    dng_py_jmp = prev;\n    dng_py_base = pb;\n    fflush(stdout);\n    res = dng_pyout_{key}(&r);\n    {d}"
                    );
                }
            }
            b.push_str(&body);
            let _ = write!(b, "fail:\n{cleanup}    return res;\n}}\n");
            o.push_str(&b);
            let _ = writeln!(table, "    {{\"{name}\", dng_py_{i}, 1, NULL}},");
        }
        // Test builds (`-DDNG_ALLOC_CHECK`): `_dng_live_allocs()` lets a script prove a call leaks nothing.
        o.push_str("#ifdef DNG_ALLOC_CHECK
static PyObject* dng_py_live(PyObject* self, PyObject* args) { (void)self; (void)args; return PyLong_FromLongLong(dng_live_allocs); }
#ifdef DNG_BT
static PyObject* dng_py_btn(PyObject* self, PyObject* args) { (void)self; (void)args; return PyLong_FromLongLong(dng_bt_n); }
#endif
#endif
");
        table.push_str(
            "#ifdef DNG_ALLOC_CHECK
    {\"_dng_live_allocs\", dng_py_live, 1, NULL},
#ifdef DNG_BT
    {\"_dng_bt_depth\", dng_py_btn, 1, NULL},
#endif
#endif
",
        );
        let _ = write!(
            o,
            "static PyMethodDef dng_py_methods[] = {{\n{table}    {{NULL, NULL, 0, NULL}}\n}};\nstatic PyModuleDef dng_py_module = {{ {{ {{1, NULL}}, NULL, 0, NULL }}, \"{module}\", NULL, -1, dng_py_methods, NULL, NULL, NULL, NULL }};\nDNG_PYEXPORT PyObject* PyInit_{module}(void) {{\n    return PyModule_Create2(&dng_py_module, 1013);\n}}\n"
        );
        o
    }

    /// Emits (once) the `dng_pyin_K` / `dng_pyout_K` pair of composite type `ty` after those of its
    /// components. A conversion that fails drops what it built, so callers only propagate `-1`.
    fn py_conv(&mut self, ty: &Ty, done: &mut HashSet<String>, o: &mut String) {
        if matches!(ty, Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Str) {
            return;
        }
        let key = self.key(ty);
        if !done.insert(key.clone()) {
            return;
        }
        let c = self.cty(ty);
        // Template fill: component placeholders first (`$KK` before `$K`), then `$C` / `$K`.
        let fill = |x: &str, extra: &[(&str, &str)]| {
            let mut x = x.to_string();
            for (a, b) in extra {
                x = x.replace(a, b);
            }
            x.replace("$C", &c).replace("$K", &key)
        };
        match ty {
            Ty::List(e) => {
                self.py_conv(e, done, o);
                let (ek, ec) = (self.key(e), self.cty(e));
                let t = |x: &str| fill(x, &[("$EK", &ek), ("$EC", &ec)]);
                o.push_str(&t(r#"static int dng_pyin_$K(PyObject* o, $C* d) {
    ptrdiff_t n = PyList_Size(o);
    if (n < 0) { PyErr_Clear(); PyErr_SetString(PyExc_TypeError, "cần list"); return -1; }
    $C r = {0};
    if (n > 0) { r.data = ($EC*)dng_alloc((size_t)n * sizeof($EC)); memset(r.data, 0, (size_t)n * sizeof($EC)); }
    r.len = r.cap = n;
    for (ptrdiff_t j = 0; j < n; j++) if (dng_pyin_$EK(PyList_GetItem(o, j), &r.data[j]) < 0) { dng_drop_$K(&r); return -1; }
    *d = r; return 0;
}
static PyObject* dng_pyout_$K(const $C* v) {
    PyObject* r = PyList_New(v->len);
    if (!r) return NULL;
    for (int64_t j = 0; j < v->len; j++) {
        PyObject* it = dng_pyout_$EK(&v->data[j]);
        if (!it) { Py_DecRef(r); return NULL; }
        PyList_SetItem(r, j, it);
    }
    return r;
}
"#));
            }
            Ty::Dict(k, v) => {
                self.py_conv(k, done, o);
                self.py_conv(v, done, o);
                let (kk, kc, vk, vc) = (self.key(k), self.cty(k), self.key(v), self.cty(v));
                let dk = self.drop_stmt(k, "key");
                let t = |x: &str| {
                    fill(
                        x,
                        &[
                            ("$KK", &kk),
                            ("$KC", &kc),
                            ("$VK", &vk),
                            ("$VC", &vc),
                            ("$DK", &dk),
                        ],
                    )
                };
                o.push_str(&t(r#"static int dng_pyin_$K(PyObject* o, $C* d) {
    if (PyDict_Size(o) < 0) { PyErr_Clear(); PyErr_SetString(PyExc_TypeError, "cần dict"); return -1; }
    $C r = {0};
    PyObject* pk; PyObject* pv; ptrdiff_t pos = 0;
    while (PyDict_Next(o, &pos, &pk, &pv)) {
        $KC key = {0}; $VC val = {0};
        if (dng_pyin_$KK(pk, &key) < 0) { dng_drop_$K(&r); return -1; }
        if (dng_pyin_$VK(pv, &val) < 0) { $DK dng_drop_$K(&r); return -1; }
        dng_dinsert_$K(&r, key, val);
    }
    *d = r; return 0;
}
static PyObject* dng_pyout_$K(const $C* v) {
    PyObject* r = PyDict_New();
    if (!r) return NULL;
    for (int64_t j = 0; j < v->used; j++) {
        if (DNG_DDEAD(v, j)) continue;
        PyObject* k = dng_pyout_$KK(&v->keys[j]);
        if (!k) { Py_DecRef(r); return NULL; }
        PyObject* x = dng_pyout_$VK(&v->vals[j]);
        if (!x) { Py_DecRef(k); Py_DecRef(r); return NULL; }
        int rc = PyDict_SetItem(r, k, x);
        Py_DecRef(k); Py_DecRef(x);
        if (rc < 0) { Py_DecRef(r); return NULL; }
    }
    return r;
}
"#));
            }
            Ty::Adt(id) => {
                let td = &self.p.types[*id];
                match &td.kind {
                    TypeDefKind::Enum { variants } => {
                        // Option[T]: None <-> None, Some(x) <-> x
                        let inner = variants[0].1[0].clone();
                        self.py_conv(&inner, done, o);
                        let (ik, ic) = (self.key(&inner), self.cty(&inner));
                        let t = |x: &str| fill(x, &[("$IK", &ik), ("$IC", &ic)]);
                        o.push_str(&t(r#"static int dng_pyin_$K(PyObject* o, $C* d) {
    $C r = {0};
    if (dng_py_is_none(o)) r.tag = 1;
    else if (dng_pyin_$IK(o, &r.u.v0.f0) < 0) return -1;
    *d = r; return 0;
}
static PyObject* dng_pyout_$K(const $C* v) {
    if (v->tag == 1) return Py_BuildValue("");
    return dng_pyout_$IK(&v->u.v0.f0);
}
"#));
                    }
                    TypeDefKind::Struct { fields, is_tuple } => {
                        let (fields, is_tuple, sname) =
                            (fields.clone(), *is_tuple, td.name.clone());
                        let (mut inb, mut outb) = (String::new(), String::new());
                        let mut names = vec![];
                        for (i, (fname, fty)) in fields.iter().enumerate() {
                            self.py_conv(fty, done, o);
                            let fk = self.key(fty);
                            let fl = self.field_lv(*id, i, "r.");
                            let fv = self.field_lv(*id, i, "v->");
                            if is_tuple {
                                let _ = writeln!(inb, "    if (dng_pyin_{fk}(PyTuple_GetItem(o, {i}), &{fl}) < 0) goto bad;");
                                let _ = writeln!(outb, "    {{ PyObject* x = dng_pyout_{fk}(&{fv}); if (!x) {{ Py_DecRef(r); return NULL; }} PyTuple_SetItem(r, {i}, x); }}");
                            } else {
                                let lit = c_lit(fname);
                                let _ = writeln!(inb, "    x = PyDict_GetItemString(o, {lit});\n    if (!x) {{ dng_py_err(\"thiếu khóa\", {lit}); goto bad; }}\n    if (dng_pyin_{fk}(x, &{fl}) < 0) goto bad;");
                                let _ = writeln!(outb, "    {{ PyObject* x = dng_pyout_{fk}(&{fv}); if (!x) {{ Py_DecRef(r); return NULL; }} int rc = PyDict_SetItemString(r, {lit}, x); Py_DecRef(x); if (rc < 0) {{ Py_DecRef(r); return NULL; }} }}");
                                names.push(lit);
                            }
                        }
                        let n = fields.len();
                        let ns = n.to_string();
                        let t = |x: &str| fill(x, &[("$N", &ns)]);
                        if is_tuple {
                            o.push_str(&t(r#"static int dng_pyin_$K(PyObject* o, $C* d) {
    ptrdiff_t n = PyTuple_Size(o);
    if (n < 0) { PyErr_Clear(); PyErr_SetString(PyExc_TypeError, "cần tuple"); return -1; }
    if (n != $N) { PyErr_SetString(PyExc_TypeError, "tuple cần đúng $N phần tử"); return -1; }
    $C r = {0};
"#));
                            o.push_str(&inb);
                            o.push_str(&t("    *d = r; return 0;\nbad:\n    dng_drop_$K(&r); return -1;\n}\nstatic PyObject* dng_pyout_$K(const $C* v) {\n    PyObject* r = PyTuple_New($N);\n    if (!r) return NULL;\n"));
                        } else {
                            let sl = c_lit(&sname);
                            let _ = writeln!(
                                o,
                                "static const char* const dng_pyf_{key}[] = {{ {}, NULL }};",
                                names.join(", ")
                            );
                            o.push_str(&t("static int dng_pyin_$K(PyObject* o, $C* d) {
    if (PyDict_Size(o) < 0) { PyErr_Clear(); dng_py_err(\"cần dict cho\", "));
                            o.push_str(&sl);
                            o.push_str(&t("); return -1; }
    $C r = {0}; PyObject* x;
"));
                            o.push_str(&inb);
                            let _ = writeln!(o, "    if (PyDict_Size(o) != {n}) {{ dng_py_unknown_key(o, dng_pyf_{key}, {n}, {sl}); goto bad; }}");
                            o.push_str(&t("    *d = r; return 0;\nbad:\n    dng_drop_$K(&r); return -1;\n}\nstatic PyObject* dng_pyout_$K(const $C* v) {\n    PyObject* r = PyDict_New();\n    if (!r) return NULL;\n"));
                        }
                        o.push_str(&outb);
                        o.push_str("    return r;\n}\n");
                    }
                }
            }
            _ => unreachable!("export type {ty:?}"),
        }
    }

    fn list_key(&mut self, elem: &Ty) -> String {
        if let Some(&i) = self.list_ids.get(elem) {
            return self.lists[i].1.clone();
        }
        let key = match elem {
            Ty::Str => "list_str".to_string(),
            Ty::Char => "list_char".to_string(),
            _ => {
                self.cty(elem); // intern nested lists first
                format!(
                    "l{}",
                    self.lists
                        .iter()
                        .filter(|(_, k)| !k.starts_with("list_"))
                        .count()
                )
            }
        };
        self.list_ids.insert(elem.clone(), self.lists.len());
        self.lists.push((elem.clone(), key.clone()));
        key
    }

    fn dict_key(&mut self, k: &Ty, v: &Ty) -> String {
        let id = (k.clone(), v.clone());
        if let Some(&i) = self.dict_ids.get(&id) {
            return self.dicts[i].2.clone();
        }
        self.cty(k);
        self.cty(v);
        let key = format!("d{}", self.dicts.len());
        self.dict_ids.insert(id, self.dicts.len());
        self.dicts.push((k.clone(), v.clone(), key.clone()));
        key
    }

    fn array_key(&mut self, t: &Ty) -> String {
        if let Some(&i) = self.array_ids.get(t) {
            return self.arrays[i].2.clone();
        }
        let Ty::Array(e, n) = t else { unreachable!() };
        self.cty(e); // intern nested arrays first
        let key = format!("a{}", self.arrays.len());
        self.array_ids.insert(t.clone(), self.arrays.len());
        self.arrays.push(((**e).clone(), *n, key.clone()));
        key
    }

    /// Helper-name key of a non-Ref type.
    fn key(&mut self, t: &Ty) -> String {
        match t {
            Ty::Array(..) => self.array_key(t),
            Ty::JoinHandle(_) => "jh".into(),
            Ty::Sender(_) => "tx".into(),
            Ty::Receiver(_) => "rx".into(),
            Ty::Rc(e, atomic) => {
                let nests = self.drops_rc(e, &mut vec![]);
                match (atomic, nests) {
                    (false, false) => "rc",
                    (false, true) => "rcn",
                    (true, false) => "arc",
                    (true, true) => "arcn",
                }
                .into()
            }
            Ty::Weak(_) => "weak".into(),
            Ty::Clo(..) => "clo".into(),
            Ty::Bool => "bool".into(),
            Ty::Char => "char".into(),
            Ty::Int(k) => int_key(*k).into(),
            Ty::Float(FloatTy::F32) => "f32".into(),
            Ty::Float(FloatTy::F64) => "f64".into(),
            Ty::Str => "str".into(),
            Ty::List(e) => self.list_key(e),
            Ty::Dict(k, v) => self.dict_key(k, v),
            Ty::Adt(id) => self.adt_key(*id),
            Ty::Unit
            | Ty::Never
            | Ty::Ref(_)
            | Ty::Ptr(_)
            | Ty::Fn(..)
            | Ty::Scope
            | Ty::CFn(..) => {
                unreachable!("no helper key for {t:?}")
            }
        }
    }

    fn cty(&mut self, t: &Ty) -> String {
        if matches!(
            t,
            Ty::Scope | Ty::JoinHandle(_) | Ty::Sender(_) | Ty::Receiver(_)
        ) {
            self.threads = true;
        }
        if let Ty::Weak(r) = t {
            return self.cty(r);
        }
        self.arcs |= matches!(t, Ty::Rc(_, true));
        match t {
            Ty::Array(..) => format!("dng_{}", self.array_key(t)),
            Ty::CFn(..) => "void*".into(), // converts to the header's function-pointer type
            Ty::Fn(..) => "dng_fn".into(),
            Ty::Clo(..) => "dng_clo*".into(),
            Ty::Scope => "dng_scope*".into(),
            Ty::JoinHandle(_) => "dng_thread*".into(),
            Ty::Sender(_) | Ty::Receiver(_) => "dng_chan*".into(),
            Ty::Rc(..) | Ty::Weak(_) => "dng_rc*".into(),
            Ty::Unit | Ty::Never => "void".into(),
            Ty::Bool => "bool".into(),
            Ty::Char => "uint32_t".into(),
            Ty::Int(k) => int_cty(*k),
            Ty::Float(FloatTy::F32) => "float".into(),
            Ty::Float(FloatTy::F64) => "double".into(),
            Ty::Str => "dng_str".into(),
            Ty::List(e) => format!("dng_{}", self.list_key(e)),
            Ty::Dict(k, v) => format!("dng_{}", self.dict_key(k, v)),
            Ty::Adt(id) => self.adt_cname(*id),
            Ty::Ref(i) | Ty::Ptr(i) => format!("{}*", self.cty(i)),
        }
    }

    /// Copied bitwise, never dropped: Copy types, C structs, join handles (the scope owns them).
    fn pod(&self, t: &Ty) -> bool {
        t.is_copy()
            || matches!(t, Ty::JoinHandle(_))
            || matches!(t, Ty::Adt(id) if self.p.types[*id].c_name.is_some())
    }

    fn drops_rc(&self, t: &Ty, seen: &mut Vec<TypeId>) -> bool {
        match t {
            Ty::Rc(..) | Ty::Clo(..) => true,
            Ty::List(e) | Ty::Array(e, _) | Ty::Sender(e) | Ty::Receiver(e) => {
                self.drops_rc(e, seen)
            }
            Ty::Dict(k, v) => self.drops_rc(k, seen) || self.drops_rc(v, seen),
            Ty::Adt(id) => {
                if seen.contains(id) {
                    return false;
                }
                seen.push(*id);
                match &self.p.types[*id].kind {
                    TypeDefKind::Struct { fields, .. } => {
                        fields.iter().any(|(_, t)| self.drops_rc(t, seen))
                    }
                    TypeDefKind::Enum { variants } => variants
                        .iter()
                        .any(|(_, ts)| ts.iter().any(|t| self.drops_rc(t, seen))),
                }
            }
            _ => false,
        }
    }

    /// C member name of struct field `n` of ADT `id`.
    fn field(&self, id: TypeId, n: usize) -> String {
        match (&self.p.types[id].c_name, &self.p.types[id].kind) {
            (Some(_), TypeDefKind::Struct { fields, .. }) => fields[n].0.clone(),
            _ => format!("f{n}"),
        }
    }

    /// Lvalue of field `n` of ADT `id` at `base` (`x.` or `v->`). A C array field of a C struct
    /// is viewed as the dng array struct (same layout: a single `T v[N]` member).
    fn field_lv(&mut self, id: TypeId, n: usize, base: &str) -> String {
        let name = self.field(id, n);
        let td = &self.p.types[id];
        if let (Some(_), TypeDefKind::Struct { fields, .. }) = (&td.c_name, &td.kind) {
            if let t @ Ty::Array(..) = &fields[n].1 {
                let t = t.clone();
                return format!("(*({}*)&{base}{name})", self.cty(&t));
            }
        }
        format!("{base}{name}")
    }

    fn is_aggregate(t: &Ty) -> bool {
        matches!(
            t,
            Ty::Str | Ty::List(_) | Ty::Dict(..) | Ty::Adt(_) | Ty::Fn(..) | Ty::Array(..)
        )
    }

    fn zero(&mut self, t: &Ty) -> String {
        let c = self.cty(t);
        if Self::is_aggregate(t) {
            format!("(({c}){{0}})")
        } else {
            format!("(({c})0)")
        }
    }

    /// ADTs in by-value dependency order.
    fn adt_order(&self) -> Vec<TypeId> {
        fn visit(p: &Program, id: TypeId, state: &mut Vec<u8>, out: &mut Vec<TypeId>) {
            match state[id] {
                2 => return,
                1 => panic!(
                    "dng-cgen: type `{}` contains itself by value",
                    p.types[id].name
                ),
                _ => {}
            }
            state[id] = 1;
            for t in field_tys(&p.types[id]) {
                if let Ty::Adt(d) = t {
                    visit(p, *d, state, out);
                }
            }
            state[id] = 2;
            out.push(id);
        }
        let mut state = vec![0u8; self.p.types.len()];
        let mut out = Vec::new();
        for id in 0..self.p.types.len() {
            visit(self.p, id, &mut state, &mut out);
        }
        out
    }

    fn adt_def(&mut self, id: TypeId) -> String {
        let name = self.adt_cname(id);
        let mut o = format!("struct {name} {{");
        match &self.p.types[id].kind {
            TypeDefKind::Struct { fields, .. } => {
                if fields.is_empty() {
                    o.push_str(" uint8_t dng_empty;");
                }
                for (i, (_, t)) in fields.iter().enumerate() {
                    let _ = write!(o, " {} f{i};", self.cty(t));
                }
            }
            TypeDefKind::Enum { variants } => {
                o.push_str(" uint32_t tag;");
                if variants.iter().any(|(_, ts)| !ts.is_empty()) {
                    o.push_str(" union {");
                    for (v, (_, ts)) in variants.iter().enumerate() {
                        if ts.is_empty() {
                            continue;
                        }
                        o.push_str(" struct {");
                        for (i, t) in ts.iter().enumerate() {
                            let _ = write!(o, " {} f{i};", self.cty(t));
                        }
                        let _ = write!(o, " }} v{v};");
                    }
                    o.push_str(" } u;");
                }
            }
        }
        o.push_str(" };\n");
        o
    }

    // ------------------------------------------------------------ per-type helper calls

    /// `void (*)(void*)` dropping a `t` behind a pointer (thread results, channel buffers).
    fn drop_fn(&mut self, t: &Ty) -> String {
        if self.pod(t) {
            return "NULL".into();
        }
        let (k, c) = (self.key(t), self.cty(t));
        let name = format!("dng_dropv_{k}");
        let def = format!("static void {name}(void* p) {{ dng_drop_{k}(({c}*)p); }}\n");
        self.thread_helpers.insert(name.clone(), def);
        name
    }

    /// Statement dropping lvalue `lv` of type `t` (empty for Copy types).
    fn drop_stmt(&mut self, t: &Ty, lv: &str) -> String {
        if self.pod(t) {
            return String::new();
        }
        format!("dng_drop_{}(&({lv}));", self.key(t))
    }
    /// Expression deep-copying lvalue `lv` of type `t`.
    fn clone_val(&mut self, t: &Ty, lv: &str) -> String {
        if self.pod(t) {
            return lv.to_string();
        }
        format!("dng_clone_{}(&({lv}))", self.key(t))
    }
    /// Statement appending the nested display of lvalue `lv` to builder pointer `sb`.
    fn fmt_stmt(&mut self, t: &Ty, lv: &str, sb: &str) -> String {
        match t {
            Ty::Unit | Ty::Never => String::new(),
            Ty::Ref(i) => self.fmt_stmt(i, &format!("(*{lv})"), sb),
            Ty::Ptr(_) | Ty::CFn(..) => format!("dng_sb_ptr({sb}, (const void*)({lv}));"),
            _ => format!("dng_fmt_{}({sb}, &({lv}));", self.key(t)),
        }
    }

    fn adt_helpers(&mut self, id: TypeId, protos: &mut String, o: &mut String) {
        let k = self.adt_key(id);
        let c = self.adt_cname(id);
        let p = self.p;
        let td = &p.types[id];
        let c_struct = td.c_name.is_some();
        if !c_struct {
            let _ = writeln!(protos, "static void dng_drop_{k}({c}* v);");
            let _ = writeln!(protos, "static {c} dng_clone_{k}(const {c}* v);");
        }
        let _ = writeln!(protos, "static void dng_fmt_{k}(dng_sb* sb, const {c}* v);");
        let disp = td.name.split('[').next().unwrap_or("").to_string();
        let (mut drop, mut clone, mut fmt) = (String::new(), String::new(), String::new());
        let lit = |s: &str| format!("dng_sb_lit(sb, {}, {});", c_lit(s), s.len());
        match &td.kind {
            TypeDefKind::Struct { .. } if td.c_union => {
                fmt.push_str(&lit(&format!("{disp}(..)")));
            }
            TypeDefKind::Struct { fields, is_tuple } => {
                fmt.push_str(&lit(&if *is_tuple {
                    "(".to_string()
                } else {
                    format!("{disp}(")
                }));
                for (i, (name, t)) in fields.iter().enumerate() {
                    let lv = self.field_lv(id, i, "v->");
                    drop.push_str(&self.drop_stmt(t, &lv));
                    if !self.pod(t) {
                        let _ = write!(clone, " r.f{i} = {};", self.clone_val(t, &lv));
                    }
                    if i > 0 {
                        fmt.push_str(&lit(", "));
                    }
                    if !*is_tuple {
                        fmt.push_str(&lit(&format!("{name}=")));
                    }
                    fmt.push_str(&self.fmt_stmt(t, &lv, "sb"));
                }
                if *is_tuple && fields.len() == 1 {
                    fmt.push_str(&lit(","));
                }
                fmt.push_str(&lit(")"));
            }
            TypeDefKind::Enum { variants } => {
                drop.push_str("switch (v->tag) {");
                clone.push_str(" switch (v->tag) {");
                fmt.push_str("switch (v->tag) {");
                for (vi, (vname, ts)) in variants.iter().enumerate() {
                    let _ = write!(drop, " case {vi}u:");
                    let _ = write!(clone, " case {vi}u:");
                    let _ = write!(fmt, " case {vi}u: {}", lit(vname));
                    if !ts.is_empty() {
                        fmt.push_str(&lit("("));
                    }
                    for (i, t) in ts.iter().enumerate() {
                        let lv = format!("v->u.v{vi}.f{i}");
                        drop.push_str(&self.drop_stmt(t, &lv));
                        if !self.pod(t) {
                            let _ = write!(clone, " r.u.v{vi}.f{i} = {};", self.clone_val(t, &lv));
                        }
                        if i > 0 {
                            fmt.push_str(&lit(", "));
                        }
                        fmt.push_str(&self.fmt_stmt(t, &lv, "sb"));
                    }
                    if !ts.is_empty() {
                        fmt.push_str(&lit(")"));
                    }
                    drop.push_str(" break;");
                    clone.push_str(" break;");
                    fmt.push_str(" break;");
                }
                drop.push_str(" default: break; }");
                clone.push_str(" default: break; }");
                fmt.push_str(" default: break; }");
            }
        }
        if !c_struct {
            let _ = writeln!(
                o,
                "static void dng_drop_{k}({c}* v) {{ {drop} memset(v, 0, sizeof *v); }}"
            );
            let _ = writeln!(
                o,
                "static {c} dng_clone_{k}(const {c}* v) {{ {c} r = *v;{clone} return r; }}"
            );
        }
        let _ = writeln!(
            o,
            "static void dng_fmt_{k}(dng_sb* sb, const {c}* v) {{ {fmt} }}"
        );
    }

    fn array_helpers(&mut self, i: usize, protos: &mut String, o: &mut String) {
        let (elem, n, k) = self.arrays[i].clone();
        let c = format!("dng_{k}");
        let _ = writeln!(protos, "static void dng_fmt_{k}(dng_sb* sb, const {c}* v);");
        let fe = self.fmt_stmt(&elem, "v->v[i]", "sb");
        let _ = writeln!(
            o,
            "static void dng_fmt_{k}(dng_sb* sb, const {c}* v) {{ dng_sb_byte(sb, '['); for (int64_t i = 0; i < {n}; i++) {{ if (i > 0) dng_sb_lit(sb, \", \", 2); {fe} }} dng_sb_byte(sb, ']'); }}"
        );
    }

    fn list_helpers(&mut self, i: usize, protos: &mut String, o: &mut String) {
        let (elem, k) = self.lists[i].clone();
        let c = format!("dng_{k}");
        let e = self.cty(&elem);
        let _ = writeln!(protos, "static void dng_drop_{k}({c}* v);");
        let _ = writeln!(protos, "static {c} dng_clone_{k}(const {c}* v);");
        let _ = writeln!(protos, "static void dng_fmt_{k}(dng_sb* sb, const {c}* v);");
        let drop_e = self.drop_stmt(&elem, "v->data[i]");
        let drop_loop = if drop_e.is_empty() {
            String::new()
        } else {
            format!("for (int64_t i = 0; i < v->len; i++) {drop_e} ")
        };
        let _ = writeln!(o, "static void dng_drop_{k}({c}* v) {{ {drop_loop}dng_free(v->data); memset(v, 0, sizeof *v); }}");
        let copy = if self.pod(&elem) {
            format!("memcpy(r.data, v->data, (size_t)v->len * sizeof({e}));")
        } else {
            format!(
                "for (int64_t i = 0; i < v->len; i++) r.data[i] = {};",
                self.clone_val(&elem, "v->data[i]")
            )
        };
        let _ = writeln!(
            o,
            "static {c} dng_clone_{k}(const {c}* v) {{ {c} r = {{0}}; if (v->len > 0) {{ r.data = ({e}*)dng_alloc((size_t)v->len * sizeof({e})); {copy} r.len = v->len; r.cap = v->len; }} return r; }}"
        );
        let fe = self.fmt_stmt(&elem, "v->data[i]", "sb");
        let _ = writeln!(
            o,
            "static void dng_fmt_{k}(dng_sb* sb, const {c}* v) {{ dng_sb_byte(sb, '['); for (int64_t i = 0; i < v->len; i++) {{ if (i > 0) dng_sb_lit(sb, \", \", 2); {fe} }} dng_sb_byte(sb, ']'); }}"
        );
        let _ = writeln!(
            o,
            "static inline void dng_push_{k}({c}* l, {e} x) {{ if (l->len == l->cap) l->data = ({e}*)dng_grow(l->data, &l->cap, sizeof({e})); l->data[l->len++] = x; }}"
        );
        let append = if self.pod(&elem) {
            format!("memcpy(l->data + l->len, o->data, (size_t)n * sizeof({e}));")
        } else {
            let cl = self.clone_val(&elem, "o->data[i]");
            format!("for (int64_t i = 0; i < n; i++) l->data[l->len + i] = {cl};")
        };
        let _ = writeln!(
            o,
            "static void dng_extend_{k}({c}* l, const {c}* o) {{ int64_t n = o->len; if (n <= 0) return; if (n > l->cap - l->len) l->data = ({e}*)dng_reserve(l->data, &l->cap, l->len, n, sizeof({e})); {append} l->len += n; }}"
        );
        let _ = writeln!(
            o,
            "static inline {e} dng_remove_{k}({c}* l, int64_t i, const char* L) {{ dng_idx(i, l->len, L); {e} r = l->data[i]; memmove(l->data + i, l->data + i + 1, (size_t)(l->len - i - 1) * sizeof({e})); l->len--; return r; }}"
        );
        let _ = writeln!(
            o,
            "static inline void dng_insert_{k}({c}* l, int64_t i, {e} x, const char* L) {{ if (i < 0 || i > l->len) dng_panic_index(i, l->len, L); if (l->len == l->cap) l->data = ({e}*)dng_grow(l->data, &l->cap, sizeof({e})); memmove(l->data + i + 1, l->data + i, (size_t)(l->len - i) * sizeof({e})); l->data[i] = x; l->len++; }}"
        );
        let _ = writeln!(
            o,
            "static inline void dng_clear_{k}({c}* v) {{ {drop_loop}v->len = 0; }}"
        );
    }

    fn dict_helpers(&mut self, i: usize, protos: &mut String, o: &mut String) {
        let (kt, vt, k) = self.dicts[i].clone();
        let c = format!("dng_{k}");
        let (kc, vc) = (self.cty(&kt), self.cty(&vt));
        let hash = |x: &str| match kt {
            Ty::Str => format!("dng_hash_str({x})"),
            _ => format!("dng_hash_int((uint64_t)({x}))"),
        };
        let eq = |a: &str, b: &str| match kt {
            Ty::Str => format!("dng_str_eq({a}, {b})"),
            _ => format!("{a} == {b}"),
        };
        let _ = writeln!(protos, "static void dng_drop_{k}({c}* v);");
        let _ = writeln!(protos, "static {c} dng_clone_{k}(const {c}* v);");
        let _ = writeln!(protos, "static void dng_fmt_{k}(dng_sb* sb, const {c}* v);");
        let drop_kv = format!(
            "{}{}",
            self.drop_stmt(&kt, "v->keys[i]"),
            self.drop_stmt(&vt, "v->vals[i]")
        );
        let drop_loop = if drop_kv.is_empty() {
            String::new()
        } else {
            format!("for (int64_t i = 0; i < v->used; i++) if (!DNG_DDEAD(v, i)) {{ {drop_kv} }} ")
        };
        let _ = writeln!(
            o,
            "static void dng_drop_{k}({c}* v) {{ {drop_loop}dng_free(v->keys); dng_free(v->vals); dng_free(v->idx); dng_free(v->dead); memset(v, 0, sizeof *v); }}"
        );
        let _ = writeln!(
            o,
            "static void dng_fmt_{k}(dng_sb* sb, const {c}* v) {{ dng_sb_byte(sb, '{{'); bool first = true; for (int64_t i = 0; i < v->used; i++) {{ if (DNG_DDEAD(v, i)) continue; if (!first) dng_sb_lit(sb, \", \", 2); first = false; {} dng_sb_lit(sb, \": \", 2); {} }} dng_sb_byte(sb, '}}'); }}",
            self.fmt_stmt(&kt, "v->keys[i]", "sb"),
            self.fmt_stmt(&vt, "v->vals[i]", "sb")
        );
        let _ = writeln!(
            o,
            "static int64_t dng_dfind_{k}(const {c}* d, {kc} key) {{ if (d->icap == 0) return -1; uint64_t m = (uint64_t)d->icap - 1; uint64_t hv = {}; uint32_t t = (uint32_t)hv; for (uint64_t h = hv >> (64 - __builtin_ctzll((uint64_t)d->icap));; h = (h + 1) & m) {{ uint64_t e = (uint64_t)d->idx[h]; if (e == 0) return -1; if ((uint32_t)(e >> 32) == t && {}) return (int64_t)(uint32_t)e - 1; }} }}",
            hash("key"),
            eq("d->keys[(uint32_t)e - 1]", "key")
        );
        let _ = writeln!(
            o,
            "static void dng_dslot_{k}({c}* d, int64_t i) {{ uint64_t m = (uint64_t)d->icap - 1; uint64_t hv = {}; uint64_t h = hv >> (64 - __builtin_ctzll((uint64_t)d->icap)); while (d->idx[h] != 0) h = (h + 1) & m; d->idx[h] = (int64_t)(((hv & 0xFFFFFFFFu) << 32) | (uint64_t)(i + 1)); }}",
            hash("d->keys[i]")
        );
        let _ = writeln!(
            o,
            "static void dng_dreindex_{k}({c}* d, int64_t icap) {{ dng_hash_init(); if (icap != d->icap) {{ dng_free(d->idx); d->idx = (int64_t*)dng_realloc_n(NULL, icap, sizeof(int64_t)); d->icap = icap; }} memset(d->idx, 0, (size_t)icap * sizeof(int64_t)); for (int64_t i = 0; i < d->used; i++) dng_dslot_{k}(d, i); }}"
        );
        let _ = writeln!(
            o,
            "static {c} dng_clone_{k}(const {c}* v) {{
    {c} r = {{0}};
    if (v->len == 0) return r;
    r.keys = ({kc}*)dng_realloc_n(NULL, v->len, sizeof({kc}));
    r.vals = ({vc}*)dng_realloc_n(NULL, v->len, sizeof({vc}));
    for (int64_t i = 0; i < v->used; i++) {{ if (DNG_DDEAD(v, i)) continue; r.keys[r.used] = {}; r.vals[r.used] = {}; r.used++; }}
    r.len = r.cap = v->len;
    if (v->used == v->len) {{
        r.idx = (int64_t*)dng_realloc_n(NULL, v->icap, sizeof(int64_t));
        memcpy(r.idx, v->idx, (size_t)v->icap * sizeof(int64_t));
        r.icap = v->icap;
    }} else dng_dreindex_{k}(&r, v->icap);
    return r;
}}",
            self.clone_val(&kt, "v->keys[i]"),
            self.clone_val(&vt, "v->vals[i]")
        );
        let _ = writeln!(
            o,
            "static void dng_dcompact_{k}({c}* d) {{
    int64_t n = 0;
    for (int64_t i = 0; i < d->used; i++) {{
        if (DNG_DDEAD(d, i)) continue;
        if (n != i) {{ d->keys[n] = d->keys[i]; d->vals[n] = d->vals[i]; }}
        n++;
    }}
    d->used = n;
    dng_free(d->dead);
    d->dead = NULL;
    dng_dreindex_{k}(d, d->icap);
}}"
        );
        let _ = writeln!(
            o,
            "static void dng_dinsert_{k}({c}* d, {kc} key, {vc} val) {{
    int64_t i = dng_dfind_{k}(d, key);
    if (i >= 0) {{ {}{} d->vals[i] = val; return; }}
    if (d->used == d->cap) {{
        if (d->used - d->len > d->cap / 4) dng_dcompact_{k}(d);
        else {{
            int64_t c = d->cap ? d->cap * 2 : 4;
            d->keys = ({kc}*)dng_realloc_n(d->keys, c, sizeof({kc}));
            d->vals = ({vc}*)dng_realloc_n(d->vals, c, sizeof({vc}));
            if (d->dead) {{
                d->dead = (uint64_t*)dng_realloc_n(d->dead, DNG_DWORDS(c), 8);
                memset(d->dead + DNG_DWORDS(d->cap), 0, (size_t)(DNG_DWORDS(c) - DNG_DWORDS(d->cap)) * 8);
            }}
            d->cap = c;
        }}
    }}
    if ((uint64_t)d->used >= UINT32_MAX) dng_panic_oom();
    d->keys[d->used] = key; d->vals[d->used] = val; d->used++; d->len++;
    if (d->len * 2 <= d->icap) {{ dng_dslot_{k}(d, d->used - 1); return; }}
    int64_t icap = d->icap ? d->icap * 2 : 8;
    if (d->used != d->len) dng_dcompact_{k}(d);
    dng_dreindex_{k}(d, icap);
}}",
            self.drop_stmt(&kt, "key"),
            self.drop_stmt(&vt, "d->vals[i]")
        );
        let _ = writeln!(
            o,
            "static bool dng_dremove_{k}({c}* d, {kc} key, {vc}* out) {{
    int64_t i = dng_dfind_{k}(d, key);
    if (i < 0) return false;
    uint64_t m = (uint64_t)d->icap - 1;
    int shift = 64 - __builtin_ctzll((uint64_t)d->icap);
    uint64_t hole = {} >> shift;
    while ((uint32_t)d->idx[hole] != (uint32_t)(i + 1)) hole = (hole + 1) & m;
    for (uint64_t h = (hole + 1) & m; d->idx[h] != 0; h = (h + 1) & m) {{
        int64_t e = (int64_t)(uint32_t)d->idx[h] - 1;
        uint64_t home = {} >> shift;
        if (((h - home) & m) >= ((h - hole) & m)) {{ d->idx[hole] = d->idx[h]; hole = h; }}
    }}
    d->idx[hole] = 0;
    *out = d->vals[i];
    {}
    d->len--;
    if (i == d->used - 1) d->used--;
    else {{
        if (!d->dead) {{
            d->dead = (uint64_t*)dng_realloc_n(NULL, DNG_DWORDS(d->cap), 8);
            memset(d->dead, 0, (size_t)DNG_DWORDS(d->cap) * 8);
        }}
        d->dead[i >> 6] |= UINT64_C(1) << (i & 63);
    }}
    while (d->used > 0 && DNG_DDEAD(d, d->used - 1)) {{ d->used--; d->dead[d->used >> 6] &= ~(UINT64_C(1) << (d->used & 63)); }}
    if (d->used - d->len > 32 && d->used - d->len > d->len) dng_dcompact_{k}(d);
    return true;
}}",
            hash("key"),
            hash("d->keys[e]"),
            self.drop_stmt(&kt, "d->keys[i]")
        );
        let miss = "khóa không tồn tại: ";
        let _ = writeln!(
            o,
            "static {vc} dng_dat_{k}(const {c}* d, {kc} key, const char* L) {{ int64_t i = dng_dfind_{k}(d, key); if (i < 0) {{ dng_sb sb = {{0}}; dng_sb_lit(&sb, {}, {}); {} dng_panic_at(L, (const char*)(sb.mem + 2), sb.len); }} return {}; }}",
            c_lit(miss),
            miss.len(),
            self.fmt_stmt(&kt, "key", "&sb"),
            self.clone_val(&vt, "d->vals[i]")
        );
        let _ = writeln!(
            o,
            "static {vc}* dng_dref_{k}({c}* d, {kc} key, const char* L) {{ int64_t i = dng_dfind_{k}(d, key); if (i < 0) {{ dng_sb sb = {{0}}; dng_sb_lit(&sb, {}, {}); {} dng_panic_at(L, (const char*)(sb.mem + 2), sb.len); }} return &d->vals[i]; }}",
            c_lit(miss),
            miss.len(),
            self.fmt_stmt(&kt, "key", "&sb")
        );
        let drop_loop = drop_loop.replace("v->", "d->").replace("(v,", "(d,");
        let _ = writeln!(
            o,
            "static void dng_clear_{k}({c}* d) {{ {drop_loop}d->len = d->used = 0; dng_free(d->dead); d->dead = NULL; if (d->icap > 0) memset(d->idx, 0, (size_t)d->icap * sizeof(int64_t)); }}"
        );
    }

    // ------------------------------------------------------------ functions

    fn local_name(f: &Func, i: LocalId) -> String {
        format!("l{i}_{}", sanitize(&f.locals[i].name))
    }

    fn func_sig(&mut self, id: FuncId, f: &Func) -> String {
        let name = self.func_cname(id);
        self.sig(&name, f, !f.captures.is_empty())
    }
    /// Signature of the closure entry of `f`: itself if it has captures, else its trampoline.
    fn closure_sig(&mut self, id: FuncId, f: &Func) -> String {
        let name = self.closure_code(id);
        self.sig(&name, f, true)
    }
    /// Name of the C constructor `dng_mkclo_F(captured values...) -> dng_clo*` of closure func `fid`
    /// (defining its environment struct and drop function on first use).
    fn clo_ctor(&mut self, fid: FuncId) -> String {
        let name = format!("dng_mkclo_{fid}");
        if self.thread_helpers.contains_key(&name) {
            return name;
        }
        let target = &self.p.funcs[fid];
        if target.captures.is_empty() {
            self.tramps.insert(fid);
        }
        let tys: Vec<Ty> = target
            .captures
            .iter()
            .map(|&l| match &target.locals[l].ty {
                Ty::Ref(t) => (**t).clone(),
                t => t.clone(),
            })
            .collect();
        let code = self.closure_code(fid);
        let n = tys.len();
        let mut def = format!("struct dng_cenv_{fid} {{ dng_clo h; void* p[{}];", n + 1);
        let (mut drops, mut params, mut init) = (String::new(), vec![], String::new());
        for (i, t) in tys.iter().enumerate() {
            let c = self.cty(t);
            let _ = write!(def, " {c} c{i};");
            drops.push_str(&self.drop_stmt(t, &format!("e->c{i}")));
            params.push(format!("{c} c{i}"));
            let _ = write!(init, " e->c{i} = c{i}; e->p[{i}] = &e->c{i};");
        }
        let params = if params.is_empty() {
            "void".to_string()
        } else {
            params.join(", ")
        };
        let _ = write!(
            def,
            " }};\nstatic void dng_cdrop_{fid}(dng_clo* c) {{ struct dng_cenv_{fid}* e = (struct dng_cenv_{fid}*)c; (void)e; {drops} }}\nstatic dng_clo* {name}({params}) {{ struct dng_cenv_{fid}* e = (struct dng_cenv_{fid}*)dng_alloc(sizeof *e); e->h.rc = 0; e->h.code = (dng_code){code}; e->h.drop = dng_cdrop_{fid}; e->h.env = e->p; e->h.envn = {n};{init} return &e->h; }}\n"
        );
        self.thread_helpers.insert(name.clone(), def);
        name
    }
    fn closure_code(&self, id: FuncId) -> String {
        let n = self.func_cname(id);
        if self.p.funcs[id].captures.is_empty() {
            format!("{n}_tr")
        } else {
            n
        }
    }
    /// C signature; closure code takes the environment (`void** dng_env`) first.
    fn sig(&mut self, name: &str, f: &Func, env: bool) -> String {
        let ret = self.cty(&f.ret);
        let mut params: Vec<String> = f
            .params
            .iter()
            .map(|&l| format!("{} {}", self.cty(&f.locals[l].ty), Self::local_name(f, l)))
            .collect();
        if env {
            params.insert(0, "void** dng_env".into());
        }
        let params = if params.is_empty() {
            "void".to_string()
        } else {
            params.join(", ")
        };
        let nr = if f.ret == Ty::Never { "_Noreturn " } else { "" };
        let st = if f.extern_c.is_some() { "" } else { "static " };
        format!("{st}{nr}{ret} {name}({params})")
    }
    /// C function pointer type of closure code `fn(ps) -> ret`.
    fn fn_ptr(&mut self, ps: &[Ty], ret: &Ty) -> String {
        let mut a = vec!["void**".to_string()];
        a.extend(ps.iter().map(|t| self.cty(t)));
        format!("{} (*)({})", self.cty(ret), a.join(", "))
    }

    /// Locals a registered function puts in its cleanup frame, and which of them are consumed temps.
    /// Owners (params, locals the IR drops) are always safe: the IR zeroes them when it moves out.
    /// Other droppable locals are moved-from temps: a statement that reads one whole zeroes it
    /// first (`stmt`), unless the function also moves out of one of its fields (then it is skipped).
    fn reg_slots(&mut self, f: &Func) -> (Vec<LocalId>, HashSet<LocalId>) {
        let mut dropped = HashSet::new();
        let mut partial = HashSet::new();
        walk_stmts(&f.body, &mut |s| {
            if let Stmt::Drop(Place::Local(l)) = s {
                dropped.insert(*l);
            }
            for op in stmt_ops(s) {
                if let Operand::Copy(
                    pl @ (Place::Field(..)
                    | Place::VariantField(..)
                    | Place::Index(..)
                    | Place::IndexU(..)),
                ) = op
                {
                    if !self.pod(&self.place_ty(f, pl)) {
                        partial.insert(place_root(pl));
                    }
                }
            }
        });
        let (mut slots, mut temps) = (vec![], HashSet::new());
        for (l, loc) in f.locals.iter().enumerate() {
            if self.pod(&loc.ty) || f.captures.contains(&l) {
                continue;
            }
            if f.params.contains(&l) || dropped.contains(&l) {
                slots.push(l);
            } else if !partial.contains(&l) {
                slots.push(l);
                temps.insert(l);
            }
        }
        (slots, temps)
    }

    /// `DNG_BT_SITE(loc) ` before a call into Dungeon code: the call site the callee records.
    fn bt_site(&self) -> String {
        if self.bt {
            format!("DNG_BT_SITE({}) ", self.loc)
        } else {
            String::new()
        }
    }

    fn func(&mut self, id: FuncId, f: &Func, o: &mut String) {
        self.tmp = 0;
        self.loc = "NULL".into();
        let (slots, temps) = if self.reg.contains(&id) {
            self.reg_slots(f)
        } else {
            (vec![], HashSet::new())
        };
        self.cur_reg = !slots.is_empty();
        self.cons = temps;
        if self.cur_reg {
            let mut drops = String::new();
            for (i, &l) in slots.iter().enumerate() {
                let t = f.locals[l].ty.clone();
                let c = self.cty(&t);
                drops.push_str(&self.drop_stmt(&t, &format!("(*({c}*)s[{i}])")));
            }
            let _ = write!(
                o,
                "#ifndef DNG_NO_CB_CATCH\nstatic void dng_fd{id}(void** s) {{ (void)s; {drops} }}\n#endif\n"
            );
        }
        o.push_str(&self.func_sig(id, f));
        o.push_str(" {\n");
        let mut body = String::new();
        for (n, &c) in f.captures.iter().enumerate() {
            let _ = writeln!(
                body,
                "    {} = ({})dng_env[{n}];",
                Self::local_name(f, c),
                self.cty(&f.locals[c].ty)
            );
        }
        self.block(f, &f.body, 1, &mut body);
        o.push_str(&std::mem::take(&mut self.hoist));
        for (i, l) in f.locals.iter().enumerate() {
            if f.params.contains(&i) {
                continue;
            }
            let init = if Self::is_aggregate(&l.ty) {
                "{0}"
            } else {
                "0"
            };
            let _ = writeln!(
                o,
                "    {} {} = {init};",
                self.cty(&l.ty),
                Self::local_name(f, i)
            );
        }
        let _ = writeln!(o, "    DNG_BT_ENTER({});", c_lit(&f.name));
        if self.cur_reg {
            let ptrs: Vec<String> = slots
                .iter()
                .map(|&l| format!("&{}", Self::local_name(f, l)))
                .collect();
            let _ = writeln!(o, "    DNG_FR_ENTER(dng_fd{id}, {})", ptrs.join(", "));
        }
        o.push_str(&body);
        if f.ret != Ty::Unit {
            o.push_str("    dng_panic_cstr(\"unreachable\");\n");
        } else {
            if self.cur_reg {
                o.push_str("    DNG_FR_LEAVE();\n");
            }
            o.push_str("    DNG_BT_LEAVE();\n");
        }
        self.cur_reg = false;
        o.push_str("}\n\n");
    }

    fn block(&mut self, f: &Func, stmts: &[Stmt], ind: usize, o: &mut String) {
        // A location only holds inside one straight-line run (the front re-emits `SetLoc` after
        // every nested block), so it never leaks into or out of a block.
        self.loc = "NULL".into();
        for s in stmts {
            self.stmt(f, s, ind, o);
        }
        self.loc = "NULL".into();
    }

    fn stmt(&mut self, f: &Func, s: &Stmt, ind: usize, o: &mut String) {
        let pad = "    ".repeat(ind);
        match s {
            Stmt::Assign(place, rv) => {
                let dst = self.place(f, place);
                let mv = self.consume(f, rv);
                let mut pre = String::new();
                let e = self.rvalue(f, rv, &mut pre);
                self.sub.clear();
                if pre.is_empty() && mv.is_empty() {
                    let _ = writeln!(o, "{pad}{dst} = {e};");
                } else {
                    let _ = writeln!(o, "{pad}{{ {mv}{pre}{dst} = {e}; }}");
                }
            }
            Stmt::Eval(Rvalue::Builtin(Builtin::SetLoc, args, _)) => {
                let Operand::Const(Const::Str(s)) = &args[0] else {
                    panic!("dng-cgen: SetLoc needs a str literal")
                };
                self.loc = c_lit(s);
            }
            Stmt::Eval(rv) => {
                let mv = self.consume(f, rv);
                let mut pre = String::new();
                let e = self.rvalue(f, rv, &mut pre);
                self.sub.clear();
                if pre.is_empty() && mv.is_empty() {
                    let _ = writeln!(o, "{pad}(void)({e});");
                } else {
                    let _ = writeln!(o, "{pad}{{ {mv}{pre}(void)({e}); }}");
                }
            }
            Stmt::Drop(place) => {
                let t = self.place_ty(f, place);
                let lv = self.place(f, place);
                let d = self.drop_stmt(&t, &lv);
                if !d.is_empty() {
                    let _ = writeln!(o, "{pad}{d}");
                }
            }
            Stmt::If { cond, then, els } => {
                let (c, _) = self.operand_val(f, cond);
                let _ = writeln!(o, "{pad}if ({c}) {{");
                self.block(f, then, ind + 1, o);
                if !els.is_empty() {
                    let _ = writeln!(o, "{pad}}} else {{");
                    self.block(f, els, ind + 1, o);
                }
                let _ = writeln!(o, "{pad}}}");
            }
            Stmt::Loop(body) => {
                let _ = writeln!(o, "{pad}for (;;) {{");
                self.block(f, body, ind + 1, o);
                let _ = writeln!(o, "{pad}}}");
            }
            Stmt::Break => {
                let _ = writeln!(o, "{pad}break;");
            }
            Stmt::Continue => {
                let _ = writeln!(o, "{pad}continue;");
            }
            Stmt::Return(None) if self.cur_reg => {
                let _ = writeln!(o, "{pad}{{ DNG_FR_LEAVE(); DNG_BT_LEAVE(); return; }}");
            }
            Stmt::Return(None) => {
                let _ = writeln!(o, "{pad}{{ DNG_BT_LEAVE(); return; }}");
            }
            Stmt::Return(Some(op)) => {
                let (e, _) = self.operand(f, op);
                let c = self.cty(&f.ret);
                let fr = if self.cur_reg { "DNG_FR_LEAVE(); " } else { "" };
                let _ = writeln!(
                    o,
                    "{pad}{{ {c} dng_rv = {e}; {fr}DNG_BT_LEAVE(); return dng_rv; }}"
                );
            }
            Stmt::Switch {
                scrut,
                cases,
                default,
            } => {
                // if/else chain, not C `switch`, so Break/Continue keep targeting the Loop.
                let (e, _) = self.place_deref(f, scrut);
                let t = self.fresh();
                let _ = writeln!(o, "{pad}{{ uint32_t {t} = {e}.tag;");
                for (n, (tag, body)) in cases.iter().enumerate() {
                    let kw = if n == 0 { "if" } else { "} else if" };
                    let _ = writeln!(o, "{pad}{kw} ({t} == {tag}u) {{");
                    self.block(f, body, ind + 1, o);
                }
                if cases.is_empty() {
                    let _ = writeln!(o, "{pad}(void){t}; {{");
                } else {
                    let _ = writeln!(o, "{pad}}} else {{");
                }
                self.block(f, default, ind + 1, o);
                let _ = writeln!(o, "{pad}}} }}");
            }
        }
    }

    /// Declarations moving every consumed temp `rv` reads whole into a fresh copy (and zeroing the
    /// temp), so a callee that owns the value is the only frame that drops it.
    fn consume(&mut self, f: &Func, rv: &Rvalue) -> String {
        let mut mv = String::new();
        if !self.cur_reg {
            return mv;
        }
        for op in rv_ops(rv) {
            let Operand::Copy(Place::Local(t)) = op else {
                continue;
            };
            if self.cons.contains(t) && !self.sub.contains_key(t) {
                let ty = f.locals[*t].ty.clone();
                let (c, z, n) = (self.cty(&ty), self.zero(&ty), self.fresh());
                let name = Self::local_name(f, *t);
                let _ = write!(mv, "{c} {n} = {name}; {name} = {z}; ");
                self.sub.insert(*t, n);
            }
        }
        mv
    }

    fn fresh(&mut self) -> String {
        self.tmp += 1;
        format!("dng_tmp{}", self.tmp)
    }

    // ------------------------------------------------------------ places & operands

    fn place_ty(&self, f: &Func, p: &Place) -> Ty {
        match p {
            Place::Local(l) => f.locals[*l].ty.clone(),
            Place::Deref(i) => match self.place_ty(f, i) {
                Ty::Ref(t) => *t,
                t => panic!("dng-cgen: Deref of non-Ref type {t:?}"),
            },
            Place::Field(i, n) => match peel(&self.place_ty(f, i)) {
                Ty::Adt(id) => match &self.p.types[*id].kind {
                    TypeDefKind::Struct { fields, .. } => fields[*n].1.clone(),
                    _ => panic!("dng-cgen: Field on enum"),
                },
                t => panic!("dng-cgen: Field on {t:?}"),
            },
            Place::VariantField(i, v, n) => match peel(&self.place_ty(f, i)) {
                Ty::Adt(id) => match &self.p.types[*id].kind {
                    TypeDefKind::Enum { variants } => variants[*v].1[*n].clone(),
                    _ => panic!("dng-cgen: VariantField on struct"),
                },
                t => panic!("dng-cgen: VariantField on {t:?}"),
            },
            Place::Index(i, _) | Place::IndexU(i, _) => match peel(&self.place_ty(f, i)) {
                Ty::List(e) | Ty::Array(e, _) => (**e).clone(),
                t => panic!("dng-cgen: Index on {t:?}"),
            },
        }
    }

    /// Place expression with every Ref layer dereferenced (for field/index/tag access).
    fn place_deref(&mut self, f: &Func, p: &Place) -> (String, Ty) {
        let e = self.place(f, p);
        let t = self.place_ty(f, p);
        deref_all(e, &t)
    }

    fn place(&mut self, f: &Func, p: &Place) -> String {
        match p {
            Place::Local(l) => match self.sub.get(l) {
                Some(n) => n.clone(),
                None => Self::local_name(f, *l),
            },
            Place::Deref(i) => format!("(*{})", self.place(f, i)),
            Place::Field(i, n) => {
                let (e, t) = self.place_deref(f, i);
                let Ty::Adt(id) = t else {
                    panic!("dng-cgen: Field on {t:?}")
                };
                self.field_lv(id, *n, &format!("{e}."))
            }
            Place::VariantField(i, v, n) => format!("{}.u.v{v}.f{n}", self.place_deref(f, i).0),
            Place::IndexU(i, idx) => {
                let (l, t) = self.place_deref(f, i);
                let (ix, _) = self.operand_val(f, idx);
                match t {
                    Ty::Array(..) => format!("{l}.v[{ix}]"),
                    _ => format!("{l}.data[{ix}]"),
                }
            }
            Place::Index(i, idx) => {
                let (l, t) = self.place_deref(f, i);
                let (ix, _) = self.operand_val(f, idx);
                match t {
                    Ty::Array(_, n) => format!("{l}.v[dng_idx({ix}, {n}, {})]", self.loc),
                    _ => format!("{l}.data[dng_idx({ix}, {l}.len, {})]", self.loc),
                }
            }
        }
    }

    fn operand(&mut self, f: &Func, op: &Operand) -> (String, Ty) {
        match op {
            Operand::Copy(p) => (self.place(f, p), self.place_ty(f, p)),
            Operand::Const(c) => self.konst(c),
        }
    }
    /// Operand value with Ref layers dereferenced.
    fn operand_val(&mut self, f: &Func, op: &Operand) -> (String, Ty) {
        let (e, t) = self.operand(f, op);
        deref_all(e, &t)
    }

    fn konst(&mut self, c: &Const) -> (String, Ty) {
        match c {
            Const::Int(v, k) => {
                let ct = int_cty(*k);
                let e = if k.signed() {
                    if *v == -(1i128 << (k.bits() - 1)) {
                        format!("(({ct})INT{}_MIN)", k.bits())
                    } else {
                        format!("(({ct}){v}LL)")
                    }
                } else {
                    format!("(({ct}){v}ULL)")
                };
                (e, Ty::Int(*k))
            }
            Const::Float(v, k) => {
                let f32_ = *k == FloatTy::F32;
                let (suf, b) = if f32_ { ("f", "f") } else { ("", "") };
                let e = if v.is_nan() {
                    format!("(__builtin_nan{b}(\"\"))")
                } else if v.is_infinite() {
                    format!("({}__builtin_inf{b}())", if *v < 0.0 { "-" } else { "" })
                } else if f32_ {
                    format!("({:e}{suf})", *v as f32)
                } else {
                    format!("({v:e})")
                };
                (e, Ty::Float(*k))
            }
            Const::Bool(b) => ((if *b { "true" } else { "false" }).into(), Ty::Bool),
            Const::Char(c) => (format!("((uint32_t)0x{:X}u)", *c as u32), Ty::Char),
            Const::Str(s) => (format!("dng_str_lit({}, {})", c_lit(s), s.len()), Ty::Str),
        }
    }

    // ------------------------------------------------------------ rvalues

    /// Returns a C expression; statements it needs (temp declarations) go to `pre`.
    fn rvalue(&mut self, f: &Func, rv: &Rvalue, pre: &mut String) -> String {
        match rv {
            Rvalue::CFnPtr(fid) => {
                self.cbs.insert(*fid);
                format!("((void*)dng_cb{fid})")
            }
            Rvalue::Array(elem, ops) => {
                let c = self.cty(&Ty::Array(Box::new(elem.clone()), ops.len() as u32));
                let a: Vec<String> = ops.iter().map(|a| self.operand(f, a).0).collect();
                format!("(({c}){{{{{}}}}})", a.join(", "))
            }
            Rvalue::Closure(fid, caps) => {
                if self.p.funcs[*fid].captures.is_empty() {
                    self.tramps.insert(*fid);
                }
                let code = self.closure_code(*fid);
                if caps.is_empty() {
                    return format!("((dng_fn){{(dng_code){code}, NULL, 0}})");
                }
                // The environment lives in this frame (non-escaping closures; spawn copies it).
                let env = self.fresh();
                let _ = writeln!(self.hoist, "    void* {env}[{}];", caps.len());
                for (n, c) in caps.iter().enumerate() {
                    let (e, _) = self.operand(f, c);
                    let _ = write!(pre, "{env}[{n}] = (void*)({e}); ");
                }
                format!("((dng_fn){{(dng_code){code}, {env}, {}}})", caps.len())
            }
            Rvalue::CallFn(c, args) => {
                let (c, t) = self.operand_val(f, c);
                let (ps, ret, acc) = match t {
                    Ty::Fn(ps, r) => (ps, r, "."),
                    Ty::Clo(ps, r) => (ps, r, "->"),
                    t => panic!("dng-cgen: CallFn on {t:?}"),
                };
                let fp = self.fn_ptr(&ps, &ret);
                let mut a = vec![format!("({c}){acc}env")];
                a.extend(args.iter().map(|a| self.operand(f, a).0));
                format!(
                    "({}(({fp})({c}){acc}code)({}))",
                    self.bt_site(),
                    a.join(", ")
                )
            }
            Rvalue::CallCFn(c, args) => {
                let (c, t) = self.operand_val(f, c);
                let Ty::CFn(ps, rt) = t else {
                    panic!("dng-cgen: CallCFn on {t:?}")
                };
                let ps: Vec<String> = ps.iter().map(|p| self.cty(p)).collect();
                let ret = self.cty(&rt);
                let a: Vec<String> = args.iter().map(|a| self.operand(f, a).0).collect();
                // like `c_call`: a panic in a Dungeon callback reached through this pointer is parked by its
                // wrapper (it returns zero); `dng_cabi_out` re-raises it here instead of losing it
                let call = format!("(({ret}(*)({}))({c}))({})", ps.join(", "), a.join(", "));
                let _ = write!(pre, "dng_cabi_in(); ");
                if matches!(*rt, Ty::Unit | Ty::Never) {
                    let _ = write!(pre, "{call}; dng_cabi_out(); ");
                    return "0".into();
                }
                let r = self.fresh();
                let _ = write!(pre, "{ret} {r} = {call}; dng_cabi_out(); ");
                r
            }
            Rvalue::CloView(c) => {
                let (c, _) = self.operand_val(f, c);
                format!("((dng_fn){{({c})->code, ({c})->env, ({c})->envn}})")
            }
            Rvalue::CloNew(fid, caps) => {
                let name = self.clo_ctor(*fid);
                let a: Vec<String> = caps.iter().map(|a| self.operand(f, a).0).collect();
                format!("{name}({})", a.join(", "))
            }
            Rvalue::Use(op) => self.operand(f, op).0,
            Rvalue::Ref(p) => format!("(&{})", self.place(f, p)),
            Rvalue::Bin(op, a, b) => self.bin(f, *op, a, b),
            Rvalue::Un(op, a) => {
                let (e, t) = self.operand_val(f, a);
                match (op, &t) {
                    (UnOp::Neg, Ty::Int(k)) => {
                        format!("dng_neg_{}({e}, {})", int_key(*k), self.loc)
                    }
                    (UnOp::Neg, _) => format!("(-{e})"),
                    (UnOp::Not, _) => format!("(!{e})"),
                }
            }
            Rvalue::Cast(op, to) => {
                let (e, from) = self.operand_val(f, op);
                self.cast(e, &from, to)
            }
            Rvalue::Call(fid, args) if self.p.funcs[*fid].c_abi => self.c_call(f, *fid, args, pre),
            Rvalue::Call(fid, args) => {
                let a: Vec<String> = args.iter().map(|a| self.operand(f, a).0).collect();
                // extern runtime fns (random, stdin, ...) panic deep inside, without an `L` parameter
                let at = if self.p.funcs[*fid].extern_c.is_some() {
                    format!("dng_loc_p = {}, ", self.loc)
                } else {
                    String::new()
                };
                let at = if at.is_empty() && self.p.funcs[*fid].extern_c.is_none() {
                    self.bt_site()
                } else {
                    at
                };
                format!("({at}{}({}))", self.func_cname(*fid), a.join(", "))
            }
            Rvalue::Builtin(b, args, ret) => self.builtin(f, *b, args, ret, pre),
            Rvalue::Struct(id, ops) => {
                let c = self.adt_cname(*id);
                let mut a: Vec<String> = ops.iter().map(|a| self.operand(f, a).0).collect();
                let has_arr = field_tys(&self.p.types[*id])
                    .iter()
                    .any(|t| matches!(t, Ty::Array(..)));
                if self.p.types[*id].c_name.is_some() && has_arr {
                    // C array fields cannot be initialized from a value: assign into a temp.
                    let t = self.fresh();
                    let _ = write!(pre, "{c} {t} = {{0}}; ");
                    for (n, e) in a.iter().enumerate() {
                        let lv = self.field_lv(*id, n, &format!("{t}."));
                        let _ = write!(pre, "{lv} = {e}; ");
                    }
                    return t;
                }
                if self.p.types[*id].c_name.is_some() {
                    // C structs: name the (subset of) fields; the rest are zero.
                    for (n, e) in a.iter_mut().enumerate() {
                        *e = format!(".{} = {e}", self.field(*id, n));
                    }
                }
                if a.is_empty() {
                    format!("(({c}){{0}})")
                } else {
                    format!("(({c}){{{}}})", a.join(", "))
                }
            }
            Rvalue::Variant(id, v, ops) => {
                let a: Vec<String> = ops.iter().map(|a| self.operand(f, a).0).collect();
                self.variant(*id, *v, &a)
            }
            Rvalue::List(elem, ops) => {
                let k = self.list_key(elem);
                let t = self.fresh();
                let _ = write!(pre, "dng_{k} {t} = {{0}}; ");
                for op in ops {
                    let (e, _) = self.operand(f, op);
                    let _ = write!(pre, "dng_push_{k}(&{t}, {e}); ");
                }
                t
            }
            Rvalue::Dict(kt, vt, pairs) => {
                let k = self.dict_key(kt, vt);
                let t = self.fresh();
                let _ = write!(pre, "dng_{k} {t} = {{0}}; ");
                for (ko, vo) in pairs {
                    let (ke, _) = self.operand(f, ko);
                    let (ve, _) = self.operand(f, vo);
                    let _ = write!(pre, "dng_dinsert_{k}(&{t}, {ke}, {ve}); ");
                }
                t
            }
            Rvalue::Clone(p) => {
                let (e, t) = self.place_deref(f, p);
                self.clone_val(&t, &e)
            }
            Rvalue::Tag(p) => format!("{}.tag", self.place_deref(f, p).0),
            Rvalue::Format(parts) => {
                let sb = self.fresh();
                let _ = write!(pre, "dng_sb {sb} = {{0}}; ");
                for part in parts {
                    match part {
                        FmtPart::Lit(s) => {
                            let _ = write!(pre, "dng_sb_lit(&{sb}, {}, {}); ", c_lit(s), s.len());
                        }
                        FmtPart::Val(op, ty) => {
                            let (e, _) = self.operand(f, op);
                            let st = self.fmt_top(op, e, ty, &format!("&{sb}"));
                            pre.push_str(&st);
                            pre.push(' ');
                        }
                        FmtPart::Spec(op, ty, sp) | FmtPart::SpecDyn(op, ty, sp, ..) => {
                            let (wdyn, pdyn) = match part {
                                FmtPart::SpecDyn(_, _, _, w, p) => (
                                    w.as_ref().map(|x| self.operand(f, x).0),
                                    p.as_ref().map(|x| self.operand(f, x).0),
                                ),
                                _ => (None, None),
                            };
                            let has_w = wdyn.is_some() || sp.width > 0;
                            let wexpr = wdyn.unwrap_or_else(|| sp.width.to_string());
                            let (e, _) = self.operand(f, op);
                            let (e, t) = deref_all(e, ty);
                            let numeric = matches!(t, Ty::Int(_) | Ty::Float(_));
                            let target = if has_w { self.fresh() } else { sb.clone() };
                            let text = match (
                                &t,
                                sp.kind,
                                pdyn.clone().or(sp.precision.map(|p| p.to_string())),
                            ) {
                                (Ty::Int(k), Some(kind), _) => {
                                    let base = if kind == 'b' { 2 } else { 16 };
                                    let upper = kind == 'X';
                                    if k.signed() {
                                        format!("dng_sb_radix_s(&{target}, (int64_t)({e}), {base}, {upper});")
                                    } else {
                                        format!("dng_sb_radix_u(&{target}, (uint64_t)({e}), {base}, {upper});")
                                    }
                                }
                                (Ty::Float(_), _, Some(p)) => {
                                    format!("dng_sb_fixed(&{target}, (double)({e}), {p});")
                                }
                                _ => self.fmt_top(op, e, &t, &format!("&{target}")),
                            };
                            if has_w {
                                let align = match (sp.align, numeric) {
                                    (Some(Align::Left), _) | (None, false) => 0,
                                    (Some(Align::Right), _) | (None, true) => 1,
                                    (Some(Align::Center), _) => 2,
                                };
                                let zero = sp.zero && sp.align.is_none() && numeric;
                                let _ = write!(
                                    pre,
                                    "{{ dng_sb {target} = {{0}}; {text} dng_sb_pad(&{sb}, &{target}, 0x{:X}u, {align}, {zero}, {}); }} ",
                                    sp.fill as u32,
                                    wexpr
                                );
                            } else {
                                pre.push_str(&text);
                                pre.push(' ');
                            }
                        }
                    }
                }
                format!("dng_sb_finish(&{sb})")
            }
            Rvalue::Zero(t) => self.zero(t),
        }
    }

    /// Statement appending the top-level display of operand expression `e` (declared type `ty`)
    /// to builder pointer `sbp`: str/char raw, everything else via its nested formatter.
    fn fmt_top(&mut self, op: &Operand, e: String, ty: &Ty, sbp: &str) -> String {
        let (e, t) = deref_all(e, ty);
        match &t {
            Ty::Str => format!("dng_sb_str({sbp}, {e});"),
            Ty::Char => format!("dng_sb_char({sbp}, {e});"),
            Ty::Unit | Ty::Never => String::new(),
            _ if matches!(op, Operand::Const(_)) => {
                let c = self.cty(&t);
                format!("dng_fmt_{}({sbp}, &(({c}){{{e}}}));", self.key(&t))
            }
            _ => self.fmt_stmt(&t, &e, sbp),
        }
    }

    /// Call of a `c_abi` function: `Str` args become temporary NUL-terminated copies freed
    /// right after the call; `Ptr` args/results go through `void*` so the header's own pointer
    /// types (`char*`, `const T*`) convert without warnings.
    fn c_call(&mut self, f: &Func, fid: FuncId, args: &[Operand], pre: &mut String) -> String {
        let callee = &self.p.funcs[fid];
        let mut a = Vec::new();
        let mut frees = String::new();
        for op in args {
            let (e, t) = self.operand(f, op);
            a.push(match t {
                Ty::Str => {
                    let tmp = self.fresh();
                    let _ = write!(pre, "char* {tmp} = dng_cstr({e}); ");
                    let _ = write!(frees, "dng_free({tmp}); ");
                    tmp
                }
                Ty::Ptr(_) => format!("(void*)({e})"),
                _ => e,
            });
        }
        let mut call = format!("{}({})", self.func_cname(fid), a.join(", "));
        if let Ty::Ptr(_) = callee.ret {
            call = format!("(({}){call})", self.cty(&callee.ret));
        }
        // dng_cabi_out re-raises a panic that a C callback hit during the call.
        let _ = write!(pre, "dng_cabi_in(); ");
        if matches!(callee.ret, Ty::Unit | Ty::Never) {
            let _ = write!(pre, "{call}; dng_cabi_out(); {frees}");
            return "0".into();
        }
        let r = self.fresh();
        let rc = self.cty(&callee.ret);
        let _ = write!(pre, "{rc} {r} = {call}; dng_cabi_out(); {frees}");
        r
    }

    fn variant(&mut self, id: TypeId, v: u32, payload: &[String]) -> String {
        let c = self.adt_cname(id);
        if payload.is_empty() {
            format!("(({c}){{.tag = {v}u}})")
        } else {
            format!(
                "(({c}){{.tag = {v}u, .u.v{v} = {{{}}}}})",
                payload.join(", ")
            )
        }
    }

    fn bin(&mut self, f: &Func, op: BinOp, a: &Operand, b: &Operand) -> String {
        let (x, t) = self.operand_val(f, a);
        let (y, _) = self.operand_val(f, b);
        let cmp = |o: &str| format!("({x} {o} {y})");
        let cmp_op = match op {
            BinOp::Eq => Some("=="),
            BinOp::Ne => Some("!="),
            BinOp::Lt => Some("<"),
            BinOp::Le => Some("<="),
            BinOp::Gt => Some(">"),
            BinOp::Ge => Some(">="),
            _ => None,
        };
        match &t {
            Ty::Str => match op {
                BinOp::Add => format!("dng_str_concat({x}, {y})"),
                BinOp::Eq => format!("dng_str_eq({x}, {y})"),
                BinOp::Ne => format!("(!dng_str_eq({x}, {y}))"),
                _ => format!("(dng_str_cmp({x}, {y}) {} 0)", cmp_op.expect("str op")),
            },
            Ty::Int(k) => {
                let kk = int_key(*k);
                let loc = self.loc.clone();
                let call = |n: &str| format!("dng_{n}_{kk}({x}, {y}, {loc})");
                let wcall = |n: &str| format!("dng_{n}_{kk}({x}, {y})");
                match op {
                    BinOp::Add => call("add"),
                    BinOp::Sub => call("sub"),
                    BinOp::Mul => call("mul"),
                    BinOp::Div => call("div"),
                    BinOp::Mod => call("mod"),
                    BinOp::WrapAdd => wcall("wadd"),
                    BinOp::WrapSub => wcall("wsub"),
                    BinOp::WrapMul => wcall("wmul"),
                    BinOp::Shl => call("shl"),
                    BinOp::Shr => call("shr"),
                    BinOp::BitAnd => format!("(({}){})", int_cty(*k), cmp("&")),
                    BinOp::BitOr => format!("(({}){})", int_cty(*k), cmp("|")),
                    BinOp::BitXor => format!("(({}){})", int_cty(*k), cmp("^")),
                    _ => cmp(cmp_op.unwrap()),
                }
            }
            Ty::Float(k) => match op {
                BinOp::Add => cmp("+"),
                BinOp::Sub => cmp("-"),
                BinOp::Mul => cmp("*"),
                BinOp::Div => cmp("/"),
                BinOp::Mod => {
                    let s = if *k == FloatTy::F32 { "f" } else { "" };
                    format!("__builtin_fmod{s}({x}, {y})")
                }
                _ => cmp(cmp_op.expect("float op")),
            },
            _ => match op {
                BinOp::BitAnd => format!("((bool){})", cmp("&")),
                BinOp::BitOr => format!("((bool){})", cmp("|")),
                BinOp::BitXor => format!("((bool){})", cmp("^")),
                _ => cmp(cmp_op.unwrap_or_else(|| panic!("dng-cgen: {op:?} on {t:?}"))),
            },
        }
    }

    fn cast(&mut self, e: String, from: &Ty, to: &Ty) -> String {
        let ct = self.cty(to);
        match (from, to) {
            (a, b) if a == b => e,
            (Ty::Int(_) | Ty::Char | Ty::Bool, Ty::Int(d)) => {
                let signed_src = matches!(from, Ty::Int(k) if k.signed());
                let (lo, hi) = int_range(*d);
                if signed_src {
                    format!(
                        "(({ct})dng_cast_si((int64_t)({e}), {lo}, {hi}, {}))",
                        self.loc
                    )
                } else {
                    format!("(({ct})dng_cast_ui((uint64_t)({e}), {hi}, {}))", self.loc)
                }
            }
            (Ty::Int(k), Ty::Char) => {
                if k.signed() {
                    format!("dng_to_char_s((int64_t)({e}), {})", self.loc)
                } else {
                    format!("dng_to_char_u((uint64_t)({e}), {})", self.loc)
                }
            }
            (Ty::Float(_), Ty::Int(d)) => {
                let b = d.bits();
                if d.signed() {
                    format!(
                        "(({ct})dng_f2i_s((double)({e}), -0x1p{}, 0x1p{}, {}))",
                        b - 1,
                        b - 1,
                        self.loc
                    )
                } else {
                    format!("(({ct})dng_f2i_u((double)({e}), 0x1p{b}, {}))", self.loc)
                }
            }
            _ => format!("(({ct})({e}))"),
        }
    }

    /// (pointer-to-list expression, element type, list key) of a list builtin's first arg.
    fn list_arg(&mut self, f: &Func, op: &Operand) -> (String, Ty, String) {
        let (e, t) = self.operand(f, op);
        let (d, lt) = deref_all(e, &t);
        let ptr = format!("(&{d})");
        let Ty::List(elem) = lt else {
            panic!("dng-cgen: list builtin on {lt:?}")
        };
        let k = self.list_key(&elem);
        (ptr, *elem, k)
    }

    /// (pointer-to-dict expression, key type, value type, dict key) of a dict builtin's first arg.
    fn dict_arg(&mut self, f: &Func, op: &Operand) -> (String, Ty, Ty, String) {
        let (e, t) = self.operand(f, op);
        let (d, dt) = deref_all(e, &t);
        let Ty::Dict(kt, vt) = dt else {
            panic!("dng-cgen: dict builtin on {dt:?}")
        };
        let k = self.dict_key(&kt, &vt);
        (format!("(&{d})"), *kt, *vt, k)
    }

    fn builtin(
        &mut self,
        f: &Func,
        b: Builtin,
        args: &[Operand],
        ret: &Ty,
        pre: &mut String,
    ) -> String {
        use Builtin::*;
        let v = |g: &mut Self, i: usize| g.operand_val(f, &args[i]).0;
        match b {
            ArrayToStr => {
                let (e, t) = self.operand_val(f, &args[0]);
                let Ty::Array(_, n) = t else {
                    panic!("dng-cgen: ArrayToStr on {t:?}")
                };
                format!("dng_array_to_str(({e}).v, {n})")
            }
            ListSlice => {
                let (l, _, k) = self.list_arg(f, &args[0]);
                let (lp, a, b, view) = (self.fresh(), self.fresh(), self.fresh(), self.fresh());
                let _ = write!(
                    pre,
                    "dng_{k}* {lp} = {l}; int64_t {a} = {}, {b} = {}; dng_range_check({a}, {b}, {lp}->len, {}); dng_{k} {view} = {{ {b} > {a} ? {lp}->data + {a} : NULL, {b} - {a}, {b} - {a} }}; ",
                    v(self, 1),
                    v(self, 2),
                    self.loc
                );
                self.clone_val(ret, &view)
            }
            ThreadScope => {
                let (c, t) = self.operand_val(f, &args[0]);
                let (ps, r, acc) = match t {
                    Ty::Fn(ps, r) => (ps, r, "."),
                    Ty::Clo(ps, r) => (ps, r, "->"),
                    t => panic!("dng-cgen: thread scope body {t:?}"),
                };
                let fp = self.fn_ptr(&ps, &r);
                let s = self.fresh();
                let call = format!("(({fp})({c}){acc}code)(({c}){acc}env, &{s})");
                let _ = write!(pre, "dng_scope {s} = {{0}}; ");
                if matches!(*r, Ty::Unit | Ty::Never) {
                    let _ = write!(pre, "{call}; dng_scope_end(&{s}); ");
                    return "0".into();
                }
                let (res, rc) = (self.fresh(), self.cty(&r));
                let _ = write!(pre, "{rc} {res} = {call}; dng_scope_end(&{s}); ");
                res
            }
            ScopeSpawn => {
                let Ty::JoinHandle(r) = ret else {
                    panic!("dng-cgen: spawn result {ret:?}")
                };
                let (size, run, drop) = if matches!(**r, Ty::Unit | Ty::Never) {
                    ("1".to_string(), "dng_run_unit".to_string(), "NULL".into())
                } else {
                    let rc = self.cty(r);
                    let k = self.key(r);
                    let run = format!("dng_run_{k}");
                    let def = format!(
                        "static void {run}(dng_thread* t) {{ *({rc}*)t->res = (({rc} (*)(void**))t->f.code)(t->f.env); }}\n"
                    );
                    self.thread_helpers.insert(run.clone(), def);
                    (format!("sizeof({rc})"), run, self.drop_fn(r))
                };
                let spawn = if matches!(self.operand_val(f, &args[1]).1, Ty::Clo(..)) {
                    "dng_scope_spawn_clo"
                } else {
                    "dng_scope_spawn"
                };
                format!(
                    "(dng_loc_p = {}, {spawn}({}, {}, {size}, {run}, {drop}))",
                    self.loc.clone(),
                    v(self, 0),
                    v(self, 1)
                )
            }
            JoinWait => {
                let h = v(self, 0);
                if matches!(ret, Ty::Unit | Ty::Never) {
                    return format!("dng_thread_join({h})");
                }
                let rc = self.cty(ret);
                self.clone_val(ret, &format!("(*({rc}*)dng_thread_join({h}))"))
            }
            RcNew => {
                let Ty::Rc(t, a) = ret else {
                    panic!("dng-cgen: RcNew result {ret:?}")
                };
                let x = self.operand(f, &args[0]).0;
                let (tmp, tc) = (self.fresh(), self.cty(t));
                let drop = self.drop_fn(t);
                let _ = write!(pre, "{tc} {tmp} = {x}; ");
                format!("dng_rc_new(sizeof({tc}), {drop}, &{tmp}, {})", *a as u8)
            }
            RcGet | RcSet | RcReplace | RcBegin | RcEnd => {
                let (c, ct) = self.operand_val(f, &args[0]);
                let Ty::Rc(t, a) = ct else {
                    panic!("dng-cgen: {b:?} on {ct:?}")
                };
                let (a, tc) = (a as u8, self.cty(&t));
                let val = format!("(*({tc}*)dng_rc_val({c}))");
                let loc = self.loc.clone();
                match b {
                    RcGet => {
                        let tmp = self.fresh();
                        let cl = self.clone_val(&t, &val);
                        let _ = write!(
                            pre,
                            "{tc} {tmp}; dng_loc_p = {loc}; dng_rc_enter({c}, {a}); {tmp} = {cl}; dng_rc_leave({c}, {a}); "
                        );
                        tmp
                    }
                    RcSet | RcReplace => {
                        let x = self.operand(f, &args[1]).0;
                        let (tmp, old) = (self.fresh(), self.fresh());
                        let _ = write!(
                            pre,
                            "{tc} {tmp} = {x}; dng_loc_p = {loc}; dng_rc_enter({c}, {a}); {tc} {old} = {val}; {val} = {tmp}; dng_rc_leave({c}, {a}); "
                        );
                        if matches!(b, RcReplace) {
                            old
                        } else {
                            let drop = self.drop_stmt(&t, &old);
                            let _ = write!(pre, "{drop} ");
                            "0".into()
                        }
                    }
                    RcBegin => {
                        let _ = write!(pre, "dng_loc_p = {loc}; dng_rc_enter({c}, {a}); ");
                        format!("(&{val})")
                    }
                    _ => {
                        let _ = write!(pre, "dng_rc_leave({c}, {a}); ");
                        "0".into()
                    }
                }
            }
            RcPtrEq => format!("({} == {})", v(self, 0), v(self, 1)),
            RcDowngrade => format!("dng_rc_downgrade({})", v(self, 0)),
            ChannelNew => {
                let Ty::Adt(tup) = ret else {
                    panic!("dng-cgen: channel result {ret:?}")
                };
                let TypeDefKind::Struct { fields, .. } = &self.p.types[*tup].kind else {
                    panic!("dng-cgen: channel result {ret:?}")
                };
                let Ty::Sender(t) = &fields[0].1 else {
                    panic!("dng-cgen: channel result {ret:?}")
                };
                let (ch, tc) = (self.fresh(), self.cty(t));
                let drop = self.drop_fn(t);
                let _ = write!(pre, "dng_chan* {ch} = dng_chan_new(sizeof({tc}), {drop}); ");
                format!("(({}){{{ch}, {ch}}})", self.adt_cname(*tup))
            }
            ChannelSend => {
                let (x, t) = self.operand(f, &args[1]);
                let (tmp, tc) = (self.fresh(), self.cty(&t));
                let _ = write!(
                    pre,
                    "{tc} {tmp} = {x}; dng_chan_send({}, &{tmp}); ",
                    v(self, 0)
                );
                "0".into()
            }
            ChannelRecv => {
                let (tmp, tc) = (self.fresh(), self.cty(ret));
                let _ = write!(
                    pre,
                    "{tc} {tmp}; dng_loc_p = {}; dng_chan_recv({}, &{tmp}); ",
                    self.loc.clone(),
                    v(self, 0)
                );
                tmp
            }
            ChannelTryRecv | RcUpgrade => {
                let Ty::Adt(opt) = ret else {
                    panic!("dng-cgen: {b:?} result {ret:?}")
                };
                let TypeDefKind::Enum { variants } = &self.p.types[*opt].kind else {
                    panic!("dng-cgen: {b:?} result {ret:?}")
                };
                let take = if matches!(b, RcUpgrade) {
                    "dng_rc_upgrade"
                } else {
                    "dng_chan_try_recv"
                };
                let t = variants[0].1[0].clone();
                let (r, x) = (self.fresh(), self.fresh());
                let (tc, z, c) = (self.cty(&t), self.zero(&t), self.adt_cname(*opt));
                let some = self.variant(*opt, 0, std::slice::from_ref(&x));
                let none = self.variant(*opt, 1, &[]);
                let _ = write!(
                    pre,
                    "{tc} {x} = {z}; {c} {r} = {take}({}, &{x}) ? {some} : {none}; ",
                    v(self, 0)
                );
                r
            }
            AsyncFn | Await | TaskGroup => {
                panic!("dng-cgen: async IR reached the C backend (asynclower not run)")
            }
            GroupSpawn => format!("dng_group_add((dng_group*){}, {})", v(self, 0), v(self, 1)),
            Sleep => format!("dng_task_sleep({})", v(self, 0)),
            TaskSpawn => format!("dng_task_spawn({}, dng_poll_c)", v(self, 0)),
            JobStart => format!("dng_job_start({}, dng_run_job_c)", v(self, 0)),
            TaskWait => format!("dng_task_wait({})", v(self, 0)),
            TaskYield => "dng_task_wake(dng_cur_task)".to_string(),
            Cancelled => "dng_task_cancelled()".to_string(),
            GroupNew => "((dng_scope*)dng_group_new())".to_string(),
            GroupWait => format!("dng_group_wait((dng_group*){})", v(self, 0)),
            GroupEnd => format!("dng_group_end((dng_group*){})", v(self, 0)),
            RunLoop => format!("dng_run_loop({})", v(self, 0)),
            PtrIsNull => format!("({} == NULL)", v(self, 0)),
            PtrRead | PtrWrite => {
                let (p, t) = self.operand_val(f, &args[0]);
                let pc = self.cty(&t);
                let lv = format!("(*({pc})dng_nonnull({p}, {}))", self.loc);
                if b == PtrRead {
                    lv
                } else {
                    format!("({lv} = {})", self.operand(f, &args[1]).0)
                }
            }
            PtrOffset => format!("({} + {})", v(self, 0), v(self, 1)),
            PtrToStr => format!("dng_ptr_to_str({})", v(self, 0)),
            ListAsPtr => format!("{}->data", self.list_arg(f, &args[0]).0),
            PrintStr => format!("dng_print_str({})", v(self, 0)),
            StrLen => format!("({}).len", v(self, 0)),
            StrAt => format!("dng_str_at({}, {}, {})", v(self, 0), v(self, 1), self.loc),
            StrSlice => format!(
                "dng_str_slice({}, {}, {}, {})",
                v(self, 0),
                v(self, 1),
                v(self, 2),
                self.loc
            ),
            StrLines => format!("dng_str_lines({})", v(self, 0)),
            StrSplit => format!("dng_str_split({}, {})", v(self, 0), v(self, 1)),
            StrTrim => format!("dng_str_trim({})", v(self, 0)),
            StrContains => format!("dng_str_contains({}, {})", v(self, 0), v(self, 1)),
            StrStartsWith => format!("dng_str_starts_with({}, {})", v(self, 0), v(self, 1)),
            StrEndsWith => format!("dng_str_ends_with({}, {})", v(self, 0), v(self, 1)),
            StrChars => format!("dng_str_chars({})", v(self, 0)),
            StrParseInt => {
                let Ty::Adt(opt) = ret else {
                    panic!("dng-cgen: parse_int result {ret:?}")
                };
                let s = v(self, 0);
                let (r, x) = (self.fresh(), self.fresh());
                let c = self.adt_cname(*opt);
                let some = self.variant(*opt, 0, std::slice::from_ref(&x));
                let none = self.variant(*opt, 1, &[]);
                let _ = write!(
                    pre,
                    "int64_t {x} = 0; {c} {r} = dng_str_parse_int({s}, &{x}) ? {some} : {none}; "
                );
                r
            }
            ListLen => format!("{}->len", self.list_arg(f, &args[0]).0),
            ListPush => {
                let (l, _, k) = self.list_arg(f, &args[0]);
                format!("dng_push_{k}({l}, {})", self.operand(f, &args[1]).0)
            }
            ListExtend => {
                let (l, _, k) = self.list_arg(f, &args[0]);
                let (other, _, _) = self.list_arg(f, &args[1]);
                format!("dng_extend_{k}({l}, {other})")
            }
            ListPop => {
                let Ty::Adt(opt) = ret else {
                    panic!("dng-cgen: pop result {ret:?}")
                };
                let (l, _, k) = self.list_arg(f, &args[0]);
                let (r, lp) = (self.fresh(), self.fresh());
                let c = self.adt_cname(*opt);
                let some = self.variant(*opt, 0, &[format!("{lp}->data[--{lp}->len]")]);
                let none = self.variant(*opt, 1, &[]);
                let _ = write!(
                    pre,
                    "dng_{k}* {lp} = {l}; {c} {r} = {lp}->len > 0 ? {some} : {none}; "
                );
                r
            }
            ListRemove => {
                let (l, _, k) = self.list_arg(f, &args[0]);
                format!("dng_remove_{k}({l}, {}, {})", v(self, 1), self.loc)
            }
            ListInsert => {
                let (l, _, k) = self.list_arg(f, &args[0]);
                format!(
                    "dng_insert_{k}({l}, {}, {}, {})",
                    v(self, 1),
                    self.operand(f, &args[2]).0,
                    self.loc
                )
            }
            ListClear => {
                let (l, _, k) = self.list_arg(f, &args[0]);
                format!("dng_clear_{k}({l})")
            }
            DictLen => format!("{}->len", self.dict_arg(f, &args[0]).0),
            DictContains => {
                let (d, _, _, k) = self.dict_arg(f, &args[0]);
                format!("(dng_dfind_{k}({d}, {}) >= 0)", v(self, 1))
            }
            DictFind => {
                let (d, _, _, k) = self.dict_arg(f, &args[0]);
                format!("dng_dfind_{k}({d}, {})", v(self, 1))
            }
            DictSlot => {
                let (d, ..) = self.dict_arg(f, &args[0]);
                format!("(&{d}->vals[{}])", v(self, 1))
            }
            DictInsert => {
                let (d, _, _, k) = self.dict_arg(f, &args[0]);
                let key = self.operand(f, &args[1]).0;
                format!(
                    "dng_dinsert_{k}({d}, {key}, {})",
                    self.operand(f, &args[2]).0
                )
            }
            DictClear => {
                let (d, _, _, k) = self.dict_arg(f, &args[0]);
                format!("dng_clear_{k}({d})")
            }
            DictAt => {
                let (d, _, _, k) = self.dict_arg(f, &args[0]);
                format!("dng_dat_{k}({d}, {}, {})", v(self, 1), self.loc)
            }
            DictRef => {
                let (d, _, _, k) = self.dict_arg(f, &args[0]);
                format!("dng_dref_{k}({d}, {}, {})", v(self, 1), self.loc)
            }
            DictGet | DictRemove => {
                let Ty::Adt(opt) = ret else {
                    panic!("dng-cgen: {b:?} result {ret:?}")
                };
                let (d, _, vt, k) = self.dict_arg(f, &args[0]);
                let key = v(self, 1);
                let (r, x) = (self.fresh(), self.fresh());
                let c = self.adt_cname(*opt);
                let none = self.variant(*opt, 1, &[]);
                if b == DictGet {
                    let cl = self.clone_val(&vt, &format!("{d}->vals[{x}]"));
                    let some = self.variant(*opt, 0, &[cl]);
                    let _ = write!(pre, "int64_t {x} = dng_dfind_{k}({d}, {key}); {c} {r} = {x} >= 0 ? {some} : {none}; ");
                } else {
                    let some = self.variant(*opt, 0, std::slice::from_ref(&x));
                    let (vc, z) = (self.cty(&vt), self.zero(&vt));
                    let _ = write!(pre, "{vc} {x} = {z}; {c} {r} = dng_dremove_{k}({d}, {key}, &{x}) ? {some} : {none}; ");
                }
                r
            }
            DictKeys | DictValues => {
                let (d, kt, vt, _) = self.dict_arg(f, &args[0]);
                let (et, field) = if b == DictKeys {
                    (kt, "keys")
                } else {
                    (vt, "vals")
                };
                let lk = self.list_key(&et);
                let (r, i) = (self.fresh(), self.fresh());
                let cl = self.clone_val(&et, &format!("{d}->{field}[{i}]"));
                let _ = write!(
                    pre,
                    "dng_{lk} {r} = {{0}}; for (int64_t {i} = 0; {i} < {d}->used; {i}++) if (!DNG_DDEAD({d}, {i})) dng_push_{lk}(&{r}, {cl}); "
                );
                r
            }
            IntAbs => {
                let (e, t) = self.operand_val(f, &args[0]);
                let Ty::Int(k) = t else {
                    panic!("dng-cgen: abs on {t:?}")
                };
                format!("dng_abs_{}({e}, {})", int_key(k), self.loc)
            }
            FloatSqrt | FloatAbs => {
                let (e, t) = self.operand_val(f, &args[0]);
                let s = if t == Ty::Float(FloatTy::F32) {
                    "f"
                } else {
                    ""
                };
                let n = if b == FloatSqrt { "sqrt" } else { "fabs" };
                format!("__builtin_{n}{s}({e})")
            }
            CharIsDigit => format!("dng_char_is_digit({})", v(self, 0)),
            CharIsAlpha => format!("dng_char_is_alpha({})", v(self, 0)),
            CharIsSpace => format!("dng_char_is_space({})", v(self, 0)),
            Panic => format!("dng_panic_str({}, {})", v(self, 0), self.loc),
            SetLoc => unreachable!("SetLoc is a compile-time marker handled in stmt()"),
        }
    }
}

#[cfg(test)]
mod python_tests {
    use super::*;

    fn export_prog() -> Program {
        let f = Func {
            name: "f".into(),
            params: vec![0, 1],
            ret: Ty::Int(IntTy::I64),
            locals: vec![
                Local {
                    name: "x".into(),
                    ty: Ty::Int(IntTy::I64),
                },
                Local {
                    name: "xs".into(),
                    ty: Ty::Ref(Box::new(Ty::List(Box::new(Ty::Float(FloatTy::F64))))),
                },
            ],
            body: vec![Stmt::Return(Some(Operand::Copy(Place::Local(0))))],
            extern_c: None,
            c_abi: false,
            c_varargs: false,
            captures: vec![],
        };
        Program {
            types: vec![],
            funcs: vec![f],
            entry: 0,
            tests: vec![],
            c_headers: vec![],
            exports: vec![("f".into(), 0)],
        }
    }

    #[test]
    fn glue_has_entry_no_main_and_declared_symbols() {
        let c = emit_c_python(&export_prog(), "mod_x");
        assert!(c.contains("PyInit_mod_x(void)"));
        assert!(!c.contains("int main("));
        assert!(!c.contains("Python.h"));
        // every Py* name the glue uses is in the import-library list
        let mut used = BTreeSet::new();
        let glue = &c[c.find("/* CPython extension").unwrap()..];
        for w in glue.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_')) {
            if w.starts_with("Py") && w.len() > 2 && !w.starts_with("PyInit_") {
                used.insert(w);
            }
        }
        let known: BTreeSet<&str> = PY_FUNCS.iter().chain(PY_DATA).copied().collect();
        let types = [
            "PyObject",
            "PyCFunction",
            "PyMethodDef",
            "PyModuleDef",
            "PyModuleDef_Base",
        ];
        let used: BTreeSet<&str> = used.into_iter().filter(|w| !types.contains(w)).collect();
        assert_eq!(used, known);
    }

    #[test]
    fn plain_emit_still_has_main() {
        let mut p = export_prog();
        p.exports.clear();
        p.funcs[0].params.clear();
        p.funcs[0].ret = Ty::Unit;
        p.funcs[0].body = vec![];
        assert!(emit_c(&p).contains("int main(void)"));
    }
}
