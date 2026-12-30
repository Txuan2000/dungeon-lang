//! Cranelift debug backend, step A (DESIGN.md "backend debug Cranelift, bản thu hẹp").
//!
//! `compile` turns the user function bodies of an IR program into an object file; everything
//! else (runtime, per-type helpers, builtins, formatting, panics) lives in the C *helper unit*
//! (`dg_cgen::emit_helper_unit`) and is reached through `dg_w_*` wrappers (see
//! `dg-cgen/src/clif.rs` for the convention). Anything outside the supported subset returns
//! `Err("chưa hỗ trợ: …")` and the CLI falls back to the C backend.
//!
//! Own calling convention between user functions: scalars (bool/char/int/float/Ref) by value,
//! aggregates (str/list/dict/struct/enum/array) by pointer to a fresh copy owned by the callee,
//! an aggregate result through a hidden first pointer parameter.
//! Closures: `Ty::Fn` is `{code, env, n}`; `code` is a stub `void(env, ret, argv)` so the C runtime
//! can start a thread on any closure. Integer `+ - * neg` are checked inline (overflow flag +
//! cold call of the panic wrapper). C structs are laid out in Rust and verified by
//! `_Static_assert`s in the helper unit.
//! `/ % << >>` and the checked integer/char/float->int casts are inline too (same messages).
#![forbid(unsafe_code)]

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{
    types, AbiParam, Block, InstBuilder, MemFlagsData, Signature, StackSlotData, StackSlotKind,
    TrapCode, Type, Value,
};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::{isa, Context};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{default_libcall_names, DataDescription, DataId, Linkage, Module};
use cranelift_module::{FuncId as CFuncId, FuncOrDataId};
use cranelift_object::{ObjectBuilder, ObjectModule};
use dg_cgen::{consumed_temps, CleanupFrame, Layouts, Wrap, WrapOp, FRAME_SIZE};
use dg_ir::*;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    WindowsX64,
    LinuxX64,
    LinuxArm64,
    MacosX64,
    MacosArm64,
}

pub struct Compiled {
    /// COFF / ELF object with the user functions and `dg_clif_entry`.
    pub object: Vec<u8>,
    /// Wrappers the helper unit must define: pass to `dg_cgen::emit_helper_unit`.
    pub wraps: Vec<Wrap>,
}

fn unsupported(what: impl std::fmt::Display) -> String {
    format!("chưa hỗ trợ: {what}")
}

type R<T> = Result<T, String>;

/// Scalar Cranelift type of an IR type (`None` = lives in memory).
fn scalar(t: &Ty) -> Option<Type> {
    Some(match t {
        Ty::Bool => types::I8,
        Ty::Char => types::I32,
        Ty::Int(k) => int_ty(*k),
        Ty::Float(FloatTy::F32) => types::F32,
        Ty::Float(FloatTy::F64) => types::F64,
        Ty::Ref(_)
        | Ty::Ptr(_)
        | Ty::CFn(..)
        | Ty::Scope
        | Ty::JoinHandle(_)
        | Ty::Sender(_)
        | Ty::Receiver(_)
        | Ty::Rc(..)
        | Ty::Weak(_)
        | Ty::Clo(..) => types::I64,
        _ => return None,
    })
}

fn widened_for_c(t: &Ty, value: AbiParam) -> AbiParam {
    match t {
        Ty::Int(k) if k.bits() < 32 && k.signed() => value.sext(),
        Ty::Int(k) if k.bits() < 32 => value.uext(),
        Ty::Bool => value.uext(),
        _ => value,
    }
}

fn int_ty(k: IntTy) -> Type {
    match k.bits() {
        8 => types::I8,
        16 => types::I16,
        32 => types::I32,
        _ => types::I64,
    }
}

fn check_ty(p: &Program, t: &Ty, seen: &mut Vec<TypeId>) -> R<()> {
    #[allow(unreachable_patterns)] // new IR types from concurrent work: fall back to C
    match t {
        Ty::Unit | Ty::Never | Ty::Bool | Ty::Char | Ty::Int(_) | Ty::Float(_) | Ty::Str => Ok(()),
        Ty::List(e) | Ty::Ref(e) | Ty::Array(e, _) => check_ty(p, e, seen),
        Ty::Dict(k, v) => check_ty(p, k, seen).and(check_ty(p, v, seen)),
        Ty::JoinHandle(e) | Ty::Sender(e) | Ty::Receiver(e) | Ty::Rc(e, _) | Ty::Weak(e) => {
            check_ty(p, e, seen)
        }
        Ty::Adt(id) => {
            if seen.contains(id) {
                return Ok(());
            }
            seen.push(*id);
            let td = &p.types[*id];
            if td.c_name.is_some() && !Layouts::new(p).laid_out(t) {
                return Err(unsupported("struct C opaque theo giá trị"));
            }
            match &td.kind {
                TypeDefKind::Struct { fields, .. } => {
                    fields.iter().try_for_each(|(_, t)| check_ty(p, t, seen))
                }
                TypeDefKind::Enum { variants } => variants
                    .iter()
                    .flat_map(|(_, ts)| ts)
                    .try_for_each(|t| check_ty(p, t, seen)),
            }
        }
        // The pointee is only used behind the pointer (opaque C types are fine).
        Ty::Ptr(_) | Ty::Scope => Ok(()),
        Ty::CFn(ps, r) | Ty::Fn(ps, r) | Ty::Clo(ps, r) => ps
            .iter()
            .chain([&**r])
            .try_for_each(|t| check_ty(p, t, seen)),
        _ => Err(unsupported(format!("kiểu {t:?}"))),
    }
}

/// Functions reachable from the entry through calls, closures and callbacks (unused std code is
/// not compiled), plus the `CFnPtr` targets (they get an exported C-ABI symbol).
fn reachable(p: &Program) -> (Vec<FuncId>, Vec<bool>) {
    // Test mode: every test is a root (`p.entry` is unused then).
    let roots: Vec<FuncId> = if !p.exports.is_empty() {
        p.exports.iter().map(|e| e.1).collect()
    } else if p.tests.is_empty() {
        vec![p.entry]
    } else {
        p.tests.iter().map(|t| t.1).collect()
    };
    fn walk(stmts: &[Stmt], seen: &mut [bool], cbs: &mut [bool], todo: &mut Vec<FuncId>) {
        fn add(f: FuncId, seen: &mut [bool], todo: &mut Vec<FuncId>) {
            if !seen[f] {
                seen[f] = true;
                todo.push(f);
            }
        }
        for s in stmts {
            match s {
                Stmt::Assign(_, rv) | Stmt::Eval(rv) => match rv {
                    Rvalue::Call(f, _) | Rvalue::Closure(f, _) | Rvalue::CloNew(f, _) => {
                        add(*f, seen, todo)
                    }
                    Rvalue::CFnPtr(f) => {
                        cbs[*f] = true;
                        add(*f, seen, todo);
                    }
                    _ => {}
                },
                Stmt::If { then, els, .. } => {
                    walk(then, seen, cbs, todo);
                    walk(els, seen, cbs, todo);
                }
                Stmt::Loop(b) => walk(b, seen, cbs, todo),
                Stmt::Switch { cases, default, .. } => {
                    cases.iter().for_each(|(_, b)| walk(b, seen, cbs, todo));
                    walk(default, seen, cbs, todo);
                }
                _ => {}
            }
        }
    }
    let mut seen = vec![false; p.funcs.len()];
    let mut cbs = vec![false; p.funcs.len()];
    for (_, exported) in &p.exports {
        cbs[*exported] = true;
    }
    for &r in &roots {
        seen[r] = true;
    }
    let mut todo = roots;
    let mut out = vec![];
    while let Some(f) = todo.pop() {
        out.push(f);
        let mut t = vec![];
        walk(&p.funcs[f].body, &mut seen, &mut cbs, &mut t);
        todo.extend(t);
    }
    out.sort_unstable();
    (out, cbs)
}

struct Cg<'a> {
    p: &'a Program,
    m: ObjectModule,
    lay: Layouts<'a>,
    cc: cranelift_codegen::isa::CallConv,
    cfids: Vec<Option<CFuncId>>,
    imports: HashMap<String, CFuncId>,
    strs: HashMap<Vec<u8>, DataId>,
    wraps: BTreeMap<String, Wrap>,
    /// Closure entry stubs `void(env, ret, argv)` by target function (defined after all bodies).
    stubs: BTreeMap<FuncId, CFuncId>,
    cleanup: HashMap<FuncId, CleanupFrame>,
}

