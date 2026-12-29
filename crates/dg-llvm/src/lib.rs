//! LLVM IR release backend (DESIGN.md "Backend LLVM IR").
//!
//! `compile` lowers the user function bodies of an (optimized, async-lowered) IR program to
//! textual LLVM IR; zig's LLVM (`zig cc -c -O3 x.ll`) turns it into an object. Everything else
//! (runtime, per-type helpers, builtins, formatting, panics) lives in the C *helper unit*
//! (`dg_cgen::emit_helper_unit_release`) and is reached through the same `dg_w_*` wrappers as
//! the Cranelift backend (`dg-cgen/src/clif.rs`). Same calling convention between user functions,
//! same C layouts (`Layouts`, verified by `_Static_assert`s in the helper unit), same checks and
//! panic wrappers; anything outside the subset (`dg_clif::supported`) returns
//! `Err("chưa hỗ trợ: …")` and the CLI falls back to the C backend.
//!
//! Every local lives in an entry-block `alloca` (byte arrays for aggregates); LLVM's mem2reg /
//! SROA turn the scalar ones into registers. No debug backtrace calls (release build).
#![forbid(unsafe_code)]

mod debug;
pub mod split;

pub use debug::DebugFormat;
use debug::{DebugInfo, FuncDebug};
use dg_cgen::{consumed_temps, CleanupFrame, Layouts, Registration, Wrap, WrapOp, FRAME_SIZE};
use dg_ir::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;

pub struct Compiled {
    /// Textual LLVM IR module.
    pub ir: String,
    /// Wrappers the helper unit must define: pass to `dg_cgen::emit_helper_unit_release`.
    pub wraps: Vec<Wrap>,
}

type R<T> = Result<T, String>;

fn unsupported(what: impl std::fmt::Display) -> String {
    format!("chưa hỗ trợ: {what}")
}

/// LLVM type of an IR type kept in a register (`None` = lives in memory, passed by pointer).
fn lt(t: &Ty) -> Option<&'static str> {
    Some(match t {
        Ty::Bool => "i8",
        Ty::Char => "i32",
        Ty::Int(k) => int_lt(k.bits()),
        Ty::Float(FloatTy::F32) => "float",
        Ty::Float(FloatTy::F64) => "double",
        Ty::Ref(_)
        | Ty::Ptr(_)
        | Ty::CFn(..)
        | Ty::Scope
        | Ty::JoinHandle(_)
        | Ty::Sender(_)
        | Ty::Receiver(_)
        | Ty::Rc(..)
        | Ty::Weak(_)
        | Ty::Clo(..) => "ptr",
        _ => return None,
    })
}

fn int_lt(bits: u32) -> &'static str {
    match bits {
        8 => "i8",
        16 => "i16",
        32 => "i32",
        _ => "i64",
    }
}

fn natural_align(ty: &str) -> u32 {
    match ty {
        "i8" => 1,
        "i16" => 2,
        "i32" | "float" => 4,
        _ => 8,
    }
}

/// Integer literal of `bits` width (sign-extended decimal: LLVM accepts it for every width).
fn ilit(v: i128, bits: u32) -> String {
    let s = 128 - bits;
    ((v << s) >> s).to_string()
}

fn flit(v: f64, f: FloatTy) -> String {
    // float constants are written as the double that has the same value
    let v = if f == FloatTy::F32 {
        v as f32 as f64
    } else {
        v
    };
    format!("0x{:016X}", v.to_bits())
}

fn zero_lit(ty: &str) -> &'static str {
    match ty {
        "ptr" => "null",
        "float" | "double" => "0.0",
        _ => "0",
    }
}

fn peel(t: &Ty) -> &Ty {
    match t {
        Ty::Ref(i) => peel(i),
        t => t,
    }
}

fn is_unit(t: &Ty) -> bool {
    matches!(t, Ty::Unit | Ty::Never)
}

#[derive(Clone)]
enum V {
    /// Register value: operand text, LLVM type.
    S(String, &'static str),
    /// Address of the value's bytes.
    M(String),
}

#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub triple: &'static str,
    pub callers_widen_integers_below: u32,
    pub debug_format: DebugFormat,
}

struct Cg<'a> {
    p: &'a Program,
    target: Target,
    lay: Layouts<'a>,
    /// `declare` lines by symbol.
    decls: BTreeMap<String, String>,
    /// Data blobs (byte strings) by content.
    blobs: HashMap<Vec<u8>, usize>,
    locations: HashMap<String, usize>,
    /// `dg_str` constants by text.
    strs: HashMap<String, usize>,
    globals: String,
    wraps: BTreeMap<String, Wrap>,
    stubs: BTreeSet<FuncId>,
    cbs: Vec<bool>,
    cleanup: HashMap<FuncId, CleanupFrame>,
    /// Attach `!tbaa` tags (off when the program has C unions: they read one memory as several types).
    tbaa: bool,
    debug: Option<DebugInfo>,
}

/// TBAA type names; a tag is `!{ty, ty, 0}`. Scalars are tagged by LLVM type, list/str headers
/// by their own names so an element store never aliases a header load (hoists `data`/`len`).
const TBAA: [&str; 9] = [
    "i8", "i16", "i32", "i64", "float", "double", "ptr", "hdrlen", "hdrptr",
];

fn tbaa_module() -> String {
    let mut o = String::from("!0 = !{!\"dg\"}\n");
    for (i, n) in TBAA.iter().enumerate() {
        let _ = writeln!(o, "!{} = !{{!\"{n}\", !0}}", i + 1);
    }
    for i in 0..TBAA.len() {
        let _ = writeln!(o, "!{} = !{{!{}, !{}, i64 0}}", i + 10, i + 1, i + 1);
    }
    o
}

fn escaped(bytes: &[u8]) -> String {
    let mut lit = String::new();
    for b in bytes {
        let _ = write!(lit, "\\{b:02X}");
    }
    lit
}

impl Cg<'_> {
    fn fname(&self, f: FuncId) -> String {
        if self.cbs[f] {
            format!("dg_clifcb{f}")
        } else {
            format!("dg_u{f}")
        }
    }

    fn blob(&mut self, mut bytes: Vec<u8>) -> String {
        // empty literals keep one byte so the address is valid
        if bytes.is_empty() {
            bytes.push(0);
        }
        let n = self.blobs.len();
        let id = *self.blobs.entry(bytes.clone()).or_insert(n);
        if id == n {
            let _ = writeln!(
                self.globals,
                "@dg_s{id} = private unnamed_addr constant [{} x i8] c\"{}\", align 1",
                bytes.len(),
                escaped(&bytes)
            );
        }
        format!("@dg_s{id}")
    }

    fn location(&mut self, at: &str) -> String {
        let n = self.locations.len();
        let id = *self.locations.entry(at.to_string()).or_insert(n);
        if id == n {
            let _ = writeln!(
                self.globals,
                "@{}{id} = private unnamed_addr constant [{} x i8] c\"{}\\00\", align 1",
                split::LOCATION_PREFIX,
                at.len() + 1,
                escaped(at.as_bytes())
            );
        }
        format!("@{}{id}", split::LOCATION_PREFIX)
    }

    /// Address of a static `dg_str {ptr, len, rc = 0}`.
    fn str_const(&mut self, s: &str) -> String {
        let n = self.strs.len();
        let id = *self.strs.entry(s.to_string()).or_insert(n);
        if id == n {
            let data = self.blob(s.as_bytes().to_vec());
            let _ = writeln!(
                self.globals,
                "@dg_k{id} = private unnamed_addr constant {{ ptr, i64, i64 }} {{ ptr {data}, i64 {}, i64 0 }}, align 8",
                s.len()
            );
        }
        format!("@dg_k{id}")
    }

    fn declare(&mut self, name: &str, ret: &str, params: &[&str]) {
        if self.decls.contains_key(name) {
            return;
        }
        let attrs = if name.starts_with("dg_w_panic") {
            " noreturn cold nounwind"
        } else {
            ""
        };
        self.decls.insert(
            name.to_string(),
            format!("declare {ret} @{name}({}){attrs}", params.join(", ")),
        );
    }

    fn adapter_debug(&mut self, target: FuncId, symbol: &str) -> (String, String) {
        self.debug
            .as_mut()
            .and_then(|d| d.adapter(&self.p.funcs[target], symbol))
            .map_or_else(Default::default, |at| (at.definition(), at.attachment()))
    }

    fn agg_ret(&self, f: &Func) -> bool {
        lt(&f.ret).is_none() && !is_unit(&f.ret)
    }

    fn widening(&self, fid: FuncId, t: &Ty) -> &'static str {
        let (bits, signed) = match t {
            Ty::Bool => (8, false),
            Ty::Char => (32, false),
            Ty::Int(k) => (k.bits(), k.signed()),
            _ => return "",
        };
        if !self.cbs[fid] || bits >= self.target.callers_widen_integers_below {
            ""
        } else if signed || bits == 32 {
            " signext"
        } else {
            " zeroext"
        }
    }

    /// `(llvm ret type, [(type, name)])` of a user function in the shared own convention.
    fn user_sig(&self, fid: FuncId) -> (String, Vec<(String, String)>) {
        let f = &self.p.funcs[fid];
        let mut ps = vec![];
        if self.agg_ret(f) {
            ps.push(("ptr".to_string(), "%ret".to_string()));
        }
        if !f.captures.is_empty() {
            ps.push(("ptr".to_string(), "%env".to_string()));
        }
        for (n, &l) in f.params.iter().enumerate() {
            let t = &f.locals[l].ty;
            let ty = format!("{}{}", lt(t).unwrap_or("ptr"), self.widening(fid, t));
            ps.push((ty, format!("%p{n}")));
        }
        (self.user_ret(fid), ps)
    }

    fn user_ret(&self, fid: FuncId) -> String {
        let t = &self.p.funcs[fid].ret;
        format!("{} {}", self.widening(fid, t), lt(t).unwrap_or("void"))
            .trim_start()
            .to_string()
    }

    fn pod(&self, t: &Ty) -> bool {
        t.is_copy()
            || matches!(t, Ty::JoinHandle(_))
            || matches!(t, Ty::Adt(id) if self.p.types[*id].c_name.is_some())
    }
}

