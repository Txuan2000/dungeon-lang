//! IR -> JavaScript backend (+ embedded JS runtime). Mirrors `dg-cgen` semantics.
//!
//! Value representation (see `runtime/rt.js`): i64/u64 = BigInt, other ints / char / floats =
//! Number, str = JS string (UTF-8 byte indices computed on demand), struct/tuple = Array of
//! fields, enum = `[tag, ...payload]`, list/array = Array, dict = Map, closure = JS function,
//! `Ref(T)` = `{o, k}` (the value lives at `o[k]`). Locals whose whole address is taken
//! (`Rvalue::Ref(Place::Local)`) are boxed in a cell that is itself such a pointer.
//! Naming: func `i` -> `f{i}`, local `i` -> `l{i}`, per-type helpers `cl{n}` / `fm{n}`.
#![forbid(unsafe_code)]

use dg_ir::*;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write;

const RUNTIME: &str = include_str!("../runtime/rt.js");

/// std runtime symbols implemented in `rt.js` as `x_<symbol>` (Node fs / crypto).
const JS_EXTERNS: &[&str] = &[
    "dg_fs_read_file",
    "dg_io_read_line",
    "dg_io_read_all",
    "dg_io_write",
    "dg_io_flush",
    "dg_io_eprint",
    "dg_os_args",
    "dg_os_env",
    "dg_os_exit",
    "dg_os_name",
    "dg_os_arch",
    "dg_os_exe_path",
    "dg_os_pid",
    "dg_os_stop_wait",
    "dg_proc_run",
    "dg_child_start",
    "dg_child_key",
    "dg_child_pid",
    "dg_child_read",
    "dg_child_line",
    "dg_child_write",
    "dg_child_end_input",
    "dg_child_status",
    "dg_child_kill",
    "dg_child_close",
    "dg_os_interrupt_key",
    "dg_os_interrupt_take",
    "dg_term_is",
    "dg_term_ansi",
    "dg_term_size",
    "dg_term_open",
    "dg_term_key",
    "dg_term_read",
    "dg_term_close",
    "dg_bin_lossy",
    "dg_net_listen",
    "dg_net_local_addr",
    "dg_net_accept",
    "dg_net_connect",
    "dg_net_connect_done",
    "dg_net_read",
    "dg_net_write",
    "dg_net_close",
    "dg_net_finish",
    "dg_net_abort",
    "dg_net_detach",
    "dg_net_attach",
    "dg_net_wait",
    "dg_net_deadline",
    "dg_net_read_bytes",
    "dg_net_write_bytes",
    "dg_net_local_ips",
    "dg_net_udp_bind",
    "dg_net_udp_recv",
    "dg_net_udp_send",
    "dg_net_resolve",
    "dg_net_resolve_wait",
    "dg_net_resolved",
    "dg_net_resolve_free",
    "dg_tls_start",
    "dg_tls_config",
    "dg_tls_revoke",
    "dg_tls_accept",
    "dg_tls_read_bytes",
    "dg_tls_peer",
    "dg_tls_sent",
    "dg_tls_write_bytes",
    "dg_tls_handshake",
    "dg_tls_read",
    "dg_tls_write",
    "dg_tls_flush",
    "dg_tls_close",
    "dg_tls_http2",
    "dg_task_park_key",
    "dg_task_catch_next",
    "dg_task_apart_next",
    "dg_loop_due",
    "dg_task_park",
    "dg_task_unpark",
    "dg_fs_write_text",
    "dg_fs_write_bytes",
    "dg_fs_is_link",
    "dg_fs_remove_all",
    "dg_fs_exists",
    "dg_fs_is_dir",
    "dg_fs_stat",
    "dg_fs_real_path",
    "dg_fs_read_bytes",
    "dg_fs_read_part",
    "dg_bin_text",
    "dg_bin_set",
    "dg_fs_list_dir",
    "dg_fs_entries",
    "dg_fs_create_dir_all",
    "dg_fs_remove",
    "dg_fs_rename",
    "dg_time_now_ms",
    "dg_time_unix_ms",
    "dg_time_sleep_ms",
    "dg_random_secure_int",
    "dg_random_fill",
    "dg_rng_int",
    "dg_rng_float",
    "dg_crypto_constant_time_eq",
    "dg_sx_find",
    "dg_str_case",
    "dg_str_parse_float",
    "dg_math_sin",
    "dg_math_cos",
    "dg_math_tan",
    "dg_math_atan2",
    "dg_math_exp",
    "dg_math_ln",
    "dg_math_log10",
    "dg_math_pow",
    "dg_math_floor",
    "dg_math_ceil",
    "dg_math_round",
];

/// One self-contained JavaScript file (strict mode, no imports) runnable with `node out.js`.
/// `Err(msg)` (Vietnamese) for IR the JS target cannot run (FFI, threads, std externs).
pub fn emit_js(p: &Program) -> Result<String, String> {
    let mut g = Gen {
        p,
        err: None,
        tys: Vec::new(),
        ty_ids: HashMap::new(),
        need_clone: BTreeSet::new(),
        need_fmt: BTreeSet::new(),
        tmp: 0,
        boxed: HashSet::new(),
        loc: "\"\"".into(),
        in_async: false,
        catches: dg_ir::caught::catches_panics(p),
    };
    let mut bodies = String::new();
    for (i, f) in p.funcs.iter().enumerate() {
        if f.c_abi || f.extern_c.is_some() {
            continue; // reported when called
        }
        g.func(i, f, &mut bodies);
    }
    let helpers = g.helpers();
    if let Some(e) = g.err {
        return Err(e);
    }
    let mut out = String::with_capacity(RUNTIME.len() + bodies.len() + helpers.len() + 512);
    out.push_str(RUNTIME);
    out.push_str("\n// ---- helpers\n");
    out.push_str(&helpers);
    out.push_str("\n// ---- functions\n");
    out.push_str(&bodies);
    out.push_str("\n// ---- main\n");
    let async_main = dg_ir::validate::async_out(&p.funcs[p.entry]).is_some();
    if p.tests.is_empty() && async_main {
        let _ = writeln!(out, "async function main() {{ await f{}(); }}", p.entry);
    } else if p.tests.is_empty() {
        let _ = writeln!(out, "function main() {{ f{}(); }}", p.entry);
    } else {
        let names: Vec<String> = p.tests.iter().map(|t| format!("f{}", t.1)).collect();
        let _ = writeln!(
            out,
            "async function main() {{\n  const tests = [{}];\n  const a = process.argv[2];\n  const i = /^[0-9]+$/.test(a === undefined ? \"\" : a) ? Number(a) : -1;\n  if (i < 0 || i >= tests.length) {{\n    process.stderr.write(\"dg: chỉ số test không hợp lệ\\n\");\n    process.exitCode = 2;\n    return;\n  }}\n  await tests[i]();\n}}",
            names.join(", ")
        );
    }
    if async_main || !p.tests.is_empty() {
        out.push_str("process.on(\"unhandledRejection\", (e) => {\n  if (e === STOPPED) return;\n  if (e === PANIC || stack_crash(e)) {\n    process.exitCode ??= 101;\n    leave();\n    return;\n  }\n  throw e;\n});\nmain().then(leave, (e) => {\n  if (e !== PANIC && !stack_crash(e)) {\n    net_shutdown();\n    flush();\n    throw e;\n  }\n  leave();\n});\n");
    } else {
        out.push_str("try {\n  main();\n} catch (e) {\n  if (e !== PANIC && !stack_crash(e)) {\n    flush();\n    throw e;\n  }\n}\nflush();\n");
    }
    Ok(out)
}