impl Cg<'_> {
    fn import(&mut self, name: &str, args: &[Type], ret: Option<Type>) -> R<CFuncId> {
        if let Some(id) = self.imports.get(name) {
            return Ok(*id);
        }
        let mut sig = Signature::new(self.cc);
        args.iter().for_each(|t| sig.params.push(AbiParam::new(*t)));
        sig.returns.extend(ret.map(AbiParam::new));
        let id = self
            .m
            .declare_function(name, Linkage::Import, &sig)
            .map_err(|e| e.to_string())?;
        self.imports.insert(name.to_string(), id);
        Ok(id)
    }

    /// Entry stub of closure code `f`: `void(env, ret, argv)` where `argv[i]` points at argument
    /// `i`. One uniform shape, so the C runtime can start a thread on any closure.
    fn stub(&mut self, f: FuncId) -> R<CFuncId> {
        if let Some(id) = self.stubs.get(&f) {
            return Ok(*id);
        }
        let mut sig = Signature::new(self.cc);
        (0..3).for_each(|_| sig.params.push(AbiParam::new(types::I64)));
        let id = self
            .m
            .declare_function(&format!("dg_cl{f}"), Linkage::Local, &sig)
            .map_err(|e| e.to_string())?;
        self.stubs.insert(f, id);
        Ok(id)
    }

    fn pod(&self, t: &Ty) -> bool {
        t.is_copy()
            || matches!(t, Ty::JoinHandle(_))
            || matches!(t, Ty::Adt(id) if self.p.types[*id].c_name.is_some())
    }

    fn user_sig(&self, f: &Func) -> Signature {
        let mut sig = Signature::new(self.cc);
        let ptr = AbiParam::new(types::I64);
        if scalar(&f.ret).is_none() && !matches!(f.ret, Ty::Unit | Ty::Never) {
            sig.params.push(ptr);
        }
        if !f.captures.is_empty() {
            sig.params.push(ptr); // closure environment (`void** env`)
        }
        for &l in &f.params {
            sig.params
                .push(scalar(&f.locals[l].ty).map_or(ptr, AbiParam::new));
        }
        if let Some(t) = scalar(&f.ret) {
            sig.returns.push(widened_for_c(&f.ret, AbiParam::new(t)));
        }
        sig
    }
}

/// Byte offsets inside the runtime's `dg_clo` (checked by `_Static_assert`s in the helper unit).
const CLO_CODE: u32 = 8;
const CLO_ENV: u32 = 24;
const CLO_ENVN: u32 = 32;

#[derive(Clone, Copy)]
enum V {
    S(Value),
    /// Address of the value's bytes.
    M(Value),
}

struct Fx<'a, 'b> {
    cg: &'b mut Cg<'a>,
    b: FunctionBuilder<'b>,
    f: &'a Func,
    slots: Vec<Value>,
    frame: Option<Value>,
    temps: HashSet<LocalId>,
    ret_ptr: Option<Value>,
    loops: Vec<(Block, Block)>,
    /// The current block already ends in a terminator.
    term: bool,
    /// Source location of the statement being lowered (compile-time `SetLoc` marker): a pointer to
    /// it is passed to the cold panic calls and to wrappers of ops that can panic, nothing is stored
    /// at run time.
    loc: Option<String>,
}

fn peel(t: &Ty) -> &Ty {
    match t {
        Ty::Ref(i) => peel(i),
        t => t,
    }
}

impl Fx<'_, '_> {
    // ------------------------------------------------------------ memory helpers