/// Byte offsets inside the runtime's `dg_clo` (checked by `_Static_assert`s in the helper unit).
const CLO_CODE: u32 = 8;
const CLO_ENV: u32 = 24;
const CLO_ENVN: u32 = 32;

struct LateFrame {
    owned: Vec<LocalId>,
    entry: String,
    which: String,
    panics: Vec<PanicCall>,
}

struct PanicCall {
    label: String,
    name: String,
    args: Vec<(String, String)>,
    at: Option<FuncDebug>,
}

struct Fx<'a, 'b> {
    cg: &'b mut Cg<'a>,
    f: &'a Func,
    out: String,
    allocas: String,
    n: usize,
    slots: Vec<String>,
    frame: Option<String>,
    late: Option<LateFrame>,
    temps: HashSet<LocalId>,
    ret_ptr: Option<String>,
    loops: Vec<(String, String)>,
    /// The current block already ends in a terminator.
    term: bool,
    /// Source location of the straight-line run being lowered (compile-time `SetLoc` marker).
    loc: Option<String>,
    at: Option<FuncDebug>,
}

impl Fx<'_, '_> {
    // ------------------------------------------------------------ text helpers

    fn fresh(&mut self) -> String {
        self.n += 1;
        format!("%v{}", self.n)
    }
    fn label(&mut self) -> String {
        self.n += 1;
        format!("L{}", self.n)
    }
    fn op(&mut self, s: impl AsRef<str>) {
        self.out.push_str("  ");
        self.out.push_str(s.as_ref());
        if let Some(at) = &self.at {
            self.out.push_str(&at.attachment());
        }
        self.out.push('\n');
    }
    fn debug_value_unknown(&mut self, local: LocalId, scalar: &str) {
        if let Some(record) = self
            .at
            .as_ref()
            .and_then(|at| at.value_unknown(local, scalar))
        {
            let _ = writeln!(self.out, "  {record}");
        }
    }
    fn val(&mut self, rhs: impl AsRef<str>) -> String {
        let v = self.fresh();
        self.op(format!("{v} = {}", rhs.as_ref()));
        v
    }
    fn start(&mut self, l: &str) {
        let _ = writeln!(self.out, "{l}:");
        self.term = false;
    }
    fn br(&mut self, l: &str) {
        self.op(format!("br label %{l}"));
        self.term = true;
    }

    // ------------------------------------------------------------ memory helpers

    fn tmp(&mut self, size: u32, align: u32) -> String {
        self.n += 1;
        let a = format!("%a{}", self.n);
        let _ = writeln!(
            self.allocas,
            "  {a} = alloca [{} x i8], align {}",
            size.max(1),
            align.max(1)
        );
        a
    }
    fn tmp_for(&mut self, t: &Ty) -> String {
        let (s, a) = self.cg.lay.size_align(t);
        self.tmp(s, a)
    }
    fn gep(&mut self, a: &str, off: u32) -> String {
        if off == 0 {
            a.to_string()
        } else {
            self.val(format!("getelementptr inbounds i8, ptr {a}, i64 {off}"))
        }
    }
    fn tag(&self, name: &str) -> String {
        match (self.cg.tbaa, TBAA.iter().position(|n| *n == name)) {
            (true, Some(i)) => format!(", !tbaa !{}", i + 10),
            _ => String::new(),
        }
    }
    fn load_at(&mut self, ty: &str, a: &str, off: u32) -> String {
        self.load_tag(ty, a, off, ty)
    }
    fn load_tag(&mut self, ty: &str, a: &str, off: u32, tag: &str) -> String {
        let p = self.gep(a, off);
        let t = self.tag(tag);
        self.val(format!(
            "load {ty}, ptr {p}, align {}{t}",
            natural_align(ty)
        ))
    }
    fn store_at(&mut self, ty: &str, v: &str, a: &str, off: u32) {
        self.store_tag(ty, v, a, off, ty);
    }
    fn store_tag(&mut self, ty: &str, v: &str, a: &str, off: u32, tag: &str) {
        let p = self.gep(a, off);
        let t = self.tag(tag);
        self.op(format!(
            "store {ty} {v}, ptr {p}, align {}{t}",
            natural_align(ty)
        ));
    }
    fn copy_ty(&mut self, dst: &str, src: &str, t: &Ty) {
        let (s, a) = self.cg.lay.size_align(t);
        if s > 0 {
            self.cg.declare(
                "llvm.memcpy.p0.p0.i64",
                "void",
                &["ptr", "ptr", "i64", "i1"],
            );
            self.op(format!(
                "call void @llvm.memcpy.p0.p0.i64(ptr align {a} {dst}, ptr align {a} {src}, i64 {s}, i1 false)"
            ));
        }
    }
    fn zero_bytes(&mut self, dst: &str, size: u32, align: u32) {
        if size > 0 {
            self.cg
                .declare("llvm.memset.p0.i64", "void", &["ptr", "i8", "i64", "i1"]);
            self.op(format!(
                "call void @llvm.memset.p0.i64(ptr align {align} {dst}, i8 0, i64 {size}, i1 false)"
            ));
        }
    }
    fn zero_ty(&mut self, dst: &str, t: &Ty) {
        let (s, a) = self.cg.lay.size_align(t);
        self.zero_bytes(dst, s, a);
    }

    /// `call` of a runtime/helper symbol with typed args; returns the result register.
    fn call(&mut self, name: &str, args: &[(&str, String)], ret: Option<&str>) -> Option<String> {
        let tys: Vec<&str> = args.iter().map(|a| a.0).collect();
        self.cg.declare(name, ret.unwrap_or("void"), &tys);
        let a: Vec<String> = args.iter().map(|(t, v)| format!("{t} {v}")).collect();
        let a = a.join(", ");
        match ret {
            Some(r) => Some(self.val(format!("call {r} @{name}({a})"))),
            None => {
                self.op(format!("call void @{name}({a})"));
                None
            }
        }
    }

    fn task_site(&mut self, ret: &Ty) {
        if matches!(ret, Ty::Receiver(_)) {
            let at = self.loc_ptr();
            self.call("dg_w_task_site", &[("ptr", at)], None);
        }
    }

    fn enter_cleanup_frame(&mut self, slots: &[LocalId]) {
        let addresses: Vec<String> = slots.iter().map(|&l| self.slots[l].clone()).collect();
        let frame = self.link_frame(slots, &addresses);
        self.frame = Some(frame);
    }
    fn link_frame_of_copies(&mut self, slots: &[LocalId]) {
        let mut copies = vec![];
        for &l in slots {
            let ty = self.f.locals[l].ty.clone();
            let copy = self.tmp_for(&ty);
            let slot = self.slots[l].clone();
            self.copy_ty(&copy, &slot, &ty);
            copies.push(copy);
        }
        self.link_frame(slots, &copies);
    }
    fn link_frame_before_panic(&mut self, rv: &Rvalue) {
        let panics = matches!(rv, Rvalue::Builtin(Builtin::Panic, ..));
        if let Some(owned) = self
            .late
            .as_ref()
            .filter(|_| panics)
            .map(|l| l.owned.clone())
        {
            self.link_frame_of_copies(&owned);
        }
    }
    fn finish_late_panics(&mut self) {
        let Some(late) = self.late.take().filter(|l| !l.panics.is_empty()) else {
            return;
        };
        self.start(&late.entry);
        self.link_frame_of_copies(&late.owned);
        let which = self.load_at("i32", &late.which, 0);
        let cases: Vec<String> = late
            .panics
            .iter()
            .enumerate()
            .skip(1)
            .map(|(n, p)| format!("i32 {n}, label %{}", p.label))
            .collect();
        let first = &late.panics[0].label;
        self.op(format!(
            "switch i32 {which}, label %{first} [ {} ]",
            cases.join(" ")
        ));
        for p in late.panics {
            self.start(&p.label);
            self.at = p.at;
            let args: Vec<(&str, String)> = p
                .args
                .iter()
                .map(|(ty, at)| match at.starts_with("%a") {
                    true => (ty.as_str(), self.load_at(ty, at, 0)),
                    false => (ty.as_str(), at.clone()),
                })
                .collect();
            self.call(&p.name, &args, None);
            self.op("unreachable");
        }
    }
    fn link_frame(&mut self, slots: &[LocalId], addresses: &[String]) -> String {
        let pairs = self.tmp(16 * slots.len() as u32 + 8, 8);
        for (n, &l) in slots.iter().enumerate() {
            let w = Wrap {
                op: WrapOp::Drop,
                args: vec![Ty::Ref(Box::new(self.f.locals[l].ty.clone()))],
                ret: Ty::Unit,
            };
            let name = w.name();
            self.cg.wraps.insert(name.clone(), w);
            self.cg.declare(&name, "void", &["ptr"]);
            self.store_at("ptr", &format!("@{name}"), &pairs, 16 * n as u32);
            let slot = &addresses[n];
            self.store_at("ptr", slot, &pairs, 16 * n as u32 + 8);
        }
        self.store_at("ptr", "null", &pairs, 16 * slots.len() as u32);
        let frame = self.tmp(FRAME_SIZE, 8);
        self.call(
            "dg_w_fr_enter",
            &[("ptr", frame.clone()), ("ptr", pairs)],
            None,
        );
        frame
    }
    fn leave_cleanup_frame(&mut self) {
        if let Some(frame) = self.frame.clone() {
            self.call("dg_w_fr_leave", &[("ptr", frame)], None);
        }
    }
    fn rvalue_consuming_temps(&mut self, rv: &Rvalue) -> R<(Option<V>, Ty)> {
        self.link_frame_before_panic(rv);
        let mut registered = vec![];
        for l in consumed_temps(rv, &self.temps) {
            let t = self.f.locals[l].ty.clone();
            let moved = self.tmp_for(&t);
            let slot = std::mem::replace(&mut self.slots[l], moved.clone());
            self.copy_ty(&moved, &slot, &t);
            self.zero_ty(&slot, &t);
            registered.push((l, slot));
        }
        let r = self.rvalue(rv);
        for (l, slot) in registered {
            self.slots[l] = slot;
        }
        r
    }