/// JS string literal (ASCII only: everything else as `\u{..}`).
fn js_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            ' '..='~' => o.push(c),
            _ => {
                let _ = write!(o, "\\u{{{:X}}}", c as u32);
            }
        }
    }
    o.push('"');
    o
}

fn int_range(k: IntTy) -> (i128, i128) {
    let b = k.bits();
    if k.signed() {
        (-(1i128 << (b - 1)), (1i128 << (b - 1)) - 1)
    } else {
        (0, (1i128 << b) - 1)
    }
}

fn int_name(k: IntTy) -> &'static str {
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

fn is_big(t: &Ty) -> bool {
    matches!(t, Ty::Int(k) if k.bits() == 64)
}

/// Values that are never mutated in place (cloning is the identity).
fn immut(t: &Ty) -> bool {
    matches!(
        t,
        Ty::Unit
            | Ty::Never
            | Ty::Bool
            | Ty::Char
            | Ty::Int(_)
            | Ty::Float(_)
            | Ty::Str
            | Ty::Ref(_)
            | Ty::Fn(..)
            | Ty::Clo(..)
            | Ty::Rc(..)
    )
}

const WEAK_JS: &str =
    "`Weak` không chạy được trên đích JavaScript: GC không cho biết lúc nào giá trị bị hủy";

/// Dereference an expression through every Ref layer of its type.
fn deref_all(mut e: String, mut t: &Ty) -> (String, Ty) {
    while let Ty::Ref(i) = t {
        e = format!("{e}.o[{e}.k]");
        t = i;
    }
    (e, t.clone())
}

struct Pl {
    rd: String,  // lvalue expression
    ptr: String, // pointer (`Ty::Ref`) to the place
    ty: Ty,
}

struct Gen<'a> {
    p: &'a Program,
    err: Option<String>,
    tys: Vec<Ty>,
    ty_ids: HashMap<Ty, usize>,
    need_clone: BTreeSet<usize>,
    need_fmt: BTreeSet<usize>,
    tmp: usize,
    /// Locals of the current function whose address is taken as a whole.
    boxed: HashSet<LocalId>,
    /// JS expression for the location of the statement being emitted (compile-time `SetLoc` marker): passed as
    /// the last argument of every op that can panic, so nothing is stored at run time.
    loc: String,
    in_async: bool,
    catches: bool,
}

fn scan_boxed(stmts: &[Stmt], out: &mut HashSet<LocalId>) {
    for s in stmts {
        match s {
            Stmt::Assign(_, Rvalue::Ref(Place::Local(l)))
            | Stmt::Eval(Rvalue::Ref(Place::Local(l))) => {
                out.insert(*l);
            }
            Stmt::If { then, els, .. } => {
                scan_boxed(then, out);
                scan_boxed(els, out);
            }
            Stmt::Loop(b) => scan_boxed(b, out),
            Stmt::Switch { cases, default, .. } => {
                for (_, b) in cases {
                    scan_boxed(b, out);
                }
                scan_boxed(default, out);
            }
            _ => {}
        }
    }
}

impl<'a> Gen<'a> {
    fn fail(&mut self, msg: String) {
        if self.err.is_none() {
            self.err = Some(msg);
        }
    }

    fn tid(&mut self, t: &Ty) -> usize {
        if let Some(&i) = self.ty_ids.get(t) {
            return i;
        }
        self.tys.push(t.clone());
        self.ty_ids.insert(t.clone(), self.tys.len() - 1);
        self.tys.len() - 1
    }