    fn tmp(&mut self, size: u32, align: u32) -> Value {
        let ss = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size.max(1),
            align.max(1).trailing_zeros() as u8,
        ));
        self.b.ins().stack_addr(types::I64, ss, 0)
    }
    fn tmp_for(&mut self, t: &Ty) -> Value {
        let (s, a) = self.cg.lay.size_align(t);
        self.tmp(s, a)
    }
    fn load_at(&mut self, ty: Type, addr: Value, off: u32) -> Value {
        self.b.ins().load(ty, MemFlagsData::new(), addr, off as i32)
    }
    fn store_at(&mut self, v: Value, addr: Value, off: u32) {
        self.b.ins().store(MemFlagsData::new(), v, addr, off as i32);
    }
    fn chunks(size: u32) -> Vec<(Type, u32)> {
        let (mut off, mut out) = (0, vec![]);
        for (t, n) in [
            (types::I64, 8),
            (types::I32, 4),
            (types::I16, 2),
            (types::I8, 1),
        ] {
            while size - off >= n {
                out.push((t, off));
                off += n;
            }
        }
        out
    }
    fn copy_mem(&mut self, dst: Value, src: Value, size: u32) -> R<()> {
        if size > 128 {
            let n = self.b.ins().iconst(types::I64, size as i64);
            self.call_import("memcpy", &[dst, src, n], Some(types::I64))?;
            return Ok(());
        }
        for (t, off) in Self::chunks(size) {
            let v = self.load_at(t, src, off);
            self.store_at(v, dst, off);
        }
        Ok(())
    }
    fn zero_mem(&mut self, dst: Value, size: u32) -> R<()> {
        if size > 128 {
            let z = self.b.ins().iconst(types::I32, 0);
            let n = self.b.ins().iconst(types::I64, size as i64);
            self.call_import("memset", &[dst, z, n], Some(types::I64))?;
            return Ok(());
        }
        for (t, off) in Self::chunks(size) {
            let z = self.b.ins().iconst(t, 0);
            self.store_at(z, dst, off);
        }
        Ok(())
    }
    /// Inline check: when `flag` is set, call the (noreturn) panic wrapper `name` from a cold block.
    fn panic_if(&mut self, flag: Value, name: &str, args: &[Value], trap: TrapCode) -> R<()> {
        let (bad, ok) = (self.b.create_block(), self.b.create_block());
        self.b.ins().brif(flag, bad, &[], ok, &[]);
        self.b.set_cold_block(bad);
        self.b.switch_to_block(bad);
        let mut args = args.to_vec();
        args.push(self.loc_ptr()?); // built in the cold block only
        self.call_import(name, &args, None)?;
        self.b.ins().trap(trap);
        self.b.switch_to_block(ok);
        Ok(())
    }
    /// Overflow-checked `x op y` (Add/Sub/Mul) on integers of kind `k`.
    fn checked(&mut self, op: BinOp, k: IntTy, x: Value, y: Value) -> R<Value> {
        let i = self.b.ins();
        let (r, f) = match (op, k.signed()) {
            (BinOp::Add, true) => i.sadd_overflow(x, y),
            (BinOp::Add, false) => i.uadd_overflow(x, y),
            (BinOp::Sub, true) => i.ssub_overflow(x, y),
            (BinOp::Sub, false) => i.usub_overflow(x, y),
            (BinOp::Mul, true) => i.smul_overflow(x, y),
            (_, false) => i.umul_overflow(x, y),
            (_, true) => unreachable!("checked() is for Add/Sub/Mul"),
        };
        self.panic_if(f, "dg_w_panic_overflow", &[], TrapCode::INTEGER_OVERFLOW)?;
        Ok(r)
    }
    /// `/` and `%` with the C helpers' checks: zero first, then `MIN / -1`.
    fn divmod(&mut self, op: BinOp, k: IntTy, x: Value, y: Value) -> R<Value> {
        let ty = int_ty(k);
        let zero = self.b.ins().iconst(ty, 0);
        let z = self.b.ins().icmp(IntCC::Equal, y, zero);
        self.panic_if(
            z,
            "dg_w_panic_div0",
            &[],
            TrapCode::INTEGER_DIVISION_BY_ZERO,
        )?;
        let div = op == BinOp::Div;
        if !k.signed() {
            let i = self.b.ins();
            return Ok(if div { i.udiv(x, y) } else { i.urem(x, y) });
        }
        let min = self.b.ins().iconst(ty, i64::MIN >> (64 - k.bits()));
        let m1 = self.b.ins().iconst(ty, -1);
        let (a, b) = (
            self.b.ins().icmp(IntCC::Equal, x, min),
            self.b.ins().icmp(IntCC::Equal, y, m1),
        );
        let both = self.b.ins().band(a, b);
        self.panic_if(both, "dg_w_panic_overflow", &[], TrapCode::INTEGER_OVERFLOW)?;
        let i = self.b.ins();
        Ok(if div { i.sdiv(x, y) } else { i.srem(x, y) })
    }
    /// `<<` / `>>`: the amount must be in `0..bits` (a negative one is a huge unsigned number).
    fn shift(&mut self, op: BinOp, k: IntTy, x: Value, y: Value) -> R<Value> {
        let lim = self.b.ins().iconst(int_ty(k), k.bits() as i64);
        let bad = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, y, lim);
        self.panic_if(bad, "dg_w_panic_overflow", &[], TrapCode::INTEGER_OVERFLOW)?;
        let i = self.b.ins();
        Ok(match (op, k.signed()) {
            (BinOp::Shl, _) => i.ishl(x, y),
            (_, true) => i.sshr(x, y),
            (_, false) => i.ushr(x, y),
        })
    }
    /// Checked numeric cast with the C helpers' ranges; `None` = not one of those (use the wrapper).
    fn checked_cast(&mut self, v: Value, from: &Ty, to: &Ty) -> R<Option<Value>> {
        let ext = |s: &mut Self, v: Value, k: IntTy| match (k.bits(), k.signed()) {
            (64, _) => v,
            (_, true) => s.b.ins().sextend(types::I64, v),
            (_, false) => s.b.ins().uextend(types::I64, v),
        };
        let src_int = match from {
            Ty::Int(k) => Some(*k),
            Ty::Char => Some(IntTy::U32),
            Ty::Bool => Some(IntTy::U8),
            _ => None,
        };
        match (from, to) {
            (_, Ty::Int(d)) if src_int.is_some() => {
                let k = src_int.expect("checked");
                let v = ext(self, v, k);
                let b = d.bits();
                let (lo, hi): (i128, i128) = if d.signed() {
                    (-(1 << (b - 1)), (1 << (b - 1)) - 1)
                } else {
                    (0, (1 << b) - 1)
                };
                let mut bad: Option<Value> = None;
                let mut or = |s: &mut Self, c: Value| {
                    bad = Some(bad.map_or(c, |p| s.b.ins().bor(p, c)));
                };
                if k.signed() {
                    if lo > i64::MIN as i128 {
                        let c = self.b.ins().iconst(types::I64, lo as i64);
                        let c = self.b.ins().icmp(IntCC::SignedLessThan, v, c);
                        or(self, c);
                    }
                    if hi < i64::MAX as i128 {
                        let c = self.b.ins().iconst(types::I64, hi as i64);
                        let c = self.b.ins().icmp(IntCC::SignedGreaterThan, v, c);
                        or(self, c);
                    }
                } else if hi < u64::MAX as i128 {
                    let c = self.b.ins().iconst(types::I64, hi as i64);
                    let c = self.b.ins().icmp(IntCC::UnsignedGreaterThan, v, c);
                    or(self, c);
                }
                if let Some(bad) = bad {
                    self.panic_if(bad, "dg_w_panic_cast", &[], TrapCode::INTEGER_OVERFLOW)?;
                }
                Ok(Some(if b < 64 {
                    self.b.ins().ireduce(int_ty(*d), v)
                } else {
                    v
                }))
            }
            (Ty::Int(k), Ty::Char) => {
                let v = ext(self, v, *k);
                let big = self.b.ins().iconst(types::I64, 0x10FFFF);
                let a = self.b.ins().icmp(IntCC::UnsignedGreaterThan, v, big);
                let off = self.b.ins().iadd_imm_s(v, -0xD800);
                let lim = self.b.ins().iconst(types::I64, 0x800);
                let s = self.b.ins().icmp(IntCC::UnsignedLessThan, off, lim);
                let bad = self.b.ins().bor(a, s);
                self.panic_if(bad, "dg_w_panic_cast", &[], TrapCode::INTEGER_OVERFLOW)?;
                Ok(Some(self.b.ins().ireduce(types::I32, v)))
            }
            (Ty::Float(f), Ty::Int(d)) => {
                let v = if *f == FloatTy::F32 {
                    self.b.ins().fpromote(types::F64, v)
                } else {
                    v
                };
                let b = d.bits() as i32;
                let hi = if d.signed() {
                    2f64.powi(b - 1)
                } else {
                    2f64.powi(b)
                };
                let hic = self.b.ins().f64const(hi);
                let lt = self.b.ins().fcmp(FloatCC::LessThan, v, hic);
                let ok = if d.signed() {
                    let (lo, lo1) = (-hi, -hi - 1.0);
                    let (loc, lo1c) = (self.b.ins().f64const(lo), self.b.ins().f64const(lo1));
                    let ge = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, v, loc);
                    let gt = self.b.ins().fcmp(FloatCC::GreaterThan, v, lo1c);
                    let any = self.b.ins().bor(ge, gt);
                    self.b.ins().band(lt, any)
                } else {
                    let m1 = self.b.ins().f64const(-1.0);
                    let gt = self.b.ins().fcmp(FloatCC::GreaterThan, v, m1);
                    self.b.ins().band(lt, gt)
                };
                let bad = self.b.ins().bxor_imm_s(ok, 1);
                self.panic_if(bad, "dg_w_panic_cast", &[], TrapCode::INTEGER_OVERFLOW)?;
                let r = if d.signed() {
                    self.b.ins().fcvt_to_sint_sat(types::I64, v)
                } else {
                    self.b.ins().fcvt_to_uint_sat(types::I64, v)
                };
                Ok(Some(if b < 64 {
                    self.b.ins().ireduce(int_ty(*d), r)
                } else {
                    r
                }))
            }
            _ => Ok(None),
        }
    }
    fn call_import(&mut self, name: &str, args: &[Value], ret: Option<Type>) -> R<Option<Value>> {
        let tys: Vec<Type> = args
            .iter()
            .map(|v| self.b.func.dfg.value_type(*v))
            .collect();
        let id = self.cg.import(name, &tys, ret)?;
        let fr = self.cg.m.declare_func_in_func(id, self.b.func);
        let inst = self.b.ins().call(fr, args);
        Ok(ret.map(|_| self.b.inst_results(inst)[0]))
    }
    /// Pointer to the current location as a NUL-terminated C string, or NULL.
    fn loc_ptr(&mut self) -> R<Value> {
        let Some(loc) = self.loc.clone() else {
            return Ok(self.b.ins().iconst(types::I64, 0));
        };
        let mut bytes = loc.into_bytes();
        bytes.push(0);
        self.data_ptr(bytes)
    }
    /// Backtrace: tell the callee (`dg_bt_enter`) the call site; a call with no location sets nothing
    /// (the previous site was consumed by its callee).
    fn bt_site(&mut self) -> R<()> {
        if self.loc.is_some() {
            let l = self.loc_ptr()?;
            self.call_import("dg_bt_site", &[l], None)?;
        }
        Ok(())
    }
    fn task_site(&mut self, ret: &Ty) -> R<()> {
        if matches!(ret, Ty::Receiver(_)) {
            let l = self.loc_ptr()?;
            self.call_import("dg_w_task_site", &[l], None)?;
        }
        Ok(())
    }
    fn enter_cleanup_frame(&mut self, slots: &[LocalId]) -> R<()> {
        let pairs = self.tmp(16 * slots.len() as u32 + 8, 8);
        for (n, &l) in slots.iter().enumerate() {
            let w = Wrap {
                op: WrapOp::Drop,
                args: vec![Ty::Ref(Box::new(self.f.locals[l].ty.clone()))],
                ret: Ty::Unit,
            };
            let name = w.name();
            self.cg.wraps.insert(name.clone(), w);
            let id = self.cg.import(&name, &[types::I64], None)?;
            let fr = self.cg.m.declare_func_in_func(id, self.b.func);
            let drop_fn = self.b.ins().func_addr(types::I64, fr);
            self.store_at(drop_fn, pairs, 16 * n as u32);
            self.store_at(self.slots[l], pairs, 16 * n as u32 + 8);
        }
        let end = self.b.ins().iconst(types::I64, 0);
        self.store_at(end, pairs, 16 * slots.len() as u32);
        let frame = self.tmp(FRAME_SIZE, 8);
        self.call_import("dg_w_fr_enter", &[frame, pairs], None)?;
        self.frame = Some(frame);
        Ok(())
    }
    fn rvalue_consuming_temps(&mut self, rv: &Rvalue) -> R<(Option<V>, Ty)> {
        let mut registered = vec![];
        for l in consumed_temps(rv, &self.temps) {
            let t = self.f.locals[l].ty.clone();
            let (size, _) = self.cg.lay.size_align(&t);
            let (slot, moved) = (self.slots[l], self.tmp_for(&t));
            self.copy_mem(moved, slot, size)?;
            self.zero_mem(slot, size)?;
            self.slots[l] = moved;
            registered.push((l, slot));
        }
        let r = self.rvalue(rv);
        for (l, slot) in registered {
            self.slots[l] = slot;
        }
        r
    }
    fn leave(&mut self) -> R<()> {
        if let Some(frame) = self.frame {
            self.call_import("dg_w_fr_leave", &[frame], None)?;
        }
        self.bt_leave()
    }
    /// Backtrace: pop this function's frame (before every return).
    fn bt_leave(&mut self) -> R<()> {
        self.call_import("dg_bt_leave", &[], None)?;
        Ok(())
    }
    fn str_data(&mut self, s: &str) -> R<(Value, Value)> {
        let bytes = if s.is_empty() {
            vec![0]
        } else {
            s.as_bytes().to_vec()
        };
        let p = self.data_ptr(bytes)?;
        let n = self.b.ins().iconst(types::I64, s.len() as i64);
        Ok((p, n))
    }
    fn data_ptr(&mut self, bytes: Vec<u8>) -> R<Value> {
        let id = match self.cg.strs.get(&bytes) {
            Some(id) => *id,
            None => {
                let name = format!("dg_s{}", self.cg.strs.len());
                let id = self
                    .cg
                    .m
                    .declare_data(&name, Linkage::Local, false, false)
                    .map_err(|e| e.to_string())?;
                let mut d = DataDescription::new();
                d.define(bytes.clone().into_boxed_slice());
                self.cg.m.define_data(id, &d).map_err(|e| e.to_string())?;
                self.cg.strs.insert(bytes, id);
                id
            }
        };
        let gv = self.cg.m.declare_data_in_func(id, self.b.func);
        Ok(self.b.ins().symbol_value(types::I64, gv))
    }

    // ------------------------------------------------------------ values

    fn load(&mut self, t: &Ty, addr: Value) -> V {
        match scalar(t) {
            Some(ct) => V::S(self.load_at(ct, addr, 0)),
            None => V::M(addr),
        }
    }
    fn store(&mut self, t: &Ty, addr: Value, v: V) -> R<()> {
        match v {
            V::S(x) => self.store_at(x, addr, 0),
            V::M(src) => {
                let (s, _) = self.cg.lay.size_align(t);
                self.copy_mem(addr, src, s)?;
            }
        }
        Ok(())
    }
    /// Address holding the value (spills scalars).
    fn spill(&mut self, v: V, t: &Ty) -> Value {
        match v {
            V::M(a) => a,
            V::S(x) => {
                let a = self.tmp_for(t);
                self.store_at(x, a, 0);
                a
            }
        }
    }
    fn sc(v: V) -> Value {
        match v {
            V::S(x) => x,
            V::M(_) => unreachable!("scalar expected"),
        }
    }
    /// Follow every Ref layer of `(v, t)`.
    fn deref_all(&mut self, mut v: V, mut t: Ty) -> (V, Ty) {
        while let Ty::Ref(i) = t {
            let p = Self::sc(v);
            v = self.load(&i, p);
            t = *i;
        }
        (v, t)
    }
    fn peel_addr(&mut self, mut a: Value, mut t: Ty) -> (Value, Ty) {
        while let Ty::Ref(i) = t {
            a = self.load_at(types::I64, a, 0);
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
                t => panic!("dg-clif: Deref of {t:?}"),
            },
            Place::Field(i, n) => match peel(&self.place_ty(i)) {
                Ty::Adt(id) => match &prog.types[*id].kind {
                    TypeDefKind::Struct { fields, .. } => fields[*n].1.clone(),
                    _ => panic!("dg-clif: Field on enum"),
                },
                t => panic!("dg-clif: Field on {t:?}"),
            },
            Place::VariantField(i, v, n) => match peel(&self.place_ty(i)) {
                Ty::Adt(id) => match &prog.types[*id].kind {
                    TypeDefKind::Enum { variants } => variants[*v].1[*n].clone(),
                    _ => panic!("dg-clif: VariantField on struct"),
                },
                t => panic!("dg-clif: VariantField on {t:?}"),
            },
            Place::Index(i, _) | Place::IndexU(i, _) => match peel(&self.place_ty(i)) {
                Ty::List(e) | Ty::Array(e, _) => (**e).clone(),
                t => panic!("dg-clif: Index on {t:?}"),
            },
        }
    }

    fn place_addr(&mut self, p: &Place) -> R<(Value, Ty)> {
        match p {
            Place::Local(l) => Ok((self.slots[*l], self.f.locals[*l].ty.clone())),
            Place::Deref(i) => {
                let (a, t) = self.place_addr(i)?;
                let Ty::Ref(inner) = t else { unreachable!() };
                Ok((self.load_at(types::I64, a, 0), *inner))
            }
            Place::Field(i, n) => {
                let (a, t) = self.place_addr(i)?;
                let (a, t) = self.peel_addr(a, t);
                let Ty::Adt(id) = t else { unreachable!() };
                let off = self.cg.lay.adt(id).fields[*n];
                let ft = self.place_ty(p);
                let a = self.b.ins().iadd_imm_s(a, off as i64);
                Ok((a, ft))
            }
            Place::VariantField(i, v, n) => {
                let (a, t) = self.place_addr(i)?;
                let (a, t) = self.peel_addr(a, t);
                let Ty::Adt(id) = t else { unreachable!() };
                let off = self.cg.lay.adt(id).variants[*v][*n];
                let ft = self.place_ty(p);
                let a = self.b.ins().iadd_imm_s(a, off as i64);
                Ok((a, ft))
            }
            Place::Index(i, idx) | Place::IndexU(i, idx) => {
                let (a, t) = self.place_addr(i)?;
                let (a, t) = self.peel_addr(a, t);
                let (iv, it) = self.operand(idx)?;
                let (iv, it) = self.deref_all(iv, it);
                let mut ix = Self::sc(iv);
                if let Ty::Int(k) = it {
                    if k.bits() < 64 {
                        ix = if k.signed() {
                            self.b.ins().sextend(types::I64, ix)
                        } else {
                            self.b.ins().uextend(types::I64, ix)
                        };
                    }
                }
                let et = self.place_ty(p);
                let (esz, _) = self.cg.lay.size_align(&et);
                let (len, base) = match t {
                    Ty::Array(_, n) => (self.b.ins().iconst(types::I64, n as i64), a),
                    _ => {
                        let len = self.load_at(types::I64, a, 8);
                        (len, self.load_at(types::I64, a, 0))
                    }
                };
                if matches!(p, Place::Index(..)) {
                    let c = self
                        .b
                        .ins()
                        .icmp(IntCC::UnsignedGreaterThanOrEqual, ix, len);
                    self.panic_if(
                        c,
                        "dg_w_panic_index",
                        &[ix, len],
                        TrapCode::HEAP_OUT_OF_BOUNDS,
                    )?;
                }
                let off = self.b.ins().imul_imm_s(ix, esz as i64);
                Ok((self.b.ins().iadd(base, off), et))
            }
        }
    }

    fn konst(&mut self, c: &Const) -> R<(V, Ty)> {
        Ok(match c {
            Const::Int(v, k) => {
                let imm = if k.bits() == 64 {
                    *v as u64 as i64
                } else if k.signed() {
                    *v as i64
                } else {
                    (*v as u64 & ((1u64 << k.bits()) - 1)) as i64
                };
                (V::S(self.b.ins().iconst(int_ty(*k), imm)), Ty::Int(*k))
            }
            Const::Float(v, FloatTy::F32) => (
                V::S(self.b.ins().f32const(*v as f32)),
                Ty::Float(FloatTy::F32),
            ),
            Const::Float(v, FloatTy::F64) => {
                (V::S(self.b.ins().f64const(*v)), Ty::Float(FloatTy::F64))
            }
            Const::Bool(b) => (V::S(self.b.ins().iconst(types::I8, *b as i64)), Ty::Bool),
            Const::Char(c) => (V::S(self.b.ins().iconst(types::I32, *c as i64)), Ty::Char),
            Const::Str(s) => {
                let (p, n) = self.str_data(s)?;
                let a = self.tmp(24, 8);
                self.store_at(p, a, 0);
                self.store_at(n, a, 8);
                let z = self.b.ins().iconst(types::I64, 0);
                self.store_at(z, a, 16);
                (V::M(a), Ty::Str)
            }
        })
    }

    fn operand(&mut self, op: &Operand) -> R<(V, Ty)> {
        match op {
            Operand::Copy(p) => {
                let (a, t) = self.place_addr(p)?;
                Ok((self.load(&t, a), t))
            }
            Operand::Const(c) => self.konst(c),
        }
    }
    fn operand_val(&mut self, op: &Operand) -> R<(V, Ty)> {
        let (v, t) = self.operand(op)?;
        Ok(self.deref_all(v, t))
    }

    // ------------------------------------------------------------ wrappers

    /// Value as a wrapper argument: a `Ref` goes by value, anything else by pointer to a copy.
    fn abi_arg(&mut self, v: V, t: &Ty) -> Value {
        match (v, t) {
            (V::S(x), Ty::Ref(_)) => x,
            _ => self.spill(v, t),
        }
    }

    fn wrap_call(
        &mut self,
        op: WrapOp,
        args: &[(V, Ty)],
        ret: Ty,
        lead: &[Value],
        trail: &[Value],
    ) -> R<Option<V>> {
        let w = Wrap {
            op,
            args: args.iter().map(|(_, t)| t.clone()).collect(),
            ret: ret.clone(),
        };
        let name = w.name();
        self.cg.wraps.insert(name.clone(), w);
        let has_out = !matches!(ret, Ty::Unit | Ty::Never);
        let mut av = vec![];
        let out = if has_out {
            let o = self.tmp_for(&ret);
            av.push(o);
            Some(o)
        } else {
            None
        };
        av.extend_from_slice(lead);
        for (v, t) in args {
            av.push(self.abi_arg(*v, t));
        }
        av.extend_from_slice(trail);
        if op.takes_location() {
            av.push(self.loc_ptr()?);
        }
        self.call_import(&name, &av, None)?;
        Ok(out.map(|o| self.load(&ret, o)))
    }

    /// Wrapper over operands (raw, not dereferenced: the C side does its own `deref_all`).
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
                Ok((Some(V::S(a)), Ty::Ref(Box::new(t))))
            }
            Rvalue::Bin(op, a, b) => self.bin(*op, a, b),
            Rvalue::Un(op, a) => {
                let (v, t) = self.operand_val(a)?;
                match (op, &t) {
                    (UnOp::Not, _) => Ok((Some(V::S(self.b.ins().bxor_imm_s(Self::sc(v), 1))), t)),
                    (UnOp::Neg, Ty::Float(_)) => {
                        Ok((Some(V::S(self.b.ins().fneg(Self::sc(v)))), t))
                    }
                    (UnOp::Neg, Ty::Int(k)) => {
                        let x = Self::sc(v);
                        let z = self.b.ins().iconst(int_ty(*k), 0);
                        let r = self.checked(BinOp::Sub, *k, z, x)?;
                        Ok((Some(V::S(r)), t))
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
                if let V::S(x) = v {
                    if let Some(r) = self.checked_cast(x, &from, to)? {
                        return Ok((Some(V::S(r)), to.clone()));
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
                let mut av = vec![];
                let out = if scalar(&callee.ret).is_none()
                    && !matches!(callee.ret, Ty::Unit | Ty::Never)
                {
                    let o = self.tmp_for(&callee.ret);
                    av.push(o);
                    Some(o)
                } else {
                    None
                };
                for a in args {
                    let (v, t) = self.operand(a)?;
                    av.push(match v {
                        V::S(x) => x,
                        V::M(src) => {
                            let c = self.tmp_for(&t);
                            let (s, _) = self.cg.lay.size_align(&t);
                            self.copy_mem(c, src, s)?;
                            c
                        }
                    });
                }
                self.task_site(&callee.ret)?;
                self.bt_site()?;
                let id = self.cg.cfids[*fid].expect("reachable function declared");
                let fr = self.cg.m.declare_func_in_func(id, self.b.func);
                let inst = self.b.ins().call(fr, &av);
                let r = if let Some(o) = out {
                    Some(V::M(o))
                } else if scalar(&callee.ret).is_some() {
                    Some(V::S(self.b.inst_results(inst)[0]))
                } else {
                    None
                };
                Ok((r, callee.ret.clone()))
            }
            Rvalue::Builtin(b, args, ret) => {
                let wop = match b {
                    Builtin::ThreadScope => WrapOp::ThreadScope,
                    Builtin::ScopeSpawn => WrapOp::ScopeSpawn,
                    Builtin::TaskSpawn => WrapOp::TaskSpawn,
                    Builtin::JobStart => WrapOp::JobStart,
                    b => WrapOp::Builtin(*b),
                };
                if matches!(
                    b,
                    Builtin::ThreadScope | Builtin::ScopeSpawn | Builtin::JobStart
                ) {
                    self.bt_site()?;
                }
                let ops: Vec<&Operand> = args.iter().collect();
                let r = self.wrap_ops(wop, &ops, ret.clone())?;
                Ok((r, ret.clone()))
            }
            Rvalue::Struct(id, ops) => {
                let t = Ty::Adt(*id);
                let a = self.tmp_for(&t);
                let lay = self.cg.lay.adt(*id);
                if prog.types[*id].c_name.is_some() {
                    self.zero_mem(a, lay.size)?; // unlisted C fields and padding
                }
                for (n, op) in ops.iter().enumerate() {
                    let (v, ft) = self.operand(op)?;
                    let at = self.b.ins().iadd_imm_s(a, lay.fields[n] as i64);
                    self.store(&ft, at, v)?;
                }
                Ok((Some(V::M(a)), t))
            }
            Rvalue::Variant(id, v, ops) => {
                let t = Ty::Adt(*id);
                let a = self.tmp_for(&t);
                let lay = self.cg.lay.adt(*id);
                self.zero_mem(a, lay.size)?;
                let tag = self.b.ins().iconst(types::I32, *v as i64);
                self.store_at(tag, a, 0);
                for (n, op) in ops.iter().enumerate() {
                    let (x, ft) = self.operand(op)?;
                    let at = self
                        .b
                        .ins()
                        .iadd_imm_s(a, lay.variants[*v as usize][n] as i64);
                    self.store(&ft, at, x)?;
                }
                Ok((Some(V::M(a)), t))
            }
            Rvalue::List(elem, ops) => {
                let t = Ty::List(Box::new(elem.clone()));
                let a = self.tmp(24, 8);
                self.zero_mem(a, 24)?;
                let lref = Ty::Ref(Box::new(t.clone()));
                for op in ops {
                    let x = self.operand(op)?;
                    self.wrap_call(
                        WrapOp::Builtin(Builtin::ListPush),
                        &[(V::S(a), lref.clone()), x],
                        Ty::Unit,
                        &[],
                        &[],
                    )?;
                }
                Ok((Some(V::M(a)), t))
            }
            Rvalue::Dict(kt, vt, pairs) => {
                let t = Ty::Dict(Box::new(kt.clone()), Box::new(vt.clone()));
                let a = self.tmp(64, 8);
                self.zero_mem(a, 64)?;
                let dref = Ty::Ref(Box::new(t.clone()));
                for (k, v) in pairs {
                    let (kx, vx) = (self.operand(k)?, self.operand(v)?);
                    self.wrap_call(
                        WrapOp::Builtin(Builtin::DictInsert),
                        &[(V::S(a), dref.clone()), kx, vx],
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
                    let at = self.b.ins().iadd_imm_s(a, (n as u32 * esz) as i64);
                    self.store(&et, at, v)?;
                }
                Ok((Some(V::M(a)), t))
            }
            Rvalue::Clone(p) => {
                let (a, t) = self.place_addr(p)?;
                let (a, t) = self.peel_addr(a, t);
                if self.cg.pod(&t) {
                    let v = self.load(&t, a);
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
                    Some(V::S(self.load_at(types::I32, a, 0))),
                    Ty::Int(IntTy::U32),
                ))
            }
            Rvalue::Format(parts) => {
                let sb = self.tmp(24, 8);
                let at = self.loc_ptr()?;
                self.call_import("dg_w_sb_init", &[sb, at], None)?;
                for part in parts {
                    match part {
                        FmtPart::Lit(s) => {
                            if !s.is_empty() {
                                let (p, n) = self.str_data(s)?;
                                self.call_import("dg_w_sb_lit", &[sb, p, n], None)?;
                            }
                        }
                        FmtPart::Val(op, _)
                        | FmtPart::Spec(op, _, _)
                        | FmtPart::SpecDyn(op, _, _, _, _) => {
                            let (v, t) = self.operand_val(op)?;
                            if matches!(t, Ty::Unit | Ty::Never) {
                                continue;
                            }
                            let mut trail = vec![];
                            let (spec, wd, pd) = match part {
                                FmtPart::Spec(_, _, sp) => (Some(sp), None, None),
                                FmtPart::SpecDyn(_, _, sp, w, p) => {
                                    (Some(sp), w.as_ref(), p.as_ref())
                                }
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
                                let c32 = |s: &mut Self, x: i64| s.b.ins().iconst(types::I32, x);
                                trail.push(c32(self, sp.fill as i64));
                                trail.push(c32(self, align));
                                trail.push(c32(self, zero as i64));
                                let width = match wd {
                                    Some(w) => Self::sc(self.operand_val(w)?.0),
                                    None => self.b.ins().iconst(types::I64, sp.width as i64),
                                };
                                trail.push(width);
                                trail.push(c32(self, sp.kind.map_or(0, |k| k as i64)));
                                let prec = match pd {
                                    Some(p) => {
                                        let x = Self::sc(self.operand_val(p)?.0);
                                        self.b.ins().ireduce(types::I32, x)
                                    }
                                    None => c32(self, sp.precision.map_or(-1, |p| p as i64)),
                                };
                                trail.push(prec);
                                WrapOp::FmtSpec
                            } else {
                                WrapOp::FmtVal
                            };
                            self.wrap_call(wop, &[(v, t)], Ty::Unit, &[sb], &trail)?;
                        }
                    }
                }
                let out = self.tmp(24, 8);
                self.call_import("dg_w_sb_finish", &[out, sb], None)?;
                Ok((Some(V::M(out)), Ty::Str))
            }
            Rvalue::Zero(t) => {
                if let Some(ct) = scalar(t) {
                    let z = match ct {
                        types::F32 => self.b.ins().f32const(0.0),
                        types::F64 => self.b.ins().f64const(0.0),
                        _ => self.b.ins().iconst(ct, 0),
                    };
                    return Ok((Some(V::S(z)), t.clone()));
                }
                let a = self.tmp_for(t);
                let (s, _) = self.cg.lay.size_align(t);
                self.zero_mem(a, s)?;
                Ok((Some(V::M(a)), t.clone()))
            }
            Rvalue::Closure(fid, caps) => {
                let callee = &prog.funcs[*fid];
                let env = if caps.is_empty() {
                    self.b.ins().iconst(types::I64, 0)
                } else {
                    self.tmp(8 * caps.len() as u32, 8)
                };
                for (n, c) in caps.iter().enumerate() {
                    let (v, _) = self.operand(c)?;
                    self.store_at(Self::sc(v), env, 8 * n as u32);
                }
                let stub = self.cg.stub(*fid)?;
                let fr = self.cg.m.declare_func_in_func(stub, self.b.func);
                let code = self.b.ins().func_addr(types::I64, fr);
                let a = self.tmp(24, 8);
                self.store_at(code, a, 0);
                self.store_at(env, a, 8);
                let n = self.b.ins().iconst(types::I64, caps.len() as i64);
                self.store_at(n, a, 16);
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
                        self.load_at(types::I64, fa, 0),
                        self.load_at(types::I64, fa, 8),
                    ),
                    (Ty::Clo(_, ret), V::S(c)) => (
                        ret,
                        self.load_at(types::I64, c, CLO_CODE),
                        self.load_at(types::I64, c, CLO_ENV),
                    ),
                    _ => return Err(unsupported("CallFn trên giá trị không phải closure")),
                };
                let argv = self.tmp(8 * args.len() as u32, 8);
                for (n, a) in args.iter().enumerate() {
                    let (v, t) = self.operand(a)?;
                    let p = match v {
                        V::S(_) => self.spill(v, &t),
                        V::M(src) => {
                            let c = self.tmp_for(&t);
                            let (s, _) = self.cg.lay.size_align(&t);
                            self.copy_mem(c, src, s)?;
                            c
                        }
                    };
                    self.store_at(p, argv, 8 * n as u32);
                }
                let out = if matches!(*ret, Ty::Unit | Ty::Never) {
                    self.b.ins().iconst(types::I64, 0)
                } else {
                    self.tmp_for(&ret)
                };
                let mut sig = Signature::new(self.cg.cc);
                (0..3).for_each(|_| sig.params.push(AbiParam::new(types::I64)));
                let sr = self.b.import_signature(sig);
                self.task_site(&ret)?;
                self.bt_site()?;
                self.b.ins().call_indirect(sr, code, &[env, out, argv]);
                let r = if matches!(*ret, Ty::Unit | Ty::Never) {
                    None
                } else {
                    Some(self.load(&ret, out))
                };
                Ok((r, *ret))
            }
            Rvalue::CloView(c) => {
                let (cv, ct) = self.operand_val(c)?;
                let (V::S(c), Ty::Clo(ps, r)) = (cv, ct) else {
                    return Err(unsupported("CloView trên giá trị không phải Clo"));
                };
                let a = self.tmp(24, 8);
                for (src, dst) in [(CLO_CODE, 0), (CLO_ENV, 8), (CLO_ENVN, 16)] {
                    let v = self.load_at(types::I64, c, src);
                    self.store_at(v, a, dst);
                }
                Ok((Some(V::M(a)), Ty::Fn(ps, r)))
            }
            Rvalue::CloNew(fid, caps) => {
                let callee = &prog.funcs[*fid];
                let stub = self.cg.stub(*fid)?;
                let fr = self.cg.m.declare_func_in_func(stub, self.b.func);
                let code = self.b.ins().func_addr(types::I64, fr);
                let mut args = vec![];
                for c in caps {
                    args.push(self.operand(c)?);
                }
                let ps = callee.params.iter().map(|&l| callee.locals[l].ty.clone());
                let ct = Ty::Clo(ps.collect(), Box::new(callee.ret.clone()));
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

    fn bin(&mut self, op: BinOp, a: &Operand, b: &Operand) -> R<(Option<V>, Ty)> {
        let ((x, t), (y, _)) = (self.operand_val(a)?, self.operand_val(b)?);
        let is_cmp = matches!(
            op,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        );
        let res_ty = if is_cmp { Ty::Bool } else { t.clone() };
        let wrapped = |s: &mut Self| -> R<(Option<V>, Ty)> {
            let r = s.wrap_call(
                WrapOp::Bin(op),
                &[(x, t.clone()), (y, t.clone())],
                res_ty.clone(),
                &[],
                &[],
            )?;
            Ok((r, res_ty.clone()))
        };
        let (xv, yv) = match (x, y) {
            (V::S(x), V::S(y)) => (x, y),
            _ => return wrapped(self), // str
        };
        let ins = |_: &mut Self, r: Value| Ok((Some(V::S(r)), res_ty.clone()));
        match &t {
            Ty::Float(_) => {
                let cc = match op {
                    BinOp::Eq => Some(FloatCC::Equal),
                    BinOp::Ne => Some(FloatCC::NotEqual),
                    BinOp::Lt => Some(FloatCC::LessThan),
                    BinOp::Le => Some(FloatCC::LessThanOrEqual),
                    BinOp::Gt => Some(FloatCC::GreaterThan),
                    BinOp::Ge => Some(FloatCC::GreaterThanOrEqual),
                    _ => None,
                };
                if let Some(cc) = cc {
                    let r = self.b.ins().fcmp(cc, xv, yv);
                    return ins(self, r);
                }
                let r = match op {
                    BinOp::Add => self.b.ins().fadd(xv, yv),
                    BinOp::Sub => self.b.ins().fsub(xv, yv),
                    BinOp::Mul => self.b.ins().fmul(xv, yv),
                    BinOp::Div => self.b.ins().fdiv(xv, yv),
                    _ => return wrapped(self), // Mod
                };
                ins(self, r)
            }
            Ty::Int(_) | Ty::Bool | Ty::Char | Ty::Ptr(_) | Ty::CFn(..) => {
                let signed = matches!(&t, Ty::Int(k) if k.signed());
                let cc = match (op, signed) {
                    (BinOp::Eq, _) => Some(IntCC::Equal),
                    (BinOp::Ne, _) => Some(IntCC::NotEqual),
                    (BinOp::Lt, true) => Some(IntCC::SignedLessThan),
                    (BinOp::Le, true) => Some(IntCC::SignedLessThanOrEqual),
                    (BinOp::Gt, true) => Some(IntCC::SignedGreaterThan),
                    (BinOp::Ge, true) => Some(IntCC::SignedGreaterThanOrEqual),
                    (BinOp::Lt, false) => Some(IntCC::UnsignedLessThan),
                    (BinOp::Le, false) => Some(IntCC::UnsignedLessThanOrEqual),
                    (BinOp::Gt, false) => Some(IntCC::UnsignedGreaterThan),
                    (BinOp::Ge, false) => Some(IntCC::UnsignedGreaterThanOrEqual),
                    _ => None,
                };
                if let Some(cc) = cc {
                    let r = self.b.ins().icmp(cc, xv, yv);
                    return ins(self, r);
                }
                if let (Ty::Int(k), BinOp::Add | BinOp::Sub | BinOp::Mul) = (&t, op) {
                    let r = self.checked(op, *k, xv, yv)?;
                    return ins(self, r);
                }
                if let Ty::Int(k) = &t {
                    let same = self.b.func.dfg.value_type(xv) == self.b.func.dfg.value_type(yv);
                    let r = match op {
                        BinOp::Div | BinOp::Mod => Some(self.divmod(op, *k, xv, yv)?),
                        BinOp::Shl | BinOp::Shr if same => Some(self.shift(op, *k, xv, yv)?),
                        _ => None,
                    };
                    if let Some(r) = r {
                        return ins(self, r);
                    }
                }
                let r = match op {
                    BinOp::BitAnd => self.b.ins().band(xv, yv),
                    BinOp::BitOr => self.b.ins().bor(xv, yv),
                    BinOp::BitXor => self.b.ins().bxor(xv, yv),
                    BinOp::WrapAdd => self.b.ins().iadd(xv, yv),
                    BinOp::WrapSub => self.b.ins().isub(xv, yv),
                    BinOp::WrapMul => self.b.ins().imul(xv, yv),
                    _ => return wrapped(self),
                };
                ins(self, r)
            }
            _ => wrapped(self),
        }
    }

    // ------------------------------------------------------------ statements

    fn jump(&mut self, to: Block) {
        self.b.ins().jump(to, &[]);
        self.term = true;
    }
    fn start(&mut self, blk: Block) {
        self.b.switch_to_block(blk);
        self.term = false;
    }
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
                    panic!("dg-clif: SetLoc needs a str literal")
                };
                self.loc = Some(s.clone());
            }
            Stmt::Assign(place, rv) => {
                let (v, _) = self.rvalue_consuming_temps(rv)?;
                let (a, t) = self.place_addr(place)?;
                if let Some(v) = v {
                    self.store(&t, a, v)?;
                }
            }
            Stmt::Eval(rv) => {
                self.rvalue_consuming_temps(rv)?;
            }
            Stmt::Drop(place) => {
                let (a, t) = self.place_addr(place)?;
                if !self.cg.pod(&t) {
                    let r = Ty::Ref(Box::new(t));
                    self.wrap_call(WrapOp::Drop, &[(V::S(a), r)], Ty::Unit, &[], &[])?;
                }
            }
            Stmt::If { cond, then, els } => {
                let (c, _) = self.operand_val(cond)?;
                let (t, e, m) = (
                    self.b.create_block(),
                    self.b.create_block(),
                    self.b.create_block(),
                );
                self.b.ins().brif(Self::sc(c), t, &[], e, &[]);
                self.start(t);
                self.block(then)?;
                if !self.term {
                    self.jump(m);
                }
                self.start(e);
                self.block(els)?;
                if !self.term {
                    self.jump(m);
                }
                self.start(m);
            }
            Stmt::Contract(..) => unreachable!("dg_ir::contract::flatten runs first"),
            Stmt::Loop(body) => {
                let (h, x) = (self.b.create_block(), self.b.create_block());
                self.jump(h);
                self.start(h);
                self.loops.push((h, x));
                self.block(body)?;
                self.loops.pop();
                if !self.term {
                    self.jump(h);
                }
                self.start(x);
            }
            Stmt::Break => {
                let x = self.loops.last().expect("Break inside Loop").1;
                self.jump(x);
            }
            Stmt::Continue => {
                let h = self.loops.last().expect("Continue inside Loop").0;
                self.jump(h);
            }
            Stmt::Return(None) => {
                self.leave()?;
                self.b.ins().return_(&[]);
                self.term = true;
            }
            Stmt::Return(Some(op)) => {
                let (v, t) = self.operand(op)?;
                match v {
                    V::S(x) => {
                        self.leave()?;
                        self.b.ins().return_(&[x]);
                    }
                    V::M(src) => {
                        let dst = self.ret_ptr.expect("aggregate return pointer");
                        let (s, _) = self.cg.lay.size_align(&t);
                        self.copy_mem(dst, src, s)?;
                        self.leave()?;
                        self.b.ins().return_(&[]);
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
                let tag = self.load_at(types::I32, a, 0);
                let m = self.b.create_block();
                for (tg, body) in cases {
                    let (cb, nb) = (self.b.create_block(), self.b.create_block());
                    let c = self.b.ins().icmp_imm_s(IntCC::Equal, tag, *tg as i64);
                    self.b.ins().brif(c, cb, &[], nb, &[]);
                    self.start(cb);
                    self.block(body)?;
                    if !self.term {
                        self.jump(m);
                    }
                    self.start(nb);
                }
                self.block(default)?;
                if !self.term {
                    self.jump(m);
                }
                self.start(m);
            }
        }
        Ok(())
    }
}