    /// Inline check: when `flag` (an `i1`) is set, call the (noreturn) panic wrapper from a cold block.
    fn panic_if(&mut self, flag: &str, name: &str, args: &[(&str, String)]) {
        let (bad, ok) = (self.label(), self.label());
        self.op(format!("br i1 {flag}, label %{bad}, label %{ok}"));
        self.start(&bad);
        let mut args = args.to_vec();
        args.push(("ptr", self.loc_ptr()));
        if let Some((entry, which, n)) = self
            .late
            .as_ref()
            .map(|l| (l.entry.clone(), l.which.clone(), l.panics.len()))
        {
            let mut kept = vec![];
            for (ty, v) in args {
                if v.starts_with('%') {
                    let place = self.tmp(8, 8);
                    self.store_at(ty, &v, &place, 0);
                    kept.push((ty.to_string(), place));
                } else {
                    kept.push((ty.to_string(), v));
                }
            }
            self.store_at("i32", &n.to_string(), &which, 0);
            self.op(format!("br label %{entry}"));
            let call = PanicCall {
                label: self.label(),
                name: name.into(),
                args: kept,
                at: self.at.clone(),
            };
            self.late.as_mut().expect("late frame").panics.push(call);
        } else {
            self.call(name, &args, None);
            self.op("unreachable");
        }
        self.start(&ok);
    }

    fn loc_ptr(&mut self) -> String {
        match self.loc.clone() {
            Some(l) => self.cg.location(&l),
            None => "null".into(),
        }
    }

    fn checked(&mut self, op: BinOp, k: IntTy, x: &str, y: &str) -> String {
        let ty = int_lt(k.bits());
        let name = match (op, k.signed()) {
            (BinOp::Add, true) => "sadd",
            (BinOp::Add, false) => "uadd",
            (BinOp::Sub, true) => "ssub",
            (BinOp::Sub, false) => "usub",
            (BinOp::Mul, true) => "smul",
            (_, false) => "umul",
            (_, true) => unreachable!("checked() is for Add/Sub/Mul"),
        };
        let intr = format!("llvm.{name}.with.overflow.{ty}");
        self.cg
            .decls
            .entry(intr.clone())
            .or_insert(format!("declare {{ {ty}, i1 }} @{intr}({ty}, {ty})"));
        let r = self.val(format!("call {{ {ty}, i1 }} @{intr}({ty} {x}, {ty} {y})"));
        let v = self.val(format!("extractvalue {{ {ty}, i1 }} {r}, 0"));
        let f = self.val(format!("extractvalue {{ {ty}, i1 }} {r}, 1"));
        self.panic_if(&f, "dg_w_panic_overflow", &[]);
        v
    }

    /// `/` and `%` with the C helpers' checks: zero first, then `MIN / -1`.
    fn divmod(&mut self, op: BinOp, k: IntTy, x: &str, y: &str) -> String {
        let ty = int_lt(k.bits());
        let z = self.val(format!("icmp eq {ty} {y}, 0"));
        self.panic_if(&z, "dg_w_panic_div0", &[]);
        let div = op == BinOp::Div;
        if !k.signed() {
            return self.val(format!(
                "{} {ty} {x}, {y}",
                if div { "udiv" } else { "urem" }
            ));
        }
        let min = ilit(i64::MIN as i128 >> (64 - k.bits()), k.bits());
        let a = self.val(format!("icmp eq {ty} {x}, {min}"));
        let b = self.val(format!("icmp eq {ty} {y}, -1"));
        let both = self.val(format!("and i1 {a}, {b}"));
        self.panic_if(&both, "dg_w_panic_overflow", &[]);
        self.val(format!(
            "{} {ty} {x}, {y}",
            if div { "sdiv" } else { "srem" }
        ))
    }

    /// `<<` / `>>`: the amount must be in `0..bits` (a negative one is a huge unsigned number).
    fn shift(&mut self, op: BinOp, k: IntTy, x: &str, y: &str) -> String {
        let ty = int_lt(k.bits());
        let bad = self.val(format!("icmp uge {ty} {y}, {}", k.bits()));
        self.panic_if(&bad, "dg_w_panic_overflow", &[]);
        let i = match (op, k.signed()) {
            (BinOp::Shl, _) => "shl",
            (_, true) => "ashr",
            (_, false) => "lshr",
        };
        self.val(format!("{i} {ty} {x}, {y}"))
    }

    /// Widen an integer register to i64 by the signedness of its source type.
    fn ext64(&mut self, v: &str, k: IntTy) -> String {
        if k.bits() == 64 {
            return v.to_string();
        }
        let ty = int_lt(k.bits());
        let i = if k.signed() { "sext" } else { "zext" };
        self.val(format!("{i} {ty} {v} to i64"))
    }

    fn trunc(&mut self, v: &str, to: IntTy) -> String {
        if to.bits() == 64 {
            return v.to_string();
        }
        self.val(format!("trunc i64 {v} to {}", int_lt(to.bits())))
    }

    /// Checked numeric cast with the C helpers' ranges; `None` = not one of those (use the wrapper).
    fn checked_cast(&mut self, v: &str, from: &Ty, to: &Ty) -> Option<String> {
        let src_int = match from {
            Ty::Int(k) => Some(*k),
            Ty::Char => Some(IntTy::U32),
            Ty::Bool => Some(IntTy::U8),
            _ => None,
        };
        match (from, to) {
            (_, Ty::Int(d)) if src_int.is_some() => {
                let k = src_int.expect("checked");
                let v = self.ext64(v, k);
                let b = d.bits();
                let (lo, hi): (i128, i128) = if d.signed() {
                    (-(1 << (b - 1)), (1 << (b - 1)) - 1)
                } else {
                    (0, (1 << b) - 1)
                };
                let mut bad: Option<String> = None;
                let mut or = |s: &mut Self, c: String| {
                    bad = Some(match bad.take() {
                        Some(p) => s.val(format!("or i1 {p}, {c}")),
                        None => c,
                    });
                };
                if k.signed() {
                    if lo > i64::MIN as i128 {
                        let c = self.val(format!("icmp slt i64 {v}, {}", lo as i64));
                        or(self, c);
                    }
                    if hi < i64::MAX as i128 {
                        let c = self.val(format!("icmp sgt i64 {v}, {}", hi as i64));
                        or(self, c);
                    }
                } else if hi < u64::MAX as i128 {
                    let c = self.val(format!("icmp ugt i64 {v}, {}", hi as i64));
                    or(self, c);
                }
                if let Some(bad) = bad {
                    self.panic_if(&bad, "dg_w_panic_cast", &[]);
                }
                Some(self.trunc(&v, *d))
            }
            (Ty::Int(k), Ty::Char) => {
                let v = self.ext64(v, *k);
                let a = self.val(format!("icmp ugt i64 {v}, 1114111"));
                let off = self.val(format!("add i64 {v}, -55296"));
                let s = self.val(format!("icmp ult i64 {off}, 2048"));
                let bad = self.val(format!("or i1 {a}, {s}"));
                self.panic_if(&bad, "dg_w_panic_cast", &[]);
                Some(self.val(format!("trunc i64 {v} to i32")))
            }
            (Ty::Float(f), Ty::Int(d)) => {
                let v = if *f == FloatTy::F32 {
                    self.val(format!("fpext float {v} to double"))
                } else {
                    v.to_string()
                };
                let b = d.bits() as i32;
                let hi = if d.signed() {
                    2f64.powi(b - 1)
                } else {
                    2f64.powi(b)
                };
                let lt_hi = self.val(format!("fcmp olt double {v}, {}", flit(hi, FloatTy::F64)));
                let ok = if d.signed() {
                    let (lo, lo1) = (-hi, -hi - 1.0);
                    let ge = self.val(format!("fcmp oge double {v}, {}", flit(lo, FloatTy::F64)));
                    let gt = self.val(format!("fcmp ogt double {v}, {}", flit(lo1, FloatTy::F64)));
                    let any = self.val(format!("or i1 {ge}, {gt}"));
                    self.val(format!("and i1 {lt_hi}, {any}"))
                } else {
                    let gt = self.val(format!("fcmp ogt double {v}, {}", flit(-1.0, FloatTy::F64)));
                    self.val(format!("and i1 {lt_hi}, {gt}"))
                };
                let bad = self.val(format!("xor i1 {ok}, true"));
                self.panic_if(&bad, "dg_w_panic_cast", &[]);
                let intr = if d.signed() {
                    "llvm.fptosi.sat.i64.f64"
                } else {
                    "llvm.fptoui.sat.i64.f64"
                };
                self.cg.declare(intr, "i64", &["double"]);
                let r = self.val(format!("call i64 @{intr}(double {v})"));
                Some(self.trunc(&r, *d))
            }
            _ => None,
        }
    }

    // ------------------------------------------------------------ values