    /// Rejects types that exist only for FFI / threads.
    fn check_ty(&mut self, t: &Ty) {
        match t {
            Ty::Ptr(_) | Ty::CFn(..) => {
                self.fail("con trỏ C (FFI) không chạy được trên đích JavaScript".into())
            }
            // `Receiver` is a Promise and `Scope` a task group here; real threads/channels fail at their ops
            Ty::JoinHandle(_) | Ty::Sender(_) => {
                self.fail("thread/kênh không chạy được trên đích JavaScript".into())
            }
            Ty::Weak(_) => self.fail(WEAK_JS.into()),
            Ty::Adt(id) if self.p.types[*id].c_name.is_some() || self.p.types[*id].c_union => self
                .fail(format!(
                    "kiểu C `{}` (FFI) không chạy được trên đích JavaScript",
                    self.p.types[*id].name
                )),
            Ty::List(e) | Ty::Array(e, _) | Ty::Ref(e) => self.check_ty(e),
            Ty::Dict(k, v) => {
                self.check_ty(k);
                self.check_ty(v);
            }
            Ty::Fn(ps, r) | Ty::Clo(ps, r) => {
                for p in ps {
                    self.check_ty(p);
                }
                self.check_ty(r);
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------ per-type expressions

    fn zero(&mut self, t: &Ty) -> String {
        self.check_ty(t);
        match t {
            Ty::Int(k) if k.bits() == 64 => "0n".into(),
            Ty::Int(_) | Ty::Char | Ty::Float(_) => "0".into(),
            Ty::Bool => "false".into(),
            Ty::Str => "\"\"".into(),
            Ty::List(_) => "[]".into(),
            Ty::Dict(..) => "new Map()".into(),
            Ty::Array(e, n) => {
                let z = self.zero(e);
                format!("Array.from({{length: {n}}}, () => {z})")
            }
            Ty::Adt(id) => match &self.p.types[*id].kind {
                TypeDefKind::Struct { fields, .. } => {
                    let z: Vec<String> = fields.clone().iter().map(|(_, t)| self.zero(t)).collect();
                    format!("[{}]", z.join(", "))
                }
                TypeDefKind::Enum { variants } => {
                    let mut z = vec!["0".to_string()];
                    if let Some((_, ts)) = variants.clone().first() {
                        z.extend(ts.iter().map(|t| self.zero(t)));
                    }
                    format!("[{}]", z.join(", "))
                }
            },
            _ => "null".into(),
        }
    }

    /// Expression deep-copying `e` (of type `t`).
    fn clone_expr(&mut self, t: &Ty, e: &str) -> String {
        match t {
            Ty::List(el) | Ty::Array(el, _) => {
                if immut(el) {
                    format!("{e}.slice()")
                } else {
                    let c = self.clone_expr(el, "x");
                    format!("{e}.map((x) => {c})")
                }
            }
            Ty::Dict(_, v) => {
                if immut(v) {
                    format!("new Map({e})")
                } else {
                    let c = self.clone_expr(v, "v");
                    format!("new Map(Array.from({e}, ([k, v]) => [k, {c}]))")
                }
            }
            Ty::Adt(_) => {
                let id = self.tid(t);
                self.need_clone.insert(id);
                format!("cl{id}({e})")
            }
            _ => e.to_string(),
        }
    }

    /// Nested display (str/char quoted) of `e`.
    fn fmt_expr(&mut self, t: &Ty, e: &str) -> String {
        self.check_ty(t);
        match t {
            Ty::Unit | Ty::Never => "\"\"".into(),
            Ty::Int(_) => format!("String({e})"),
            Ty::Bool => format!("({e} ? \"true\" : \"false\")"),
            Ty::Char => format!("fmt_char({e})"),
            Ty::Str => format!("fmt_str({e})"),
            Ty::Float(FloatTy::F64) => format!("ff64({e})"),
            Ty::Float(FloatTy::F32) => format!("ff32({e})"),
            Ty::Ref(i) => self.fmt_expr(i, &format!("{e}.o[{e}.k]")),
            Ty::Adt(_) | Ty::List(_) | Ty::Dict(..) | Ty::Array(..) => {
                let id = self.tid(t);
                self.need_fmt.insert(id);
                format!("fm{id}({e})")
            }
            _ => {
                self.fail("kiểu không thể hiển thị trên đích JavaScript".into());
                "\"\"".into()
            }
        }
    }

    /// Top-level display: str/char raw.
    fn fmt_top(&mut self, e: String, ty: &Ty) -> String {
        let (e, t) = deref_all(e, ty);
        match t {
            Ty::Str => e,
            Ty::Char => format!("String.fromCodePoint({e})"),
            _ => self.fmt_expr(&t, &e),
        }
    }

    /// Generates every requested clone/fmt helper (which may request more).
    fn helpers(&mut self) -> String {
        let mut out = String::new();
        let (mut dc, mut df) = (HashSet::new(), HashSet::new());
        loop {
            let nc: Vec<usize> = self
                .need_clone
                .iter()
                .copied()
                .filter(|i| !dc.contains(i))
                .collect();
            let nf: Vec<usize> = self
                .need_fmt
                .iter()
                .copied()
                .filter(|i| !df.contains(i))
                .collect();
            if nc.is_empty() && nf.is_empty() {
                return out;
            }
            for id in nc {
                dc.insert(id);
                self.clone_helper(id, &mut out);
            }
            for id in nf {
                df.insert(id);
                self.fmt_helper(id, &mut out);
            }
        }
    }

    fn clone_helper(&mut self, id: usize, o: &mut String) {
        let Ty::Adt(tid) = self.tys[id].clone() else {
            return;
        };
        match self.p.types[tid].kind.clone() {
            TypeDefKind::Struct { fields, .. } => {
                let fs: Vec<String> = fields
                    .iter()
                    .enumerate()
                    .map(|(i, (_, t))| {
                        self.check_ty(t);
                        self.clone_expr(t, &format!("v[{i}]"))
                    })
                    .collect();
                let _ = writeln!(o, "function cl{id}(v) {{ return [{}]; }}", fs.join(", "));
            }
            TypeDefKind::Enum { variants } => {
                let mut s = format!("function cl{id}(v) {{ switch (v[0]) {{");
                for (vi, (_, ts)) in variants.iter().enumerate() {
                    let mut parts = vec![vi.to_string()];
                    for (i, t) in ts.iter().enumerate() {
                        self.check_ty(t);
                        parts.push(self.clone_expr(t, &format!("v[{}]", i + 1)));
                    }
                    let _ = write!(s, " case {vi}: return [{}];", parts.join(", "));
                }
                s.push_str(" default: return v.slice(); } }\n");
                o.push_str(&s);
            }
        }
    }

    fn fmt_helper(&mut self, id: usize, o: &mut String) {
        let t = self.tys[id].clone();
        match &t {
            Ty::List(e) | Ty::Array(e, _) => {
                let f = self.fmt_expr(e, "x");
                let _ = writeln!(
                    o,
                    "function fm{id}(v) {{ return fmt_list(v, (x) => {f}); }}"
                );
            }
            Ty::Dict(k, v) => {
                let (fk, fv) = (self.fmt_expr(k, "x"), self.fmt_expr(v, "x"));
                let _ = writeln!(
                    o,
                    "function fm{id}(v) {{ return fmt_dict(v, (x) => {fk}, (x) => {fv}); }}"
                );
            }
            Ty::Adt(tid) => {
                let td = &self.p.types[*tid];
                let disp = td.name.split('[').next().unwrap_or("").to_string();
                match td.kind.clone() {
                    TypeDefKind::Struct { fields, is_tuple } => {
                        let mut parts = vec![js_str(&if is_tuple {
                            "(".to_string()
                        } else {
                            format!("{disp}(")
                        })];
                        for (i, (name, t)) in fields.iter().enumerate() {
                            if i > 0 {
                                parts.push("\", \"".into());
                            }
                            if !is_tuple {
                                parts.push(js_str(&format!("{name}=")));
                            }
                            parts.push(self.fmt_expr(t, &format!("v[{i}]")));
                        }
                        if is_tuple && fields.len() == 1 {
                            parts.push("\",\"".into());
                        }
                        parts.push("\")\"".into());
                        let _ =
                            writeln!(o, "function fm{id}(v) {{ return {}; }}", parts.join(" + "));
                    }
                    TypeDefKind::Enum { variants } => {
                        let mut s = format!("function fm{id}(v) {{ switch (v[0]) {{");
                        for (vi, (name, ts)) in variants.iter().enumerate() {
                            let mut parts = vec![js_str(name)];
                            if !ts.is_empty() {
                                parts.push("\"(\"".into());
                            }
                            for (i, t) in ts.iter().enumerate() {
                                if i > 0 {
                                    parts.push("\", \"".into());
                                }
                                parts.push(self.fmt_expr(t, &format!("v[{}]", i + 1)));
                            }
                            if !ts.is_empty() {
                                parts.push("\")\"".into());
                            }
                            let _ = write!(s, " case {vi}: return {};", parts.join(" + "));
                        }
                        s.push_str(" default: return \"\"; } }\n");
                        o.push_str(&s);
                    }
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------ functions

    fn func(&mut self, id: FuncId, f: &Func, o: &mut String) {
        self.tmp = 0;
        self.loc = "\"\"".into();
        self.boxed.clear();
        let mut boxed = HashSet::new();
        scan_boxed(&f.body, &mut boxed);
        self.boxed = boxed;
        self.check_ty(&f.ret);
        for l in &f.locals {
            self.check_ty(&l.ty);
        }
        let mut ps: Vec<String> = Vec::new();
        if !f.captures.is_empty() {
            ps.push("env".into());
        }
        ps.extend(f.params.iter().map(|l| format!("l{l}")));
        self.in_async = dg_ir::validate::async_out(f).is_some();
        let (list, title) = (ps.join(", "), f.name.replace('\n', " "));
        let name = js_str(&f.name);
        if self.in_async {
            let all = [&["task".to_string()][..], &ps].concat().join(", ");
            let _ = writeln!(
                o,
                "function f{id}({list}) {{ return bt_task({name}, (task) => run{id}({all})); }}"
            );
            let _ = writeln!(o, "async function run{id}({all}) {{ // {title}");
        } else {
            let _ = writeln!(o, "function f{id}({list}) {{ // {title}\n  bt_in({name});");
        }
        for &l in &f.params {
            if self.boxed.contains(&l) {
                let _ = writeln!(o, "  l{l} = mkcell(l{l});");
            }
        }
        for (n, &c) in f.captures.iter().enumerate() {
            if self.boxed.contains(&c) {
                let _ = writeln!(o, "  let l{c} = mkcell(env[{n}]);");
            } else {
                let _ = writeln!(o, "  let l{c} = env[{n}];");
            }
        }
        for (i, l) in f.locals.iter().enumerate() {
            if f.params.contains(&i) || f.captures.contains(&i) {
                continue;
            }
            let z = self.zero(&l.ty);
            if self.boxed.contains(&i) {
                let _ = writeln!(o, "  let l{i} = mkcell({z});");
            } else {
                let _ = writeln!(o, "  let l{i} = {z};");
            }
        }
        self.block(f, &f.body, 1, o);
        if f.ret == Ty::Unit && !self.in_async {
            o.push_str("  BT_N--;\n");
        }
        self.in_async = false;
        o.push_str("}\n\n");
    }

    fn block(&mut self, f: &Func, stmts: &[Stmt], ind: usize, o: &mut String) {
        // a location only holds inside one straight-line run (the front re-emits it after every block)
        self.loc = "\"\"".into();
        for s in stmts {
            self.stmt(f, s, ind, o);
        }
        self.loc = "\"\"".into();
    }

    fn stmt(&mut self, f: &Func, s: &Stmt, ind: usize, o: &mut String) {
        let pad = "  ".repeat(ind);
        match s {
            Stmt::Assign(place, rv) => {
                let dst = self.place(f, place).rd;
                let e = self.rvalue(f, rv);
                let _ = writeln!(o, "{pad}{dst} = {e};");
            }
            Stmt::Eval(Rvalue::Builtin(Builtin::AsyncFn, ..)) => {} // marker: see `func`
            Stmt::Eval(Rvalue::Builtin(Builtin::SetLoc, args, _)) => {
                let Operand::Const(Const::Str(s)) = &args[0] else {
                    panic!("dg-jsgen: SetLoc needs a str literal")
                };
                self.loc = js_str(s);
            }
            Stmt::Eval(rv) => {
                let e = self.rvalue(f, rv);
                let _ = writeln!(o, "{pad}{e};");
            }
            Stmt::Drop(_) => {}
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
            Stmt::Contract(..) => unreachable!("dg_ir::contract::flatten runs first"),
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
            Stmt::Return(None) => {
                let dec = if self.in_async { "" } else { "BT_N--; " };
                let _ = writeln!(o, "{pad}{{ {dec}return; }}");
            }
            Stmt::Return(Some(op)) => {
                let (e, _) = self.operand(f, op);
                let dec = if self.in_async { "" } else { "BT_N--; " };
                let _ = writeln!(o, "{pad}{{ {dec}return {e}; }}");
            }
            Stmt::Switch {
                scrut,
                cases,
                default,
            } => {
                let q = self.place(f, scrut);
                let (e, _) = deref_all(q.rd, &q.ty);
                self.tmp += 1;
                let t = format!("t{}", self.tmp);
                let _ = writeln!(o, "{pad}{{ const {t} = {e}[0];");
                for (n, (tag, body)) in cases.iter().enumerate() {
                    let kw = if n == 0 { "if" } else { "} else if" };
                    let _ = writeln!(o, "{pad}{kw} ({t} === {tag}) {{");
                    self.block(f, body, ind + 1, o);
                }
                if cases.is_empty() {
                    let _ = writeln!(o, "{pad}{{");
                } else {
                    let _ = writeln!(o, "{pad}}} else {{");
                }
                self.block(f, default, ind + 1, o);
                let _ = writeln!(o, "{pad}}} }}");
            }
        }
    }

    // ------------------------------------------------------------ places & operands

    fn place(&mut self, f: &Func, p: &Place) -> Pl {
        match p {
            Place::Local(l) => {
                let n = format!("l{l}");
                let ty = f.locals[*l].ty.clone();
                if self.boxed.contains(l) {
                    Pl {
                        rd: format!("{n}.v"),
                        ptr: n,
                        ty,
                    }
                } else {
                    Pl {
                        rd: n.clone(),
                        ptr: n,
                        ty,
                    }
                }
            }
            Place::Deref(i) => {
                let q = self.place(f, i);
                let Ty::Ref(t) = q.ty else {
                    self.fail("nội bộ: Deref của kiểu không phải Ref".into());
                    return Pl {
                        rd: "null".into(),
                        ptr: "null".into(),
                        ty: Ty::Unit,
                    };
                };
                Pl {
                    rd: format!("{0}.o[{0}.k]", q.rd),
                    ptr: q.rd,
                    ty: *t,
                }
            }
            Place::Field(i, n) => {
                let q = self.place(f, i);
                let (base, t) = deref_all(q.rd, &q.ty);
                let ty = match &t {
                    Ty::Adt(id) => match &self.p.types[*id].kind {
                        TypeDefKind::Struct { fields, .. } => fields[*n].1.clone(),
                        _ => Ty::Unit,
                    },
                    _ => Ty::Unit,
                };
                Pl {
                    rd: format!("{base}[{n}]"),
                    ptr: format!("{{o: {base}, k: {n}}}"),
                    ty,
                }
            }
            Place::VariantField(i, v, n) => {
                let q = self.place(f, i);
                let (base, t) = deref_all(q.rd, &q.ty);
                let ty = match &t {
                    Ty::Adt(id) => match &self.p.types[*id].kind {
                        TypeDefKind::Enum { variants } => variants[*v].1[*n].clone(),
                        _ => Ty::Unit,
                    },
                    _ => Ty::Unit,
                };
                let k = n + 1;
                Pl {
                    rd: format!("{base}[{k}]"),
                    ptr: format!("{{o: {base}, k: {k}}}"),
                    ty,
                }
            }
            Place::Index(i, idx) | Place::IndexU(i, idx) => {
                let q = self.place(f, i);
                let (base, t) = deref_all(q.rd, &q.ty);
                let (ix, _) = self.operand_val(f, idx);
                let (len, ty) = match &t {
                    Ty::Array(e, n) => (n.to_string(), (**e).clone()),
                    Ty::List(e) => (format!("{base}.length"), (**e).clone()),
                    _ => ("0".into(), Ty::Unit),
                };
                let key = format!("idx({ix}, {len}, {})", self.loc);
                Pl {
                    rd: format!("{base}[{key}]"),
                    ptr: format!("{{o: {base}, k: {key}}}"),
                    ty,
                }
            }
        }
    }

    fn operand(&mut self, f: &Func, op: &Operand) -> (String, Ty) {
        match op {
            Operand::Copy(p) => {
                let q = self.place(f, p);
                // Arrays are Copy: a read is a real copy.
                let e = if matches!(q.ty, Ty::Array(..)) {
                    self.clone_expr(&q.ty, &q.rd)
                } else {
                    q.rd
                };
                (e, q.ty)
            }
            Operand::Const(c) => self.konst(c),
        }
    }

    fn operand_val(&mut self, f: &Func, op: &Operand) -> (String, Ty) {
        let (e, t) = self.operand(f, op);
        deref_all(e, &t)
    }

    fn konst(&mut self, c: &Const) -> (String, Ty) {
        match c {
            Const::Int(v, k) => {
                let e = if k.bits() == 64 {
                    format!("({v}n)")
                } else {
                    format!("({v})")
                };
                (e, Ty::Int(*k))
            }
            Const::Float(v, k) => {
                let lit = |v: f64| {
                    if v.is_nan() {
                        "NaN".to_string()
                    } else if v.is_infinite() {
                        (if v < 0.0 { "(-Infinity)" } else { "Infinity" }).to_string()
                    } else {
                        format!("({v:e})")
                    }
                };
                let e = if *k == FloatTy::F32 {
                    format!("Math.fround({})", lit(*v as f32 as f64))
                } else {
                    lit(*v)
                };
                (e, Ty::Float(*k))
            }
            Const::Bool(b) => ((if *b { "true" } else { "false" }).into(), Ty::Bool),
            Const::Char(c) => (format!("{}", *c as u32), Ty::Char),
            Const::Str(s) => (js_str(s), Ty::Str),
        }
    }

    // ------------------------------------------------------------ rvalues

    fn rvalue(&mut self, f: &Func, rv: &Rvalue) -> String {
        match rv {
            Rvalue::Use(op) => self.operand(f, op).0,
            Rvalue::Ref(p) => self.place(f, p).ptr,
            Rvalue::Bin(op, a, b) => self.bin(f, *op, a, b),
            Rvalue::Un(op, a) => {
                let (e, t) = self.operand_val(f, a);
                match (op, &t) {
                    (UnOp::Neg, Ty::Int(k)) => format!("{}.neg({e}, {})", int_name(*k), self.loc),
                    (UnOp::Neg, _) => format!("(-{e})"),
                    (UnOp::Not, _) => format!("(!{e})"),
                }
            }
            Rvalue::Cast(op, to) => {
                let (e, from) = self.operand_val(f, op);
                self.cast(e, &from, to)
            }
            Rvalue::Call(fid, args) => {
                let callee = &self.p.funcs[*fid];
                if let (false, Some(sym)) = (callee.c_abi, &callee.extern_c) {
                    if JS_EXTERNS.contains(&sym.as_str()) {
                        let a: Vec<String> = args.iter().map(|a| self.operand(f, a).0).collect();
                        return format!("(curLoc = {}, x_{sym}({}))", self.loc, a.join(", "));
                    }
                }
                if callee.c_abi || callee.extern_c.is_some() {
                    self.fail(format!(
                        "hàm ngoài `{}` (FFI/std extern) không chạy được trên đích JavaScript",
                        callee.name
                    ));
                    return "null".into();
                }
                let a: Vec<String> = args.iter().map(|a| self.operand(f, a).0).collect();
                format!("(btSite = {}, f{fid}({}))", self.loc, a.join(", "))
            }
            Rvalue::Builtin(b, args, ret) => self.builtin(f, *b, args, ret),
            Rvalue::Struct(id, ops) => {
                if self.p.types[*id].c_name.is_some() {
                    self.check_ty(&Ty::Adt(*id));
                }
                let a: Vec<String> = ops.iter().map(|a| self.operand(f, a).0).collect();
                format!("[{}]", a.join(", "))
            }
            Rvalue::Variant(_, v, ops) => {
                let mut a = vec![v.to_string()];
                a.extend(ops.iter().map(|a| self.operand(f, a).0));
                format!("[{}]", a.join(", "))
            }
            Rvalue::List(_, ops) | Rvalue::Array(_, ops) => {
                let a: Vec<String> = ops.iter().map(|a| self.operand(f, a).0).collect();
                format!("[{}]", a.join(", "))
            }
            Rvalue::Dict(_, _, pairs) => {
                let a: Vec<String> = pairs
                    .iter()
                    .map(|(k, v)| format!("[{}, {}]", self.operand(f, k).0, self.operand(f, v).0))
                    .collect();
                format!("new Map([{}])", a.join(", "))
            }
            Rvalue::Clone(p) => {
                let q = self.place(f, p);
                let (e, t) = deref_all(q.rd, &q.ty);
                self.clone_expr(&t, &e)
            }
            Rvalue::Closure(fid, caps) => {
                if caps.is_empty() {
                    return format!("f{fid}");
                }
                let c: Vec<String> = caps.iter().map(|c| self.operand(f, c).0).collect();
                format!("((e) => (...a) => f{fid}(e, ...a))([{}])", c.join(", "))
            }
            Rvalue::CloNew(fid, caps) => {
                if caps.is_empty() {
                    return format!("f{fid}");
                }
                // captured values are boxed as references (`{o, k}`) like the borrows of `Closure`
                let c: Vec<String> = caps
                    .iter()
                    .map(|c| format!("{{o: [{}], k: 0}}", self.operand(f, c).0))
                    .collect();
                format!("((e) => (...a) => f{fid}(e, ...a))([{}])", c.join(", "))
            }
            Rvalue::CloView(c) => self.operand_val(f, c).0,
            Rvalue::CallFn(c, args) => {
                let (c, _) = self.operand_val(f, c);
                let a: Vec<String> = args.iter().map(|a| self.operand(f, a).0).collect();
                format!("(btSite = {}, {c}({}))", self.loc, a.join(", "))
            }
            Rvalue::CFnPtr(_) | Rvalue::CallCFn(..) => {
                self.fail("con trỏ hàm C (FFI) không chạy được trên đích JavaScript".into());
                "null".into()
            }
            Rvalue::Tag(p) => {
                let q = self.place(f, p);
                format!("{}[0]", deref_all(q.rd, &q.ty).0)
            }
            Rvalue::Format(parts) => self.format(f, parts),
            Rvalue::Zero(t) => self.zero(t),
        }
    }

    fn format(&mut self, f: &Func, parts: &[FmtPart]) -> String {
        let mut out: Vec<String> = Vec::new();
        for part in parts {
            match part {
                FmtPart::Lit(s) => out.push(js_str(s)),
                FmtPart::Val(op, ty) => {
                    let (e, _) = self.operand(f, op);
                    out.push(self.fmt_top(e, ty));
                }
                FmtPart::Spec(op, ty, sp) | FmtPart::SpecDyn(op, ty, sp, ..) => {
                    let (wdyn, pdyn) = match part {
                        FmtPart::SpecDyn(_, _, _, w, p) => (
                            w.as_ref()
                                .map(|x| format!("Number({})", self.operand(f, x).0)),
                            p.as_ref()
                                .map(|x| format!("Number({})", self.operand(f, x).0)),
                        ),
                        _ => (None, None),
                    };
                    let has_w = wdyn.is_some() || sp.width > 0;
                    let wexpr = wdyn.unwrap_or_else(|| sp.width.to_string());
                    let (e, _) = self.operand(f, op);
                    let (e, t) = deref_all(e, ty);
                    let numeric = matches!(t, Ty::Int(_) | Ty::Float(_));
                    let text = match (&t, sp.kind, pdyn.or(sp.precision.map(|p| p.to_string()))) {
                        (Ty::Int(_), Some(kind), _) => {
                            let base = if kind == 'b' { 2 } else { 16 };
                            let up = if kind == 'X' { ".toUpperCase()" } else { "" };
                            format!("{e}.toString({base}){up}")
                        }
                        (Ty::Float(_), _, Some(p)) => format!("fmt_fixed({e}, {p})"),
                        _ => self.fmt_top(e, &t),
                    };
                    if has_w {
                        let align = match (sp.align, numeric) {
                            (Some(Align::Left), _) | (None, false) => 0,
                            (Some(Align::Right), _) | (None, true) => 1,
                            (Some(Align::Center), _) => 2,
                        };
                        let zero = sp.zero && sp.align.is_none() && numeric;
                        out.push(format!(
                            "pad({text}, {}, {align}, {zero}, {})",
                            sp.fill as u32, wexpr
                        ));
                    } else {
                        out.push(text);
                    }
                }
            }
        }
        match out.len() {
            0 => "\"\"".into(),
            1 => format!("(\"\" + {})", out[0]),
            _ => format!("({})", out.join(" + ")),
        }
    }

    fn bin(&mut self, f: &Func, op: BinOp, a: &Operand, b: &Operand) -> String {
        let (x, t) = self.operand_val(f, a);
        let (y, _) = self.operand_val(f, b);
        let cmp_op = match op {
            BinOp::Eq => Some("==="),
            BinOp::Ne => Some("!=="),
            BinOp::Lt => Some("<"),
            BinOp::Le => Some("<="),
            BinOp::Gt => Some(">"),
            BinOp::Ge => Some(">="),
            _ => None,
        };
        match &t {
            Ty::Str => match op {
                BinOp::Add => format!("({x} + {y})"),
                BinOp::Eq | BinOp::Ne => format!("({x} {} {y})", cmp_op.unwrap()),
                _ => format!("(s_cmp({x}, {y}) {} 0)", cmp_op.unwrap_or("<")),
            },
            Ty::Int(k) => {
                let n = int_name(*k);
                let loc = self.loc.clone();
                let call = |m: &str| format!("{n}.{m}({x}, {y}, {loc})");
                let wcall = |m: &str| format!("{n}.{m}({x}, {y})");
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
                    BinOp::BitAnd => wcall("and"),
                    BinOp::BitOr => wcall("or"),
                    BinOp::BitXor => wcall("xor"),
                    _ => format!("({x} {} {y})", cmp_op.unwrap()),
                }
            }
            Ty::Float(k) => {
                let r = |e: String| {
                    if *k == FloatTy::F32 {
                        format!("Math.fround({e})")
                    } else {
                        e
                    }
                };
                match op {
                    BinOp::Add => r(format!("({x} + {y})")),
                    BinOp::Sub => r(format!("({x} - {y})")),
                    BinOp::Mul => r(format!("({x} * {y})")),
                    BinOp::Div => r(format!("({x} / {y})")),
                    BinOp::Mod => r(format!("({x} % {y})")),
                    _ => format!("({x} {} {y})", cmp_op.unwrap_or("===")),
                }
            }
            _ => match op {
                BinOp::BitAnd => format!("({x} && {y})"),
                BinOp::BitOr => format!("({x} || {y})"),
                BinOp::BitXor => format!("({x} !== {y})"),
                _ => format!("({x} {} {y})", cmp_op.unwrap_or("===")),
            },
        }
    }

    fn cast(&mut self, e: String, from: &Ty, to: &Ty) -> String {
        match (from, to) {
            (a, b) if a == b => e,
            (Ty::Int(_) | Ty::Char | Ty::Bool, Ty::Int(d)) => {
                let (slo, shi) = match from {
                    Ty::Int(k) => int_range(*k),
                    Ty::Char => (0, 0x10FFFF),
                    _ => (0, 1),
                };
                let e = if matches!(from, Ty::Bool) {
                    format!("({e} ? 1 : 0)")
                } else {
                    e
                };
                let (dlo, dhi) = int_range(*d);
                let (sb, db) = (is_big(from), is_big(to));
                let conv = |x: String| match (sb, db) {
                    (true, false) => format!("Number({x})"),
                    (false, true) => format!("BigInt({x})"),
                    _ => x,
                };
                if slo >= dlo && shi <= dhi {
                    conv(e)
                } else if !sb && !db {
                    format!("cast_n({e}, {dlo}, {dhi}, {})", self.loc)
                } else {
                    let b = if sb { e } else { format!("BigInt({e})") };
                    let c = format!("cast_b({b}, {dlo}n, {dhi}n, {})", self.loc);
                    if db {
                        c
                    } else {
                        format!("Number({c})")
                    }
                }
            }
            (Ty::Int(_), Ty::Char) => format!("to_char({e}, {})", self.loc),
            (Ty::Float(_), Ty::Int(d)) => {
                let b = d.bits();
                let big = b == 64;
                if d.signed() {
                    let hi = 2f64.powi(b as i32 - 1);
                    format!("f2i_s({e}, {}, {}, {big}, {})", -hi, hi, self.loc)
                } else {
                    format!("f2i_u({e}, {}, {big}, {})", 2f64.powi(b as i32), self.loc)
                }
            }
            (Ty::Int(_) | Ty::Char | Ty::Bool, Ty::Float(fk)) => {
                if is_big(from) && *fk == FloatTy::F32 {
                    return format!("i2f32({e})");
                }
                let n = match from {
                    Ty::Bool => format!("({e} ? 1 : 0)"),
                    _ if is_big(from) => format!("Number({e})"),
                    _ => e,
                };
                if *fk == FloatTy::F32 {
                    format!("Math.fround({n})")
                } else {
                    n
                }
            }
            (Ty::Float(_), Ty::Float(FloatTy::F32)) => format!("Math.fround({e})"),
            (Ty::Float(_), Ty::Float(_)) => e,
            _ => {
                self.fail(format!(
                    "phép chuyển kiểu {from:?} -> {to:?} không hỗ trợ trên đích JavaScript"
                ));
                e
            }
        }
    }

    // ------------------------------------------------------------ builtins

    fn builtin(&mut self, f: &Func, b: Builtin, args: &[Operand], ret: &Ty) -> String {
        use Builtin::*;
        let v = |g: &mut Self, i: usize| g.operand_val(f, &args[i]).0;
        match b {
            PrintStr => format!("wout({} + \"\\n\")", v(self, 0)),
            Panic | Unreachable => format!("panic({}, {})", v(self, 0), self.loc),
            SetLoc => unreachable!("SetLoc is a compile-time marker handled in stmt()"),
            StrLen => format!("BigInt(blen({}))", v(self, 0)),
            StrAt => format!("s_at({}, {}, {})", v(self, 0), v(self, 1), self.loc),
            StrSlice => format!(
                "s_slice({}, {}, {}, {})",
                v(self, 0),
                v(self, 1),
                v(self, 2),
                self.loc
            ),
            StrLines => format!("s_lines({})", v(self, 0)),
            StrSplit => format!("s_split({}, {})", v(self, 0), v(self, 1)),
            StrTrim => format!("s_trim({})", v(self, 0)),
            StrParseInt => format!("s_parse_int({})", v(self, 0)),
            StrContains => format!("{}.includes({})", v(self, 0), v(self, 1)),
            StrStartsWith => format!("{}.startsWith({})", v(self, 0), v(self, 1)),
            StrEndsWith => format!("{}.endsWith({})", v(self, 0), v(self, 1)),
            StrChars => format!("s_chars({})", v(self, 0)),
            ListLen => format!("BigInt({}.length)", v(self, 0)),
            ListPush => format!("{}.push({})", v(self, 0), self.operand(f, &args[1]).0),
            ListPop => format!("l_pop({})", v(self, 0)),
            ListRemove => format!("l_rem({}, {}, {})", v(self, 0), v(self, 1), self.loc),
            ListInsert => format!(
                "l_ins({}, {}, {}, {})",
                v(self, 0),
                v(self, 1),
                self.operand(f, &args[2]).0,
                self.loc
            ),
            ListExtend => {
                let (other, t) = self.operand_val(f, &args[1]);
                let Ty::List(elem) = t else {
                    self.fail("nội bộ: ListExtend trên kiểu không phải list".into());
                    return "null".into();
                };
                let cl = self.clone_expr(&elem, "x");
                format!("l_extend({}, {other}, (x) => {cl})", v(self, 0))
            }
            ListClear => format!("({}.length = 0)", v(self, 0)),
            ListSlice => {
                let e = format!(
                    "l_slice({}, {}, {}, {})",
                    v(self, 0),
                    v(self, 1),
                    v(self, 2),
                    self.loc
                );
                let c = self.clone_expr(ret, "x");
                // `l_slice` returns a fresh array; deep-copy the elements only when needed.
                if c == "x.slice()" {
                    e
                } else {
                    format!("((x) => {c})({e})")
                }
            }
            DictLen => format!("BigInt({}.size)", v(self, 0)),
            DictContains => format!("{}.has({})", v(self, 0), v(self, 1)),
            DictFind => format!("({}.has({}) ? 0n : -1n)", v(self, 0), v(self, 1)),
            DictInsert => format!(
                "{}.set({}, {})",
                v(self, 0),
                self.operand(f, &args[1]).0,
                self.operand(f, &args[2]).0
            ),
            DictClear => format!("{}.clear()", v(self, 0)),
            DictRemove => format!("d_remove({}, {})", v(self, 0), v(self, 1)),
            DictKeys => format!("Array.from({}.keys())", v(self, 0)),
            DictValues => {
                let (_, t) = self.operand_val(f, &args[0]);
                let Ty::Dict(_, vt) = t else {
                    self.fail("nội bộ: DictValues trên kiểu không phải dict".into());
                    return "null".into();
                };
                let c = self.clone_expr(&vt, "x");
                format!("Array.from({}.values(), (x) => {c})", v(self, 0))
            }
            DictRef | DictSlot => {
                let (d, t) = self.operand_val(f, &args[0]);
                let Ty::Dict(kt, _) = t else {
                    self.fail("nội bộ: dict builtin trên kiểu không phải dict".into());
                    return "null".into();
                };
                let fk = self.fmt_expr(&kt, "x");
                let key = v(self, if b == DictSlot { 2 } else { 1 });
                format!("d_ref({d}, {key}, (x) => {fk}, {})", self.loc)
            }
            DictGet | DictAt => {
                let (d, t) = self.operand_val(f, &args[0]);
                let Ty::Dict(kt, vt) = t else {
                    self.fail("nội bộ: dict builtin trên kiểu không phải dict".into());
                    return "null".into();
                };
                let key = v(self, 1);
                if b == DictGet {
                    let c = self.clone_expr(&vt, "x");
                    format!("d_get({d}, {key}, (x) => {c})")
                } else {
                    let fk = self.fmt_expr(&kt, "x");
                    let at = format!("d_at({d}, {key}, (x) => {fk}, {})", self.loc);
                    self.clone_expr(&vt, &at)
                }
            }
            IntAbs => {
                let (e, t) = self.operand_val(f, &args[0]);
                match t {
                    Ty::Int(k) => format!("{}.abs({e}, {})", int_name(k), self.loc),
                    _ => {
                        self.fail("nội bộ: abs trên kiểu không phải số nguyên".into());
                        e
                    }
                }
            }
            FloatSqrt | FloatAbs => {
                let (e, t) = self.operand_val(f, &args[0]);
                let n = if b == FloatSqrt { "sqrt" } else { "abs" };
                if t == Ty::Float(FloatTy::F32) && b == FloatSqrt {
                    format!("Math.fround(Math.{n}({e}))")
                } else {
                    format!("Math.{n}({e})")
                }
            }
            CharIsDigit => format!("is_digit({})", v(self, 0)),
            CharIsAlpha => format!("is_alpha({})", v(self, 0)),
            CharIsSpace => format!("is_space({})", v(self, 0)),
            ArrayToStr => format!("array_to_str({})", v(self, 0)),
            PtrIsNull | PtrRead | PtrWrite | PtrOffset | PtrToStr | ListAsPtr => {
                self.fail(format!(
                    "phép toán con trỏ C ({b:?}) không chạy được trên đích JavaScript"
                ));
                "null".into()
            }
            AsyncFn => String::new(),
            Await => {
                let loc = self.loc.clone();
                format!("bt_back(task, await bt_wait(task, {}, {loc}))", v(self, 0))
            }
            TaskGroup => {
                let loc = self.loc.clone();
                let group = format!("task_group({})", v(self, 0));
                format!("bt_back(task, await bt_wait(task, {group}, {loc}))")
            }
            GroupSpawn => format!("group_add({}, {})", v(self, 0), v(self, 1)),
            Sleep => format!("task_sleep({})", v(self, 0)),
            Cancelled if self.catches => "task_stopped(task)".to_string(),
            Cancelled => "ABORT".to_string(),
            TaskSpawn | TaskWait | TaskYield | GroupNew | GroupWait | GroupEnd | RunLoop => {
                self.fail(format!(
                    "nội bộ: {b:?} chỉ có sau `asynclower`, đích JavaScript không dùng"
                ));
                "null".into()
            }
            RcNew => format!("rc_new({})", v(self, 0)),
            RcGet => {
                let (c, t) = self.operand_val(f, &args[0]);
                let Ty::Rc(it, a) = t else {
                    self.fail("nội bộ: RcGet trên kiểu không phải Rc".into());
                    return "null".into();
                };
                let cl = self.clone_expr(&it, "x");
                format!("rc_get({c}, (x) => {cl}, {}, {})", a, self.loc)
            }
            RcSet => {
                let (c, t) = self.operand_val(f, &args[0]);
                let a = matches!(t, Ty::Rc(_, true));
                format!("rc_set({c}, {}, {a}, {})", v(self, 1), self.loc)
            }
            RcReplace => {
                let (c, t) = self.operand_val(f, &args[0]);
                let a = matches!(t, Ty::Rc(_, true));
                format!("rc_replace({c}, {}, {a}, {})", v(self, 1), self.loc)
            }
            RcBegin => {
                let (c, t) = self.operand_val(f, &args[0]);
                let a = matches!(t, Ty::Rc(_, true));
                format!("rc_begin({c}, {a}, {})", self.loc)
            }
            RcEnd => format!("rc_end({})", v(self, 0)),
            RcPtrEq => format!("({} === {})", v(self, 0), v(self, 1)),
            RcDowngrade | RcUpgrade => {
                self.fail(WEAK_JS.into());
                "null".into()
            }
            JobStart | JobCount | ThreadScope | ScopeSpawn | JoinWait | ChannelNew
            | ChannelSend | ChannelRecv | ChannelNext | ChannelTryRecv => {
                self.fail(format!(
                    "thread/kênh ({b:?}) không chạy được trên đích JavaScript"
                ));
                "null".into()
            }
        }
    }
}