fn compile_func(
    cg: &mut Cg,
    fid: FuncId,
    ctx: &mut Context,
    fbc: &mut FunctionBuilderContext,
) -> R<()> {
    let p = cg.p;
    let f = &p.funcs[fid];
    ctx.clear();
    ctx.func.signature = cg.user_sig(f);
    let fc = cg.m.isa().frontend_config();
    let mut b = FunctionBuilder::new(&mut ctx.func, fbc);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let params: Vec<Value> = b.block_params(entry).to_vec();
    let mut fx = Fx {
        cg,
        b,
        f,
        slots: vec![],
        frame: None,
        temps: HashSet::new(),
        ret_ptr: None,
        loops: vec![],
        term: false,
        loc: None,
    };
    let mut pi = 0;
    if scalar(&f.ret).is_none() && !matches!(f.ret, Ty::Unit | Ty::Never) {
        fx.ret_ptr = Some(params[0]);
        pi = 1;
    }
    let env = (!f.captures.is_empty()).then(|| {
        pi += 1;
        params[pi - 1]
    });
    for l in &f.locals {
        let a = fx.tmp_for(&l.ty);
        fx.slots.push(a);
    }
    for (i, l) in f.locals.iter().enumerate() {
        if let Some(n) = f.params.iter().position(|&p| p == i) {
            let v = params[pi + n];
            if scalar(&l.ty).is_some() {
                fx.store_at(v, fx.slots[i], 0);
            } else {
                let (s, _) = fx.cg.lay.size_align(&l.ty);
                fx.copy_mem(fx.slots[i], v, s)?;
            }
        } else {
            let (s, _) = fx.cg.lay.size_align(&l.ty);
            fx.zero_mem(fx.slots[i], s)?;
        }
    }
    for (n, &c) in f.captures.iter().enumerate() {
        let v = fx.load_at(types::I64, env.expect("env param"), 8 * n as u32);
        fx.store_at(v, fx.slots[c], 0);
    }
    let mut name = f.name.clone().into_bytes();
    name.push(0);
    let np = fx.data_ptr(name)?;
    fx.call_import("dg_bt_enter", &[np], None)?;
    if let Some(cleanup) = fx.cg.cleanup.remove(&fid) {
        fx.enter_cleanup_frame(&cleanup.slots)?;
        fx.temps = cleanup.temps;
    }
    fx.block(&f.body)?;
    if !fx.term {
        if f.ret == Ty::Unit {
            fx.leave()?;
            fx.b.ins().return_(&[]);
        } else {
            fx.call_import("dg_w_panic_unreachable", &[], None)?;
            fx.b.ins().trap(TrapCode::INTEGER_OVERFLOW);
        }
    }
    fx.b.seal_all_blocks();
    fx.b.finalize(fc);
    Ok(())
}