    fn load(&mut self, t: &Ty, addr: &str) -> V {
        match lt(t) {
            Some(ct) => V::S(self.load_at(ct, addr, 0), ct),
            None => V::M(addr.to_string()),
        }
    }
    fn store(&mut self, t: &Ty, addr: &str, v: &V) {
        match v {
            V::S(x, ty) => self.store_at(ty, x, addr, 0),
            V::M(src) => self.copy_ty(addr, src, t),
        }
    }
    /// Address holding the value (spills scalars).
    fn spill(&mut self, v: &V, t: &Ty) -> String {
        match v {
            V::M(a) => a.clone(),
            V::S(x, ty) => {
                let a = self.tmp_for(t);
                self.store_at(ty, x, &a, 0);
                a
            }
        }
    }
    fn sc(v: &V) -> (String, &'static str) {
        match v {
            V::S(x, t) => (x.clone(), t),
            V::M(_) => unreachable!("scalar expected"),
        }
    }
    fn deref_all(&mut self, mut v: V, mut t: Ty) -> (V, Ty) {
        while let Ty::Ref(i) = t {
            let (p, _) = Self::sc(&v);
            v = self.load(&i, &p);
            t = *i;
        }
        (v, t)
    }
    fn peel_addr(&mut self, mut a: String, mut t: Ty) -> (String, Ty) {
        while let Ty::Ref(i) = t {
            a = self.load_at("ptr", &a, 0);
            t = *i;
        }
        (a, t)
    }

    fn place_ty(&self, p: &Place) -> Ty {
        let prog = self.cg.p;
        match p {
            Place::Local(l) => self.f.locals[*l].ty.clone(),
            Place::Deref(i) => match self.place_ty(i) {
                Ty::Ref(t) => *t,
                t => panic!("dg-llvm: Deref of {t:?}"),
            },
            Place::Field(i, n) => match peel(&self.place_ty(i)) {
                Ty::Adt(id) => match &prog.types[*id].kind {
                    TypeDefKind::Struct { fields, .. } => fields[*n].1.clone(),
                    _ => panic!("dg-llvm: Field on enum"),
                },
                t => panic!("dg-llvm: Field on {t:?}"),
            },
            Place::VariantField(i, v, n) => match peel(&self.place_ty(i)) {
                Ty::Adt(id) => match &prog.types[*id].kind {
                    TypeDefKind::Enum { variants } => variants[*v].1[*n].clone(),
                    _ => panic!("dg-llvm: VariantField on struct"),
                },
                t => panic!("dg-llvm: VariantField on {t:?}"),
            },
            Place::Index(i, _) | Place::IndexU(i, _) => match peel(&self.place_ty(i)) {
                Ty::List(e) | Ty::Array(e, _) => (**e).clone(),
                t => panic!("dg-llvm: Index on {t:?}"),
            },
        }
    }

    fn place_addr(&mut self, p: &Place) -> R<(String, Ty)> {
        match p {
            Place::Local(l) => Ok((self.slots[*l].clone(), self.f.locals[*l].ty.clone())),
            Place::Deref(i) => {
                let (a, t) = self.place_addr(i)?;
                let Ty::Ref(inner) = t else { unreachable!() };
                Ok((self.load_at("ptr", &a, 0), *inner))
            }
            Place::Field(i, n) => {
                let (a, t) = self.place_addr(i)?;
                let (a, t) = self.peel_addr(a, t);
                let Ty::Adt(id) = t else { unreachable!() };
                let off = self.cg.lay.adt(id).fields[*n];
                let ft = self.place_ty(p);
                Ok((self.gep(&a, off), ft))
            }
            Place::VariantField(i, v, n) => {
                let (a, t) = self.place_addr(i)?;
                let (a, t) = self.peel_addr(a, t);
                let Ty::Adt(id) = t else { unreachable!() };
                let off = self.cg.lay.adt(id).variants[*v][*n];
                let ft = self.place_ty(p);
                Ok((self.gep(&a, off), ft))
            }
            Place::Index(i, idx) | Place::IndexU(i, idx) => {
                let (a, t) = self.place_addr(i)?;
                let (a, t) = self.peel_addr(a, t);
                let (iv, it) = self.operand(idx)?;
                let (iv, it) = self.deref_all(iv, it);
                let (mut ix, _) = Self::sc(&iv);
                if let Ty::Int(k) = it {
                    ix = self.ext64(&ix, k);
                }
                let et = self.place_ty(p);
                let (esz, _) = self.cg.lay.size_align(&et);
                let (len, base) = match t {
                    Ty::Array(_, n) => (n.to_string(), a),
                    _ => {
                        let len = self.load_tag("i64", &a, 8, "hdrlen");
                        (len, self.load_tag("ptr", &a, 0, "hdrptr"))
                    }
                };
                if matches!(p, Place::Index(..)) {
                    let c = self.val(format!("icmp uge i64 {ix}, {len}"));
                    self.panic_if(&c, "dg_w_panic_index", &[("i64", ix.clone()), ("i64", len)]);
                }
                let elem = match lt(&et) {
                    Some(t) => t.to_string(),
                    None => format!("[{esz} x i8]"),
                };
                Ok((
                    self.val(format!(
                        "getelementptr inbounds {elem}, ptr {base}, i64 {ix}"
                    )),
                    et,
                ))
            }
        }
    }

    fn konst(&mut self, c: &Const) -> (V, Ty) {
        match c {
            Const::Int(v, k) => (V::S(ilit(*v, k.bits()), int_lt(k.bits())), Ty::Int(*k)),
            Const::Float(v, f) => (
                V::S(
                    flit(*v, *f),
                    if *f == FloatTy::F32 {
                        "float"
                    } else {
                        "double"
                    },
                ),
                Ty::Float(*f),
            ),
            Const::Bool(b) => (V::S((*b as u8).to_string(), "i8"), Ty::Bool),
            Const::Char(c) => (V::S((*c as u32).to_string(), "i32"), Ty::Char),
            Const::Str(s) => (V::M(self.cg.str_const(s)), Ty::Str),
        }
    }

    fn operand(&mut self, op: &Operand) -> R<(V, Ty)> {
        match op {
            Operand::Copy(p) => {
                let (a, t) = self.place_addr(p)?;
                Ok((self.load(&t, &a), t))
            }
            Operand::Const(c) => Ok(self.konst(c)),
        }
    }
    fn operand_val(&mut self, op: &Operand) -> R<(V, Ty)> {
        let (v, t) = self.operand(op)?;
        Ok(self.deref_all(v, t))
    }

    // ------------------------------------------------------------ wrappers

    /// A `Ref` goes by value, anything else by pointer to a copy.
    fn abi_arg(&mut self, v: &V, t: &Ty) -> String {
        match (v, t) {
            (V::S(x, _), Ty::Ref(_)) => x.clone(),
            _ => self.spill(v, t),
        }
    }