/// `void stub(env, ret, argv)`: unpack `argv[i]` (pointer to argument `i`), call the function in
/// the own convention, store the result through `ret`.
fn define_stub(
    cg: &mut Cg,
    fid: FuncId,
    id: CFuncId,
    ctx: &mut Context,
    fbc: &mut FunctionBuilderContext,
) -> R<()> {
    let f = &cg.p.funcs[fid];
    ctx.clear();
    ctx.func.signature = cg.m.declarations().get_function_decl(id).signature.clone();
    let fc = cg.m.isa().frontend_config();
    let mut b = FunctionBuilder::new(&mut ctx.func, fbc);
    let e = b.create_block();
    b.append_block_params_for_function_params(e);
    b.switch_to_block(e);
    let (env, ret, argv) = (
        b.block_params(e)[0],
        b.block_params(e)[1],
        b.block_params(e)[2],
    );
    let mut av = vec![];
    let ret_scalar = scalar(&f.ret);
    if ret_scalar.is_none() && !matches!(f.ret, Ty::Unit | Ty::Never) {
        av.push(ret);
    }
    if !f.captures.is_empty() {
        av.push(env);
    }
    for (n, &l) in f.params.iter().enumerate() {
        let p = b
            .ins()
            .load(types::I64, MemFlagsData::new(), argv, 8 * n as i32);
        av.push(match scalar(&f.locals[l].ty) {
            Some(t) => b.ins().load(t, MemFlagsData::new(), p, 0),
            None => p,
        });
    }
    let callee =
        cg.m.declare_func_in_func(cg.cfids[fid].expect("closure target compiled"), b.func);
    let inst = b.ins().call(callee, &av);
    if ret_scalar.is_some() {
        let r = b.inst_results(inst)[0];
        b.ins().store(MemFlagsData::new(), r, ret, 0);
    }
    b.ins().return_(&[]);
    b.seal_all_blocks();
    b.finalize(fc);
    cg.m.define_function(id, ctx)
        .map_err(|e| format!("cranelift: {e:?}"))?;
    Ok(())
}

/// The subset checks shared with the LLVM IR backend (`dg-llvm`): `Err("chưa hỗ trợ: …")` when the
/// program must stay on the C backend; else the reachable functions and the `CFnPtr` targets.
pub fn supported(p: &Program) -> R<(Vec<FuncId>, Vec<bool>)> {
    let (funcs, cbs) = reachable(p);
    let mut seen = vec![];
    for &fid in &funcs {
        let f = &p.funcs[fid];
        if f.extern_c.is_some() {
            if f.c_varargs
                && f.params
                    .iter()
                    .any(|&l| matches!(f.locals[l].ty, Ty::Fn(..)))
            {
                return Err(unsupported("hàm C nhận closure"));
            }
            continue;
        }
        check_ty(p, &f.ret, &mut seen)?;
        for l in &f.locals {
            check_ty(p, &l.ty, &mut seen)?;
        }
    }
    Ok((funcs, cbs))
}

pub fn compile(p: &Program, target: Target) -> Result<Compiled, String> {
    let (funcs, cbs) = supported(p)?;

    let triple: target_lexicon::Triple = match target {
        Target::WindowsX64 => "x86_64-pc-windows-msvc",
        Target::LinuxX64 => "x86_64-unknown-linux-gnu",
        Target::LinuxArm64 => "aarch64-unknown-linux-gnu",
        Target::MacosX64 => "x86_64-apple-macosx",
        Target::MacosArm64 => "aarch64-apple-macosx",
    }
    .parse()
    .map_err(|e| format!("{e}"))?;
    let mut fl = settings::builder();
    for (k, v) in [
        ("opt_level", "none"),
        (
            "is_pic",
            if target != Target::WindowsX64 {
                "true"
            } else {
                "false"
            },
        ),
        ("probestack_strategy", "inline"),
        ("enable_probestack", "true"),
    ] {
        fl.set(k, v).map_err(|e| e.to_string())?;
    }
    let isa = isa::lookup(triple)
        .map_err(|e| e.to_string())?
        .finish(settings::Flags::new(fl))
        .map_err(|e| e.to_string())?;
    let cc = isa.default_call_conv();
    let ob =
        ObjectBuilder::new(isa, "dungeon", default_libcall_names()).map_err(|e| e.to_string())?;
    let m = ObjectModule::new(ob);
    let mut cg = Cg {
        p,
        m,
        lay: Layouts::new(p),
        cc,
        cfids: vec![None; p.funcs.len()],
        imports: HashMap::new(),
        strs: HashMap::new(),
        wraps: BTreeMap::new(),
        stubs: BTreeMap::new(),
        cleanup: dg_cgen::cleanup_frames(p),
    };
    for &fid in &funcs {
        let f = &p.funcs[fid];
        if f.extern_c.is_some() {
            continue;
        }
        let sig = cg.user_sig(f);
        // A `CFnPtr` target keeps its all-scalar C-ABI signature under an exported name.
        let (name, link) = if cbs[fid] {
            (format!("dg_clifcb{fid}"), Linkage::Hidden)
        } else {
            (format!("dg_u{fid}"), Linkage::Local)
        };
        let id =
            cg.m.declare_function(&name, link, &sig)
                .map_err(|e| e.to_string())?;
        cg.cfids[fid] = Some(id);
    }
    let mut ctx = Context::new();
    let mut fbc = FunctionBuilderContext::new();
    for &fid in &funcs {
        let Some(id) = cg.cfids[fid] else { continue };
        compile_func(&mut cg, fid, &mut ctx, &mut fbc)
            .map_err(|e| format!("{e} (hàm `{}`)", p.funcs[fid].name))?;
        cg.m.define_function(id, &mut ctx)
            .map_err(|e| format!("cranelift: {e:?}"))?;
    }
    let stubs: Vec<(FuncId, CFuncId)> = cg.stubs.iter().map(|(f, i)| (*f, *i)).collect();
    for (fid, id) in stubs {
        define_stub(&mut cg, fid, id, &mut ctx, &mut fbc)?;
    }
    if p.exports.is_empty() {
        define_entry(&mut cg, &mut ctx, &mut fbc)?;
    }
    let wraps = cg.wraps.values().cloned().collect();
    let object = cg.m.finish().emit().map_err(|e| e.to_string())?;
    Ok(Compiled { object, wraps })
}