    fn wrap_call(
        &mut self,
        op: WrapOp,
        args: &[(V, Ty)],
        ret: Ty,
        lead: &[String],
        trail: &[(&'static str, String)],
    ) -> R<Option<V>> {
        let w = Wrap {
            op,
            args: args.iter().map(|(_, t)| t.clone()).collect(),
            ret: ret.clone(),
        };
        let name = w.name();
        self.cg.wraps.insert(name.clone(), w);
        let mut av: Vec<(&str, String)> = vec![];
        let out = if !is_unit(&ret) {
            let o = self.tmp_for(&ret);
            av.push(("ptr", o.clone()));
            Some(o)
        } else {
            None
        };
        av.extend(lead.iter().map(|l| ("ptr", l.clone())));
        for (v, t) in args {
            let a = self.abi_arg(v, t);
            av.push(("ptr", a));
        }
        av.extend(trail.iter().cloned());
        if op.takes_location() {
            av.push(("ptr", self.loc_ptr()));
        }
        self.call(&name, &av, None);
        Ok(out.map(|o| self.load(&ret, &o)))
    }

    fn dict_lookup(&mut self, b: Builtin, args: &[Operand], ret: &Ty) -> R<(Option<V>, Ty)> {
        let args = [self.operand(&args[0])?, self.operand(&args[1])?];
        let int = Ty::Int(IntTy::I64);
        let found = self.wrap_call(
            WrapOp::Builtin(Builtin::DictFind),
            &args,
            int.clone(),
            &[],
            &[],
        )?;
        let (at, _) = Self::sc(found.as_ref().expect("dict position"));
        let missing = self.val(format!("icmp slt i64 {at}, 0"));
        let (bad, ok) = (self.label(), self.label());
        self.op(format!("br i1 {missing}, label %{bad}, label %{ok}"));
        self.start(&bad);
        if let Some(owned) = self.late.as_ref().map(|l| l.owned.clone()) {
            self.link_frame_of_copies(&owned);
        }
        self.wrap_call(WrapOp::Builtin(b), &args, ret.clone(), &[], &[])?;
        self.op("unreachable");
        self.start(&ok);
        let value = match (b, ret) {
            (Builtin::DictRef, Ty::Ref(value)) => (**value).clone(),
            _ => ret.clone(),
        };
        let [dict, _] = args;
        let slot = self.wrap_call(
            WrapOp::Builtin(Builtin::DictSlot),
            &[dict, (V::S(at, "i64"), int)],
            Ty::Ref(Box::new(value.clone())),
            &[],
            &[],
        )?;
        if b == Builtin::DictRef {
            return Ok((slot, ret.clone()));
        }
        let (address, _) = Self::sc(slot.as_ref().expect("dict slot"));
        if self.cg.pod(&value) {
            return Ok((Some(self.load(&value, &address)), value));
        }
        let copy = self.wrap_call(
            WrapOp::Clone,
            &[(V::M(address), value.clone())],
            value.clone(),
            &[],
            &[],
        )?;
        Ok((copy, value))
    }

    fn wrap_ops(&mut self, op: WrapOp, ops: &[&Operand], ret: Ty) -> R<Option<V>> {
        let mut args = vec![];
        for o in ops {
            args.push(self.operand(o)?);
        }
        self.wrap_call(op, &args, ret, &[], &[])
    }

    // ------------------------------------------------------------ rvalues

    fn rvalue(&mut self, rv: &Rvalue) -> R<(Option<V>, Ty)> {
        let prog = self.cg.p;
        match rv {
            Rvalue::Use(op) => {
                let (v, t) = self.operand(op)?;
                Ok((Some(v), t))
            }
            Rvalue::Ref(p) => {
                let (a, t) = self.place_addr(p)?;
                Ok((Some(V::S(a, "ptr")), Ty::Ref(Box::new(t))))
            }
            Rvalue::Bin(op, a, b) => self.bin(*op, a, b),
            Rvalue::Un(op, a) => {
                let (v, t) = self.operand_val(a)?;
                match (op, &t) {
                    (UnOp::Not, _) => {
                        let (x, _) = Self::sc(&v);
                        let r = self.val(format!("xor i8 {x}, 1"));
                        Ok((Some(V::S(r, "i8")), t))
                    }
                    (UnOp::Neg, Ty::Float(_)) => {
                        let (x, ty) = Self::sc(&v);
                        let r = self.val(format!("fneg {ty} {x}"));
                        Ok((Some(V::S(r, ty)), t))
                    }
                    (UnOp::Neg, Ty::Int(k)) => {
                        let (x, ty) = Self::sc(&v);
                        let r = self.checked(BinOp::Sub, *k, "0", &x);
                        Ok((Some(V::S(r, ty)), t))
                    }
                    (UnOp::Neg, _) => {
                        let r = self.wrap_call(
                            WrapOp::Un(UnOp::Neg),
                            &[(v, t.clone())],
                            t.clone(),
                            &[],
                            &[],
                        )?;
                        Ok((r, t))
                    }
                }
            }
            Rvalue::Cast(op, to) => {
                let (v, from) = self.operand_val(op)?;
                if from == *to || matches!((&from, to), (Ty::Ptr(_), Ty::Ptr(_))) {
                    return Ok((Some(v), to.clone()));
                }
                if let V::S(x, _) = &v {
                    if let Some(r) = self.checked_cast(x, &from, to) {
                        let ty = lt(to).expect("cast result is a scalar");
                        return Ok((Some(V::S(r, ty)), to.clone()));
                    }
                }
                let r = self.wrap_call(WrapOp::Cast, &[(v, from)], to.clone(), &[], &[])?;
                Ok((r, to.clone()))
            }
            Rvalue::Call(fid, args) => {
                let callee = &prog.funcs[*fid];
                if callee.extern_c.is_some() {
                    let ops: Vec<&Operand> = args.iter().collect();
                    let r = self.wrap_ops(WrapOp::Call(*fid), &ops, callee.ret.clone())?;
                    return Ok((r, callee.ret.clone()));
                }
                let mut av: Vec<(String, String)> = vec![];
                let out = if self.cg.agg_ret(callee) {
                    let o = self.tmp_for(&callee.ret);
                    av.push(("ptr".to_string(), o.clone()));
                    Some(o)
                } else {
                    None
                };
                for a in args {
                    let (v, t) = self.operand(a)?;
                    av.push(match v {
                        V::S(x, ty) => (format!("{ty}{}", self.cg.widening(*fid, &t)), x),
                        V::M(src) => {
                            let c = self.tmp_for(&t);
                            self.copy_ty(&c, &src, &t);
                            ("ptr".to_string(), c)
                        }
                    });
                }
                self.task_site(&callee.ret);
                let name = self.cg.fname(*fid);
                let a: Vec<String> = av.iter().map(|(t, v)| format!("{t} {v}")).collect();
                let a = a.join(", ");
                let r = if let Some(o) = out {
                    self.op(format!("call void @{name}({a})"));
                    Some(V::M(o))
                } else if let Some(rt) = lt(&callee.ret) {
                    let ret = self.cg.user_ret(*fid);
                    Some(V::S(self.val(format!("call {ret} @{name}({a})")), rt))
                } else {
                    self.op(format!("call void @{name}({a})"));
                    None
                };
                Ok((r, callee.ret.clone()))
            }
            Rvalue::Builtin(Builtin::ListPush, args, _) => {
                let a = vec![self.operand(&args[0])?, self.operand(&args[1])?];
                self.list_push(a)?;
                Ok((None, Ty::Unit))
            }
            Rvalue::Builtin(b @ (Builtin::ListLen | Builtin::StrLen), args, ret) => {
                // `len` sits at offset 8 of both `dg_list` and `dg_str`
                let (v, t) = self.operand_val(&args[0])?;
                let _ = (b, t);
                let V::M(a) = v else {
                    return Err(unsupported("len của giá trị không phải aggregate"));
                };
                let n = self.load_tag("i64", &a, 8, "hdrlen");
                Ok((Some(V::S(n, "i64")), ret.clone()))
            }
            Rvalue::Builtin(
                b @ (Builtin::FloatSqrt
                | Builtin::FloatAbs
                | Builtin::CharIsDigit
                | Builtin::PtrIsNull
                | Builtin::IntAbs),
                args,
                ret,
            ) => {
                let (v, t) = self.operand_val(&args[0])?;
                let (x, ty) = Self::sc(&v);
                let zext = |s: &mut Self, c: String| {
                    let r = s.val(format!("zext i1 {c} to i8"));
                    Ok((Some(V::S(r, "i8")), ret.clone()))
                };
                match (b, &t) {
                    (Builtin::FloatSqrt | Builtin::FloatAbs, Ty::Float(_)) => {
                        let name = if *b == Builtin::FloatSqrt {
                            "sqrt"
                        } else {
                            "fabs"
                        };
                        let intr =
                            format!("llvm.{name}.{}", if ty == "float" { "f32" } else { "f64" });
                        self.cg.declare(&intr, ty, &[ty]);
                        let r = self.val(format!("call {ty} @{intr}({ty} {x})"));
                        Ok((Some(V::S(r, ty)), t))
                    }
                    (Builtin::CharIsDigit, _) => {
                        let d = self.val(format!("sub i32 {x}, 48"));
                        let c = self.val(format!("icmp ult i32 {d}, 10"));
                        zext(self, c)
                    }
                    (Builtin::PtrIsNull, _) => {
                        let c = self.val(format!("icmp eq ptr {x}, null"));
                        zext(self, c)
                    }
                    (Builtin::IntAbs, Ty::Int(k)) if k.signed() => {
                        // only `MIN` overflows, and it is negative: the checked negation is enough
                        let r = self.checked(BinOp::Sub, *k, "0", &x);
                        let n = self.val(format!("icmp slt {ty} {x}, 0"));
                        let r = self.val(format!("select i1 {n}, {ty} {r}, {ty} {x}"));
                        Ok((Some(V::S(r, ty)), t))
                    }
                    (Builtin::IntAbs, Ty::Int(_)) => Ok((Some(V::S(x, ty)), t)),
                    _ => Err(unsupported(format!("builtin {b:?} trên {t:?}"))),
                }
            }
            Rvalue::Builtin(b @ (Builtin::DictRef | Builtin::DictAt), args, ret)
                if self.late.is_some() =>
            {
                self.dict_lookup(*b, args, ret)
            }
            Rvalue::Builtin(b, args, ret) => {
                let wop = match b {
                    Builtin::ThreadScope => WrapOp::ThreadScope,
                    Builtin::ScopeSpawn => WrapOp::ScopeSpawn,
                    Builtin::TaskSpawn => WrapOp::TaskSpawn,
                    Builtin::JobStart => WrapOp::JobStart,
                    b => WrapOp::Builtin(*b),
                };
                let ops: Vec<&Operand> = args.iter().collect();
                let r = self.wrap_ops(wop, &ops, ret.clone())?;
                Ok((r, ret.clone()))
            }
            Rvalue::Struct(id, ops) => {
                let t = Ty::Adt(*id);
                let a = self.tmp_for(&t);
                let lay = self.cg.lay.adt(*id);
                if prog.types[*id].c_name.is_some() {
                    self.zero_bytes(&a, lay.size, lay.align); // unlisted C fields and padding
                }
                for (n, op) in ops.iter().enumerate() {
                    let (v, ft) = self.operand(op)?;
                    let at = self.gep(&a, lay.fields[n]);
                    self.store(&ft, &at, &v);
                }
                Ok((Some(V::M(a)), t))
            }
            Rvalue::Variant(id, v, ops) => {
                let t = Ty::Adt(*id);
                let a = self.tmp_for(&t);
                let lay = self.cg.lay.adt(*id);
                self.zero_bytes(&a, lay.size, lay.align);
                self.store_at("i32", &v.to_string(), &a, 0);
                for (n, op) in ops.iter().enumerate() {
                    let (x, ft) = self.operand(op)?;
                    let at = self.gep(&a, lay.variants[*v as usize][n]);
                    self.store(&ft, &at, &x);
                }
                Ok((Some(V::M(a)), t))
            }
            Rvalue::List(elem, ops) => {
                let t = Ty::List(Box::new(elem.clone()));
                let a = self.tmp(24, 8);
                self.zero_bytes(&a, 24, 8);
                let lref = Ty::Ref(Box::new(t.clone()));
                for op in ops {
                    let x = self.operand(op)?;
                    self.list_push(vec![(V::S(a.clone(), "ptr"), lref.clone()), x])?;
                }
                Ok((Some(V::M(a)), t))
            }
            Rvalue::Dict(kt, vt, pairs) => {
                let t = Ty::Dict(Box::new(kt.clone()), Box::new(vt.clone()));
                let a = self.tmp(64, 8);
                self.zero_bytes(&a, 64, 8);
                let dref = Ty::Ref(Box::new(t.clone()));
                for (k, v) in pairs {
                    let (kx, vx) = (self.operand(k)?, self.operand(v)?);
                    self.wrap_call(
                        WrapOp::Builtin(Builtin::DictInsert),
                        &[(V::S(a.clone(), "ptr"), dref.clone()), kx, vx],
                        Ty::Unit,
                        &[],
                        &[],
                    )?;
                }
                Ok((Some(V::M(a)), t))
            }
            Rvalue::Array(elem, ops) => {
                let t = Ty::Array(Box::new(elem.clone()), ops.len() as u32);
                let a = self.tmp_for(&t);
                let (esz, _) = self.cg.lay.size_align(elem);
                for (n, op) in ops.iter().enumerate() {
                    let (v, et) = self.operand(op)?;
                    let at = self.gep(&a, n as u32 * esz);
                    self.store(&et, &at, &v);
                }
                Ok((Some(V::M(a)), t))
            }
            Rvalue::Clone(p) => {
                let (a, t) = self.place_addr(p)?;
                let (a, t) = self.peel_addr(a, t);
                if self.cg.pod(&t) {
                    let v = self.load(&t, &a);
                    return Ok((Some(v), t));
                }
                let r =
                    self.wrap_call(WrapOp::Clone, &[(V::M(a), t.clone())], t.clone(), &[], &[])?;
                Ok((r, t))
            }
            Rvalue::Tag(p) => {
                let (a, t) = self.place_addr(p)?;
                let (a, _) = self.peel_addr(a, t);
                Ok((
                    Some(V::S(self.load_at("i32", &a, 0), "i32")),
                    Ty::Int(IntTy::U32),
                ))
            }
            Rvalue::Format(parts) => self.format(parts),
            Rvalue::Zero(t) => {
                if let Some(ct) = lt(t) {
                    return Ok((Some(V::S(zero_lit(ct).into(), ct)), t.clone()));
                }
                let a = self.tmp_for(t);
                self.zero_ty(&a, t);
                Ok((Some(V::M(a)), t.clone()))
            }
            Rvalue::Closure(fid, caps) => {
                let callee = &prog.funcs[*fid];
                let env = if caps.is_empty() {
                    "null".to_string()
                } else {
                    self.tmp(8 * caps.len() as u32, 8)
                };
                for (n, c) in caps.iter().enumerate() {
                    let (v, _) = self.operand(c)?;
                    let (x, _) = Self::sc(&v);
                    self.store_at("ptr", &x, &env, 8 * n as u32);
                }
                self.cg.stubs.insert(*fid);
                let a = self.tmp(24, 8);
                self.store_at("ptr", &format!("@dg_cl{fid}"), &a, 0);
                self.store_at("ptr", &env, &a, 8);
                self.store_at("i64", &caps.len().to_string(), &a, 16);
                let ps = callee.params.iter().map(|&l| callee.locals[l].ty.clone());
                Ok((
                    Some(V::M(a)),
                    Ty::Fn(ps.collect(), Box::new(callee.ret.clone())),
                ))
            }
            Rvalue::CallFn(c, args) => {
                let (cv, ct) = self.operand_val(c)?;
                // `dg_fn {code, env, envn}` in memory; `dg_clo*` {rc, code, drop, env, envn}.
                let (ret, code, env) = match (ct, cv) {
                    (Ty::Fn(_, ret), V::M(fa)) => (
                        ret,
                        self.load_at("ptr", &fa, 0),
                        self.load_at("ptr", &fa, 8),
                    ),
                    (Ty::Clo(_, ret), V::S(c, _)) => (
                        ret,
                        self.load_at("ptr", &c, CLO_CODE),
                        self.load_at("ptr", &c, CLO_ENV),
                    ),
                    _ => return Err(unsupported("CallFn trên giá trị không phải closure")),
                };
                let argv = self.tmp(8 * args.len() as u32, 8);
                for (n, a) in args.iter().enumerate() {
                    let (v, t) = self.operand(a)?;
                    let p = match &v {
                        V::S(..) => self.spill(&v, &t),
                        V::M(src) => {
                            let c = self.tmp_for(&t);
                            self.copy_ty(&c, src, &t);
                            c
                        }
                    };
                    self.store_at("ptr", &p, &argv, 8 * n as u32);
                }
                let out = if is_unit(&ret) {
                    "null".to_string()
                } else {
                    self.tmp_for(&ret)
                };
                self.task_site(&ret);
                self.op(format!(
                    "call void {code}(ptr {env}, ptr {out}, ptr {argv})"
                ));
                let r = if is_unit(&ret) {
                    None
                } else {
                    Some(self.load(&ret, &out))
                };
                Ok((r, *ret))
            }
            Rvalue::CloView(c) => {
                let (cv, ct) = self.operand_val(c)?;
                let (V::S(c, _), Ty::Clo(ps, r)) = (cv, ct) else {
                    return Err(unsupported("CloView trên giá trị không phải Clo"));
                };
                let a = self.tmp(24, 8);
                for (src, dst, ty) in [
                    (CLO_CODE, 0, "ptr"),
                    (CLO_ENV, 8, "ptr"),
                    (CLO_ENVN, 16, "i64"),
                ] {
                    let v = self.load_at(ty, &c, src);
                    self.store_at(ty, &v, &a, dst);
                }
                Ok((Some(V::M(a)), Ty::Fn(ps, r)))
            }
            Rvalue::CloNew(fid, caps) => {
                let callee = &prog.funcs[*fid];
                self.cg.stubs.insert(*fid);
                let mut args = vec![];
                for c in caps {
                    args.push(self.operand(c)?);
                }
                let ps = callee.params.iter().map(|&l| callee.locals[l].ty.clone());
                let ct = Ty::Clo(ps.collect(), Box::new(callee.ret.clone()));
                let code = format!("@dg_cl{fid}");
                let r = self.wrap_call(WrapOp::CloNew(*fid), &args, ct.clone(), &[code], &[])?;
                Ok((r, ct))
            }
            Rvalue::CallCFn(c, args) => {
                let Ty::CFn(_, ret) = self.operand_val(c)?.1 else {
                    return Err(unsupported("CallCFn trên giá trị không phải cfn"));
                };
                let ops: Vec<&Operand> = std::iter::once(c).chain(args).collect();
                let r = self.wrap_ops(WrapOp::CallCFn, &ops, (*ret).clone())?;
                Ok((r, *ret))
            }
            Rvalue::CFnPtr(fid) => {
                let callee = &prog.funcs[*fid];
                let ps: Vec<Ty> = callee
                    .params
                    .iter()
                    .map(|&l| callee.locals[l].ty.clone())
                    .collect();
                let ct = Ty::CFn(ps, Box::new(callee.ret.clone()));
                let r = self.wrap_call(WrapOp::CFnPtr(*fid), &[], ct.clone(), &[], &[])?;
                Ok((r, ct))
            }
            #[allow(unreachable_patterns)]
            _ => Err(unsupported("phép IR mới")),
        }
    }

    /// `list.push(x)`: the C helper's fast path (`len < cap`) inline, growth through the wrapper.
    fn list_push(&mut self, args: Vec<(V, Ty)>) -> R<()> {
        let (lv, lty) = args[0].clone();
        let (lv, _) = self.deref_all(lv, lty);
        let V::M(a) = lv else {
            return Err(unsupported("push vào giá trị không phải list"));
        };
        let (x, et) = args[1].clone();
        let len = self.load_tag("i64", &a, 8, "hdrlen");
        let cap = self.load_tag("i64", &a, 16, "hdrlen");
        let full = self.val(format!("icmp uge i64 {len}, {cap}"));
        let (slow, fast, done) = (self.label(), self.label(), self.label());
        self.op(format!("br i1 {full}, label %{slow}, label %{fast}"));
        self.start(&slow);
        self.wrap_call(
            WrapOp::Builtin(Builtin::ListPush),
            &args,
            Ty::Unit,
            &[],
            &[],
        )?;
        self.br(&done);
        self.start(&fast);
        let data = self.load_tag("ptr", &a, 0, "hdrptr");
        let (esz, _) = self.cg.lay.size_align(&et);
        let elem = match lt(&et) {
            Some(t) => t.to_string(),
            None => format!("[{esz} x i8]"),
        };
        let p = self.val(format!(
            "getelementptr inbounds {elem}, ptr {data}, i64 {len}"
        ));
        self.store(&et, &p, &x);
        let n = self.val(format!("add i64 {len}, 1"));
        self.store_tag("i64", &n, &a, 8, "hdrlen");
        self.br(&done);
        self.start(&done);
        Ok(())
    }

    fn format(&mut self, parts: &[FmtPart]) -> R<(Option<V>, Ty)> {
        let sb = self.tmp(24, 8);
        let at = self.loc_ptr();
        self.call("dg_w_sb_init", &[("ptr", sb.clone()), ("ptr", at)], None);
        for part in parts {
            match part {
                FmtPart::Lit(s) => {
                    if !s.is_empty() {
                        let p = self.cg.blob(s.as_bytes().to_vec());
                        self.call(
                            "dg_w_sb_lit",
                            &[
                                ("ptr", sb.clone()),
                                ("ptr", p),
                                ("i64", s.len().to_string()),
                            ],
                            None,
                        );
                    }
                }
                FmtPart::Val(op, _)
                | FmtPart::Spec(op, _, _)
                | FmtPart::SpecDyn(op, _, _, _, _) => {
                    let (v, t) = self.operand_val(op)?;
                    if is_unit(&t) {
                        continue;
                    }
                    let mut trail: Vec<(&'static str, String)> = vec![];
                    let (spec, wd, pd) = match part {
                        FmtPart::Spec(_, _, sp) => (Some(sp), None, None),
                        FmtPart::SpecDyn(_, _, sp, w, p) => (Some(sp), w.as_ref(), p.as_ref()),
                        _ => (None, None, None),
                    };
                    let wop = if let Some(sp) = spec {
                        let numeric = matches!(t, Ty::Int(_) | Ty::Float(_));
                        let align = match (sp.align, numeric) {
                            (Some(Align::Left), _) | (None, false) => 0,
                            (Some(Align::Right), _) | (None, true) => 1,
                            (Some(Align::Center), _) => 2,
                        };
                        let zero = sp.zero && sp.align.is_none() && numeric;
                        trail.push(("i32", (sp.fill as u32).to_string()));
                        trail.push(("i32", align.to_string()));
                        trail.push(("i32", (zero as i32).to_string()));
                        let width = match wd {
                            Some(w) => Self::sc(&self.operand_val(w)?.0).0,
                            None => (sp.width as i64).to_string(),
                        };
                        trail.push(("i64", width));
                        trail.push(("i32", sp.kind.map_or(0, |k| k as u32).to_string()));
                        let prec = match pd {
                            Some(p) => {
                                let x = Self::sc(&self.operand_val(p)?.0).0;
                                self.val(format!("trunc i64 {x} to i32"))
                            }
                            None => sp.precision.map_or(-1, |p| p as i64).to_string(),
                        };
                        trail.push(("i32", prec));
                        WrapOp::FmtSpec
                    } else {
                        WrapOp::FmtVal
                    };
                    self.wrap_call(wop, &[(v, t)], Ty::Unit, std::slice::from_ref(&sb), &trail)?;
                }
            }
        }
        let out = self.tmp(24, 8);
        self.call("dg_w_sb_finish", &[("ptr", out.clone()), ("ptr", sb)], None);
        Ok((Some(V::M(out)), Ty::Str))
    }

    fn bin(&mut self, op: BinOp, a: &Operand, b: &Operand) -> R<(Option<V>, Ty)> {
        let ((x, t), (y, _)) = (self.operand_val(a)?, self.operand_val(b)?);
        let is_cmp = matches!(
            op,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        );
        let res_ty = if is_cmp { Ty::Bool } else { t.clone() };
        let (V::S(xv, xt), V::S(yv, yt)) = (&x, &y) else {
            return self.wrapped_bin(op, x, y, t, res_ty); // str
        };
        let (xv, yv, xt, yt) = (xv.clone(), yv.clone(), *xt, *yt);
        let emit = |s: &mut Self, rhs: String, ty: &'static str, cmp: bool| {
            let r = s.val(rhs);
            let r = if cmp {
                s.val(format!("zext i1 {r} to i8"))
            } else {
                r
            };
            Ok((Some(V::S(r, if cmp { "i8" } else { ty })), res_ty.clone()))
        };
        match &t {
            Ty::Float(_) => {
                let cc = match op {
                    BinOp::Eq => Some("oeq"),
                    BinOp::Ne => Some("une"),
                    BinOp::Lt => Some("olt"),
                    BinOp::Le => Some("ole"),
                    BinOp::Gt => Some("ogt"),
                    BinOp::Ge => Some("oge"),
                    _ => None,
                };
                if let Some(cc) = cc {
                    return emit(self, format!("fcmp {cc} {xt} {xv}, {yv}"), xt, true);
                }
                let i = match op {
                    BinOp::Add => "fadd",
                    BinOp::Sub => "fsub",
                    BinOp::Mul => "fmul",
                    BinOp::Div => "fdiv",
                    _ => return self.wrapped_bin(op, x, y, t, res_ty), // Mod
                };
                emit(self, format!("{i} {xt} {xv}, {yv}"), xt, false)
            }
            Ty::Int(_) | Ty::Bool | Ty::Char | Ty::Ptr(_) | Ty::CFn(..) => {
                let signed = matches!(&t, Ty::Int(k) if k.signed());
                let cc = match (op, signed) {
                    (BinOp::Eq, _) => Some("eq"),
                    (BinOp::Ne, _) => Some("ne"),
                    (BinOp::Lt, true) => Some("slt"),
                    (BinOp::Le, true) => Some("sle"),
                    (BinOp::Gt, true) => Some("sgt"),
                    (BinOp::Ge, true) => Some("sge"),
                    (BinOp::Lt, false) => Some("ult"),
                    (BinOp::Le, false) => Some("ule"),
                    (BinOp::Gt, false) => Some("ugt"),
                    (BinOp::Ge, false) => Some("uge"),
                    _ => None,
                };
                if let Some(cc) = cc {
                    return emit(self, format!("icmp {cc} {xt} {xv}, {yv}"), xt, true);
                }
                if xt == "ptr" {
                    return self.wrapped_bin(op, x, y, t, res_ty);
                }
                if let (Ty::Int(k), BinOp::Add | BinOp::Sub | BinOp::Mul) = (&t, op) {
                    let r = self.checked(op, *k, &xv, &yv);
                    return Ok((Some(V::S(r, xt)), res_ty));
                }
                if let Ty::Int(k) = &t {
                    let r = match op {
                        BinOp::Div | BinOp::Mod => Some(self.divmod(op, *k, &xv, &yv)),
                        BinOp::Shl | BinOp::Shr if xt == yt => Some(self.shift(op, *k, &xv, &yv)),
                        _ => None,
                    };
                    if let Some(r) = r {
                        return Ok((Some(V::S(r, xt)), res_ty));
                    }
                }
                let i = match op {
                    BinOp::BitAnd => "and",
                    BinOp::BitOr => "or",
                    BinOp::BitXor => "xor",
                    BinOp::WrapAdd => "add",
                    BinOp::WrapSub => "sub",
                    BinOp::WrapMul => "mul",
                    _ => return self.wrapped_bin(op, x, y, t, res_ty),
                };
                emit(self, format!("{i} {xt} {xv}, {yv}"), xt, false)
            }
            _ => self.wrapped_bin(op, x, y, t, res_ty),
        }
    }

    fn wrapped_bin(&mut self, op: BinOp, x: V, y: V, t: Ty, res: Ty) -> R<(Option<V>, Ty)> {
        let r = self.wrap_call(
            WrapOp::Bin(op),
            &[(x, t.clone()), (y, t)],
            res.clone(),
            &[],
            &[],
        )?;
        Ok((r, res))
    }

    // ------------------------------------------------------------ statements

    fn block(&mut self, stmts: &[Stmt]) -> R<()> {
        // a location only holds inside one straight-line run (the front re-emits it after every block)
        self.loc = None;
        for s in stmts {
            if self.term {
                break; // dead code after Break/Continue/Return
            }
            self.stmt(s)?;
        }
        self.loc = None;
        Ok(())
    }

    fn stmt(&mut self, s: &Stmt) -> R<()> {
        match s {
            Stmt::Eval(Rvalue::Builtin(Builtin::SetLoc, args, _)) => {
                let Operand::Const(Const::Str(s)) = &args[0] else {
                    panic!("dg-llvm: SetLoc needs a str literal")
                };
                self.loc = Some(s.clone());
                if let (Some(d), Some(at)) = (&mut self.cg.debug, &mut self.at) {
                    d.move_to(at, s);
                }
            }
            Stmt::Assign(place, rv) => {
                let (v, _) = self.rvalue_consuming_temps(rv)?;
                let (a, t) = self.place_addr(place)?;
                if let Some(v) = v {
                    self.store(&t, &a, &v);
                }
            }
            Stmt::Eval(rv) => {
                self.rvalue_consuming_temps(rv)?;
            }
            Stmt::Drop(place) => {
                let (a, t) = self.place_addr(place)?;
                if !self.cg.pod(&t) {
                    let r = Ty::Ref(Box::new(t));
                    self.wrap_call(WrapOp::Drop, &[(V::S(a, "ptr"), r)], Ty::Unit, &[], &[])?;
                }
            }
            Stmt::If { cond, then, els } => {
                let (c, _) = self.operand_val(cond)?;
                let (c, _) = Self::sc(&c);
                let c = self.val(format!("icmp ne i8 {c}, 0"));
                let (t, e, m) = (self.label(), self.label(), self.label());
                self.op(format!("br i1 {c}, label %{t}, label %{e}"));
                self.start(&t);
                self.block(then)?;
                if !self.term {
                    self.br(&m);
                }
                self.start(&e);
                self.block(els)?;
                if !self.term {
                    self.br(&m);
                }
                self.start(&m);
            }
            Stmt::Contract(..) => unreachable!("dg_ir::contract::flatten runs first"),
            Stmt::Loop(body) => {
                let (h, x) = (self.label(), self.label());
                self.br(&h);
                self.start(&h);
                self.loops.push((h.clone(), x.clone()));
                self.block(body)?;
                self.loops.pop();
                if !self.term {
                    self.br(&h);
                }
                self.start(&x);
            }
            Stmt::Break => {
                let x = self.loops.last().expect("Break inside Loop").1.clone();
                self.br(&x);
            }
            Stmt::Continue => {
                let h = self.loops.last().expect("Continue inside Loop").0.clone();
                self.br(&h);
            }
            Stmt::Return(None) => {
                self.leave_cleanup_frame();
                self.op("ret void");
                self.term = true;
            }
            Stmt::Return(Some(op)) => {
                let (v, t) = self.operand(op)?;
                match v {
                    V::S(x, ty) => {
                        self.leave_cleanup_frame();
                        self.op(format!("ret {ty} {x}"));
                    }
                    V::M(src) => {
                        let dst = self.ret_ptr.clone().expect("aggregate return pointer");
                        self.copy_ty(&dst, &src, &t);
                        self.leave_cleanup_frame();
                        self.op("ret void");
                    }
                }
                self.term = true;
            }
            Stmt::Switch {
                scrut,
                cases,
                default,
            } => {
                let (a, t) = self.place_addr(scrut)?;
                let (a, _) = self.peel_addr(a, t);
                let tag = self.load_at("i32", &a, 0);
                let m = self.label();
                let d = self.label();
                let labels: Vec<String> = cases.iter().map(|_| self.label()).collect();
                let arms: Vec<String> = cases
                    .iter()
                    .zip(&labels)
                    .map(|((tg, _), l)| format!("i32 {tg}, label %{l}"))
                    .collect();
                self.op(format!(
                    "switch i32 {tag}, label %{d} [ {} ]",
                    arms.join(" ")
                ));
                for ((_, body), l) in cases.iter().zip(&labels) {
                    self.start(l);
                    self.block(body)?;
                    if !self.term {
                        self.br(&m);
                    }
                }
                self.start(&d);
                self.block(default)?;
                if !self.term {
                    self.br(&m);
                }
                self.start(&m);
            }
        }
        Ok(())
    }
}

/// Function attributes; `sspstrong` = the `-fstack-protector-strong` the C path gets from the
/// hardening flags (IR input does not).
const ATTRS: &str = "nounwind sspstrong";

fn compile_func(cg: &mut Cg, fid: FuncId) -> R<String> {
    let p = cg.p;
    let f = &p.funcs[fid];
    let (ret, ps) = cg.user_sig(fid);
    let symbol = cg.fname(fid);
    let at = cg
        .debug
        .as_mut()
        .and_then(|d| d.function(&mut cg.lay, p, f, &symbol));
    // `align 64`: LLVM IR defaults to 16; small call/ret-bound functions (fib) run ~9% slower at some
    // positions (32 mod 64 after the own-linker merge; 32 was enough on the zig/lld layout). Measured: 64 best.
    let header = format!(
        "define {}{ret} @{symbol}({}) #0 align 64{} {{\nentry:\n",
        match (cg.cbs[fid], p.exports.is_empty()) {
            (false, _) => "internal ",
            (true, true) => "",
            (true, false) => "hidden ",
        },
        ps.iter()
            .map(|(t, n)| format!("{t} {n}"))
            .collect::<Vec<_>>()
            .join(", "),
        at.as_ref().map_or(String::new(), FuncDebug::definition)
    );
    let agg = cg.agg_ret(f);
    let mut fx = Fx {
        cg,
        f,
        out: String::new(),
        allocas: String::new(),
        n: 0,
        slots: vec![],
        frame: None,
        late: None,
        temps: HashSet::new(),
        ret_ptr: agg.then(|| "%ret".to_string()),
        loops: vec![],
        term: false,
        loc: None,
        at,
    };
    for (i, l) in f.locals.iter().enumerate() {
        let slot = match f.params.iter().position(|&p| p == i) {
            // an aggregate parameter is the callee's own fresh copy: use it as the slot
            Some(n) if lt(&l.ty).is_none() => format!("%p{n}"),
            _ => fx.tmp_for(&l.ty),
        };
        if let (Some(d), Some(at)) = (&mut fx.cg.debug, &mut fx.at) {
            if let Some(record) = d.declare(&mut fx.cg.lay, p, at, f, i, &slot) {
                let _ = writeln!(fx.out, "  {record}");
            }
        }
        fx.slots.push(slot);
    }
    for (i, l) in f.locals.iter().enumerate() {
        let slot = fx.slots[i].clone();
        match (f.params.iter().position(|&p| p == i), lt(&l.ty)) {
            (Some(n), Some(ty)) => fx.store_at(ty, &format!("%p{n}"), &slot, 0),
            (Some(_), None) => {}
            (None, Some(ty)) => {
                fx.store_at(ty, zero_lit(ty), &slot, 0);
                fx.debug_value_unknown(i, ty);
            }
            (None, None) => fx.zero_ty(&slot, &l.ty),
        }
    }
    for (n, &c) in f.captures.iter().enumerate() {
        let v = fx.load_at("ptr", "%env", 8 * n as u32);
        let slot = fx.slots[c].clone();
        fx.store_at("ptr", &v, &slot, 0);
    }
    let mut enter_before = None;
    if let Some(cleanup) = fx.cg.cleanup.remove(&fid) {
        fx.temps = cleanup.temps;
        match cleanup.registration {
            Registration::BeforeStatement(n) => enter_before = Some((n, cleanup.slots)),
            Registration::BeforeEachPanic => {
                let late = LateFrame {
                    owned: cleanup.slots,
                    entry: fx.label(),
                    which: fx.tmp(4, 4),
                    panics: vec![],
                };
                fx.late = Some(late);
            }
        }
    }
    for (n, s) in f.body.iter().enumerate() {
        if fx.term {
            break;
        }
        if let Some((_, slots)) = enter_before.take_if(|(at, _)| *at == n) {
            fx.enter_cleanup_frame(&slots);
        }
        fx.stmt(s)?;
    }
    fx.loc = None;
    if !fx.term {
        if f.ret == Ty::Unit {
            fx.leave_cleanup_frame();
            fx.op("ret void");
        } else {
            fx.call("dg_w_panic_unreachable", &[], None);
            fx.op("unreachable");
        }
    }
    fx.finish_late_panics();
    Ok(format!("{header}{}{}}}\n\n", fx.allocas, fx.out))
}

/// `void stub(env, ret, argv)`: unpack `argv[i]` (pointer to argument `i`), call the function in
/// the own convention, store the result through `ret`.
fn stub(cg: &mut Cg, fid: FuncId) -> String {
    let f = &cg.p.funcs[fid];
    let (definition, position) = cg.adapter_debug(fid, &format!("dg_cl{fid}"));
    let mut o = format!(
        "define internal void @dg_cl{fid}(ptr %env, ptr %ret, ptr %argv) #0{definition} {{\n"
    );
    let mut av: Vec<String> = vec![];
    if cg.agg_ret(f) {
        av.push("ptr %ret".into());
    }
    if !f.captures.is_empty() {
        av.push("ptr %env".into());
    }
    for (n, &l) in f.params.iter().enumerate() {
        let _ = writeln!(
            o,
            "  %a{n} = getelementptr inbounds i8, ptr %argv, i64 {}\n  %q{n} = load ptr, ptr %a{n}, align 8",
            8 * n
        );
        match lt(&f.locals[l].ty) {
            Some(t) => {
                let _ = writeln!(
                    o,
                    "  %x{n} = load {t}, ptr %q{n}, align {}",
                    natural_align(t)
                );
                let widening = cg.widening(fid, &f.locals[l].ty);
                av.push(format!("{t}{widening} %x{n}"));
            }
            None => av.push(format!("ptr %q{n}")),
        }
    }
    let name = cg.fname(fid);
    let a = av.join(", ");
    match lt(&f.ret) {
        Some(t) => {
            let _ = writeln!(
                o,
                "  %r = call {} @{name}({a}){position}\n  store {t} %r, ptr %ret, align {}",
                cg.user_ret(fid),
                natural_align(t)
            );
        }
        None => {
            let _ = writeln!(o, "  call void @{name}({a}){position}");
        }
    }
    o.push_str("  ret void\n}\n\n");
    o
}

pub fn compile(p: &Program, target: Target) -> Result<Compiled, String> {
    compile_with(p, target, None, None)
}

pub fn compile_python(p: &Program, target: Target, module: &str) -> Result<Compiled, String> {
    compile_with(p, target, None, Some(module))
}

pub fn compile_for_debugger(
    p: &Program,
    target: Target,
    source_root: &str,
) -> Result<Compiled, String> {
    compile_with(p, target, Some(DebugInfo::new(p, source_root)), None)
}

fn compile_with(
    p: &Program,
    target: Target,
    debug: Option<DebugInfo>,
    python_module: Option<&str>,
) -> Result<Compiled, String> {
    if !p.tests.is_empty() {
        return Err(unsupported("chế độ test"));
    }
    let (funcs, cbs) = dg_clif::supported(p)?;
    let mut cg = Cg {
        p,
        target,
        lay: Layouts::new(p),
        decls: BTreeMap::new(),
        blobs: HashMap::new(),
        locations: HashMap::new(),
        strs: HashMap::new(),
        globals: String::new(),
        wraps: BTreeMap::new(),
        stubs: BTreeSet::new(),
        cleanup: dg_cgen::cleanup_frames(p),
        cbs,
        tbaa: !p.types.iter().any(|t| t.c_union),
        debug,
    };
    let mut bodies = String::new();
    for &fid in &funcs {
        if p.funcs[fid].extern_c.is_some() {
            continue;
        }
        let b =
            compile_func(&mut cg, fid).map_err(|e| format!("{e} (hàm `{}`)", p.funcs[fid].name))?;
        bodies.push_str(&b);
    }
    for fid in cg.stubs.clone() {
        bodies.push_str(&stub(&mut cg, fid));
    }
    if let Some(module) = python_module {
        let exported = match target.debug_format {
            DebugFormat::CodeView => "dllexport ",
            DebugFormat::Dwarf => "",
        };
        let _ = write!(
            bodies,
            "declare ptr @dg_helper_pyinit()\n\ndefine {exported}ptr @PyInit_{module}() #0 {{\n  %r = call ptr @dg_helper_pyinit()\n  ret ptr %r\n}}\n\n",
        );
    } else {
        program_entry(&mut cg, &mut bodies);
    }
    let mut ir = format!("target triple = \"{}\"\n\n", target.triple);
    ir.push_str(&cg.globals);
    ir.push('\n');
    for d in cg.decls.values() {
        ir.push_str(d);
        ir.push('\n');
    }
    ir.push('\n');
    ir.push_str(&bodies);
    let _ = writeln!(ir, "attributes #0 = {{ {ATTRS} }}");
    if cg.tbaa {
        ir.push_str(&tbaa_module());
    }
    if let Some(d) = &mut cg.debug {
        ir.push_str(&d.module(target.debug_format));
    }
    let wraps = cg.wraps.values().cloned().collect();
    Ok(Compiled { ir, wraps })
}

fn program_entry(cg: &mut Cg, bodies: &mut String) {
    let entry = cg.p.entry;
    let (definition, position) = cg.adapter_debug(entry, "dg_clif_entry");
    let _ = write!(
        bodies,
        "define void @dg_clif_entry() #0{definition} {{\n  call void @{}(){position}\n  ret void\n}}\n\n",
        cg.fname(entry)
    );
    // `main` lives here (the helper unit only has `dg_helper_main`) so the helper can be merged with
    // `-mlink-builtin-bitcode`, which links and internalizes just what this module references.
    bodies.push_str(
        "declare i32 @dg_helper_main()\n\ndefine i32 @main() #0 {\n  %r = call i32 @dg_helper_main()\n  ret i32 %r\n}\n\n",
    );
}