/// dg_clif_entry: the symbol the helper unit's `main` calls (test mode: `(i32 index)`).
fn define_entry(cg: &mut Cg, ctx: &mut Context, fbc: &mut FunctionBuilderContext) -> R<()> {
    let p = cg.p;
    let mut sig = Signature::new(cg.cc);
    if !p.tests.is_empty() {
        sig.params.push(AbiParam::new(types::I32));
    }
    let id =
        cg.m.declare_function("dg_clif_entry", Linkage::Hidden, &sig)
            .map_err(|e| e.to_string())?;
    ctx.clear();
    ctx.func.signature = sig;
    {
        let mut b = FunctionBuilder::new(&mut ctx.func, fbc);
        let e = b.create_block();
        b.append_block_params_for_function_params(e);
        b.switch_to_block(e);
        if p.tests.is_empty() {
            let callee =
                cg.m.declare_func_in_func(cg.cfids[p.entry].expect("entry"), b.func);
            b.ins().call(callee, &[]);
        } else {
            let idx = b.block_params(e)[0];
            let done = b.create_block();
            for (n, (_, fid)) in p.tests.iter().enumerate() {
                let (run, next) = (b.create_block(), b.create_block());
                let c = b.ins().icmp_imm_s(IntCC::Equal, idx, n as i64);
                b.ins().brif(c, run, &[], next, &[]);
                b.switch_to_block(run);
                let callee =
                    cg.m.declare_func_in_func(cg.cfids[*fid].expect("test"), b.func);
                b.ins().call(callee, &[]);
                b.ins().jump(done, &[]);
                b.switch_to_block(next);
            }
            b.ins().jump(done, &[]);
            b.switch_to_block(done);
        }
        b.ins().return_(&[]);
        b.seal_all_blocks();
        b.finalize(cg.m.isa().frontend_config());
    }
    cg.m.define_function(id, ctx)
        .map_err(|e| format!("cranelift: {e:?}"))?;
    let _ = FuncOrDataId::Func(id);
    Ok(())
}
