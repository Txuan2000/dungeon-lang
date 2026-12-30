//! Support for the Cranelift debug backend (`dg-clif`): C-layout computation, the wrapper
//! vocabulary shared with it, and the helper-unit pieces of `emit`.
//!
//! Wrapper convention (both sides): `void dg_w_<op>_<arg keys>_<ret key>([T* out,] [dg_sb* sb,]
//! args..., [spec scalars])`. `out` exists unless the result is Unit/Never. An argument whose type
//! is `Ref(..)` is passed as that pointer value; any other argument is passed as a pointer to a
//! copy of the value. So no struct, bool or small int ever crosses the C ABI by value.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrapOp {
    Builtin(Builtin),
    Bin(BinOp),
    Un(UnOp),
    /// `ret` is the target type; `args[0]` the (dereferenced) source type.
    Cast,
    /// Extern runtime function (`extern_c`, not `c_abi`); args = its param local types.
    Call(FuncId),
    /// `args = [T]` (dereferenced); deep copy into `out`.
    Clone,
    /// `args = [Ref(T)]`: drop the value behind the pointer (zeroes it).
    Drop,
    /// `(sb, v)` top-level display of `args = [T]`.
    FmtVal,
    /// `(sb, v, fill, align, zero, width, kind, prec)`: `{x:spec}` of `args = [T]`.
    FmtSpec,
    /// `ret = CFn(..)`, no args: the address of a C-ABI callback that forwards to the Cranelift
    /// function `dg_clifcb<id>` (same panic-catching shell as the C backend's `dg_cb<id>`).
    CFnPtr(FuncId),
    /// `args = [CFn(..), params..]`: an indirect call through a C function pointer.
    CallCFn,
    /// `args = [Fn([Scope], R)]`: closure code is `void code(env, ret, argv)` (see dg-clif).
    ThreadScope,
    /// `args = [Scope, Fn([], R)]`, `ret = JoinHandle(R)`.
    ScopeSpawn,
    /// `args = [Clo([], bool)]`: like `ScopeSpawn`, the code pointer is a Cranelift stub.
    TaskSpawn,
    JobStart,
    /// `args` = the captured value types (moved in), `ret = Clo(..)`; the C wrapper takes the
    /// address of the Cranelift stub (`void(env, ret, argv)`) as its first parameter after `out`.
    CloNew(FuncId),
}

pub const FRAME_SIZE: u32 = 24;

pub(super) const CLEANUP_FRAME_FUNCS: &str = "static DG_COLD void dg_fr_drop_pairs(void** s) { for (; s[0]; s += 2) ((void (*)(void*))s[0])(s[1]); }
_Static_assert(sizeof(dg_frame) == 24 && _Alignof(dg_frame) == 8, \"dg-clif layout: frame\");
void dg_w_fr_enter(dg_frame* f, void** pairs) { f->prev = dg_fr_top; f->drop = dg_fr_drop_pairs; f->slots = pairs; dg_fr_top = f; }
void dg_w_fr_leave(dg_frame* f) { dg_fr_top = f->prev; }
";

#[derive(Clone, Debug)]
pub struct Wrap {
    pub op: WrapOp,
    pub args: Vec<Ty>,
    pub ret: Ty,
}

/// Whether dg-clif keeps a value of this type in a register (`scalar` there); everything else
/// lives in memory and goes by pointer.
pub fn clif_scalar(t: &Ty) -> bool {
    !matches!(
        t,
        Ty::Unit
            | Ty::Never
            | Ty::Str
            | Ty::List(_)
            | Ty::Dict(..)
            | Ty::Adt(_)
            | Ty::Array(..)
            | Ty::Fn(..)
    )
}

/// Structural, interning-independent type name (stable under unrelated edits).
pub fn tkey(t: &Ty) -> String {
    match t {
        Ty::Unit => "unit".into(),
        Ty::Never => "never".into(),
        Ty::Bool => "bool".into(),
        Ty::Char => "char".into(),
        Ty::Int(k) => int_key(*k).into(),
        Ty::Float(FloatTy::F32) => "f32".into(),
        Ty::Float(FloatTy::F64) => "f64".into(),
        Ty::Str => "str".into(),
        Ty::List(e) => format!("L_{}_E", tkey(e)),
        Ty::Dict(k, v) => format!("D_{}_{}_E", tkey(k), tkey(v)),
        Ty::Adt(i) => format!("t{i}"),
        Ty::Ref(i) => format!("R_{}_E", tkey(i)),
        Ty::Array(e, n) => format!("A{n}_{}_E", tkey(e)),
        Ty::Ptr(i) => format!("P_{}_E", tkey(i)),
        Ty::Scope => "scope".into(),
        Ty::JoinHandle(i) => format!("J_{}_E", tkey(i)),
        Ty::Sender(i) => format!("S_{}_E", tkey(i)),
        Ty::Receiver(i) => format!("Rx_{}_E", tkey(i)),
        Ty::Rc(i, a) => format!("{}_{}_E", if *a { "Arc" } else { "Rc" }, tkey(i)),
        Ty::Weak(i) => format!("Weak_{}_E", tkey(i)),
        Ty::Fn(ps, r) | Ty::CFn(ps, r) | Ty::Clo(ps, r) => {
            let k = match t {
                Ty::Fn(..) => "F",
                Ty::Clo(..) => "K",
                _ => "C",
            };
            let ps: Vec<String> = ps.iter().map(tkey).collect();
            format!("{k}_{}_{}_E", ps.join("_"), tkey(r))
        }
        #[allow(unreachable_patterns)] // IR types added by concurrent work
        other => format!("x{}", sanitize(&format!("{other:?}"))),
    }
}

impl WrapOp {
    pub fn takes_location(self) -> bool {
        matches!(
            self,
            Self::Builtin(_)
                | Self::Bin(_)
                | Self::Un(_)
                | Self::Cast
                | Self::Call(_)
                | Self::CallCFn
                | Self::Clone
                | Self::CloNew(_)
                | Self::ScopeSpawn
                | Self::TaskSpawn
                | Self::JobStart
        )
    }
}

impl Wrap {
    pub fn name(&self) -> String {
        let a: Vec<String> = self.args.iter().map(tkey).collect();
        format!(
            "dg_w_{}_{}_{}",
            sanitize(&format!("{:?}", self.op)),
            a.join("__"),
            tkey(&self.ret)
        )
    }
}

#[derive(Clone, Debug)]
pub struct AdtLayout {
    pub size: u32,
    pub align: u32,
    /// Struct: field offsets.
    pub fields: Vec<u32>,
    /// Enum: per variant, absolute payload field offsets (tag is a u32 at 0).
    pub variants: Vec<Vec<u32>>,
}

fn round_up(n: u32, a: u32) -> u32 {
    n.div_ceil(a) * a
}

/// C layout (x86-64 Windows and SysV agree on every type used here).
pub struct Layouts<'a> {
    p: &'a Program,
    adts: HashMap<TypeId, AdtLayout>,
}

impl<'a> Layouts<'a> {
    pub fn new(p: &'a Program) -> Self {
        Layouts {
            p,
            adts: HashMap::new(),
        }
    }

    /// Whether `t` (recursively, by value) has a layout this module knows.
    pub fn laid_out(&self, t: &Ty) -> bool {
        match t {
            Ty::Adt(id) => {
                let td = &self.p.types[*id];
                // A C struct without fields is opaque: only ever behind a `Ptr`.
                (td.c_name.is_none() || !field_tys(td).is_empty())
                    && field_tys(td).iter().all(|t| self.laid_out(t))
            }
            Ty::Array(e, _) => self.laid_out(e),
            _ => true,
        }
    }

    pub fn size_align(&mut self, t: &Ty) -> (u32, u32) {
        match t {
            Ty::Unit | Ty::Never => (0, 1),
            Ty::Bool => (1, 1),
            Ty::Char => (4, 4),
            Ty::Int(k) => (k.bits() / 8, k.bits() / 8),
            Ty::Float(FloatTy::F32) => (4, 4),
            Ty::Float(FloatTy::F64) => (8, 8),
            Ty::Str | Ty::List(_) => (24, 8),
            Ty::Dict(..) => (64, 8),
            Ty::Ref(_)
            | Ty::Ptr(_)
            | Ty::CFn(..)
            | Ty::Scope
            | Ty::JoinHandle(_)
            | Ty::Sender(_)
            | Ty::Receiver(_)
            | Ty::Rc(..)
            | Ty::Weak(_)
            | Ty::Clo(..) => (8, 8),
            Ty::Fn(..) => (24, 8), // dg_fn { code, env, envn }
            Ty::Array(e, n) => {
                let (s, a) = self.size_align(e);
                (s * n, a)
            }
            Ty::Adt(id) => {
                let l = self.adt(*id);
                (l.size, l.align)
            }
            #[allow(unreachable_patterns)] // IR types added by concurrent work
            other => panic!("dg-cgen: no layout for {other:?}"),
        }
    }

    /// Fields laid out in order: (offsets, size, align) of a C struct of `tys`.
    fn seq(&mut self, tys: &[&Ty]) -> (Vec<u32>, u32, u32) {
        let (mut off, mut al) = (0, 1);
        let mut offs = vec![];
        for t in tys {
            let (s, a) = self.size_align(t);
            off = round_up(off, a);
            offs.push(off);
            off += s;
            al = al.max(a);
        }
        if tys.is_empty() {
            return (offs, 1, 1); // `uint8_t dg_empty`
        }
        (offs, round_up(off, al), al)
    }

    pub fn adt(&mut self, id: TypeId) -> AdtLayout {
        if let Some(l) = self.adts.get(&id) {
            return l.clone();
        }
        let p = self.p;
        let l = match &p.types[id].kind {
            TypeDefKind::Struct { fields, .. } if p.types[id].c_union => {
                let (mut size, mut align) = (0, 1);
                for (_, t) in fields {
                    let (s, a) = self.size_align(t);
                    size = size.max(s);
                    align = align.max(a);
                }
                AdtLayout {
                    size: round_up(size, align),
                    align,
                    fields: vec![0; fields.len()],
                    variants: vec![],
                }
            }
            TypeDefKind::Struct { fields, .. } => {
                let tys: Vec<&Ty> = fields.iter().map(|(_, t)| t).collect();
                let (fields, size, align) = self.seq(&tys);
                AdtLayout {
                    size,
                    align,
                    fields,
                    variants: vec![],
                }
            }
            TypeDefKind::Enum { variants } => {
                let mut inner = vec![];
                let (mut usize_, mut ual) = (0, 1);
                for (_, ts) in variants {
                    let tys: Vec<&Ty> = ts.iter().collect();
                    let (offs, s, a) = self.seq(&tys);
                    if !ts.is_empty() {
                        usize_ = usize_.max(s);
                        ual = ual.max(a);
                    }
                    inner.push(offs);
                }
                if variants.iter().all(|(_, ts)| ts.is_empty()) {
                    AdtLayout {
                        size: 4,
                        align: 4,
                        fields: vec![],
                        variants: inner,
                    }
                } else {
                    let uoff = round_up(4, ual);
                    let align = ual.max(4);
                    let size = round_up(uoff + round_up(usize_, ual), align);
                    for v in &mut inner {
                        for o in v.iter_mut() {
                            *o += uoff;
                        }
                    }
                    AdtLayout {
                        size,
                        align,
                        fields: vec![],
                        variants: inner,
                    }
                }
            }
        };
        self.adts.insert(id, l.clone());
        l
    }
}

struct ClifTarget {
    decl: String,
    ret: String,
    params: String,
    call: String,
    void: bool,
}

impl Gen<'_> {
    /// Intern every type the helper unit may need, in a canonical (name-sorted) order so the
    /// generated text depends on the set of types only, not on where they occur.
    pub(super) fn intern_all(&mut self, ws: &[Wrap]) {
        let mut tys: BTreeMap<String, Ty> = BTreeMap::new();
        let mut add = |t: &Ty| {
            let t = peel(t);
            if !matches!(t, Ty::Unit | Ty::Never) {
                tys.insert(tkey(t), t.clone());
            }
        };
        for f in &self.p.funcs {
            add(&f.ret);
            f.locals.iter().for_each(|l| add(&l.ty));
        }
        for w in ws {
            add(&w.ret);
            w.args.iter().for_each(&mut add);
        }
        for t in tys.values() {
            self.cty(t);
        }
    }

    pub(super) fn static_asserts(&mut self) -> String {
        let mut lay = Layouts::new(self.p);
        let mut o = String::from("\n/* layout facts relied on by dg-clif */\n");
        let mut sa = |cond: String, what: &str| {
            let _ = writeln!(o, "_Static_assert({cond}, \"dg-clif layout: {what}\");");
        };
        sa("sizeof(bool) == 1".into(), "bool");
        sa(
            "sizeof(dg_str) == 24 && offsetof(dg_str, ptr) == 0 && offsetof(dg_str, len) == 8 && offsetof(dg_str, rc) == 16".into(),
            "str",
        );
        sa("sizeof(dg_sb) == 24".into(), "sb");
        sa(
            "sizeof(dg_fn) == 24 && offsetof(dg_fn, code) == 0 && offsetof(dg_fn, env) == 8 && offsetof(dg_fn, envn) == 16".into(),
            "fn",
        );
        sa(
            "sizeof(dg_clo) == 40 && offsetof(dg_clo, rc) == 0 && offsetof(dg_clo, code) == 8 && offsetof(dg_clo, drop) == 16 && offsetof(dg_clo, env) == 24 && offsetof(dg_clo, envn) == 32".into(),
            "clo",
        );
        for id in self.adt_order() {
            if !lay.laid_out(&Ty::Adt(id)) {
                continue;
            }
            let c = self.adt_cname(id);
            let l = lay.adt(id);
            sa(
                format!("sizeof({c}) == {} && _Alignof({c}) == {}", l.size, l.align),
                &c,
            );
            for (n, off) in l.fields.iter().enumerate() {
                // C structs: the header's own member names; the layout was computed from the
                // listed fields only, so a wrong guess is a compile error (the CLI then falls
                // back to the C backend).
                let m = self.field(id, n);
                sa(format!("offsetof({c}, {m}) == {off}"), &c);
            }
            if !l.variants.is_empty() {
                sa(format!("offsetof({c}, tag) == 0"), &c);
            }
            for (v, offs) in l.variants.iter().enumerate() {
                for (n, off) in offs.iter().enumerate() {
                    sa(format!("offsetof({c}, u.v{v}.f{n}) == {off}"), &c);
                }
            }
        }
        for (_, key) in &self.lists {
            sa(
                format!(
                    "sizeof(dg_{key}) == 24 && offsetof(dg_{key}, data) == 0 && offsetof(dg_{key}, len) == 8 && offsetof(dg_{key}, cap) == 16"
                ),
                key,
            );
        }
        for (_, _, key) in &self.dicts {
            sa(format!("sizeof(dg_{key}) == 64"), key);
        }
        for (e, n, key) in self.arrays.clone() {
            if !lay.laid_out(&e) {
                continue;
            }
            let (s, a) = lay.size_align(&e);
            sa(
                format!("sizeof(dg_{key}) == {} && _Alignof(dg_{key}) == {a}", s * n),
                &key,
            );
        }
        o
    }

    /// Text before the runtime in the helper unit. On windows-x64 the panic path of a C callback
    /// jumps over Cranelift frames, which have no unwind tables, and the CRT's `longjmp` walks the
    /// frames (STATUS_BAD_FUNCTION_TABLE); a plain save/restore of the callee-saved registers
    /// (Win64 ABI) does not.
    pub(super) fn helper_prelude(&self) -> &'static str {
        r#"#if defined(_WIN32) && defined(__aarch64__)
#define __USE_MINGW_SETJMP_NON_SEH 1
#endif
#if defined(_WIN32) && defined(__x86_64__)
#define DG_CUSTOM_SJLJ 1
__asm__(
".text\n"
".p2align 4\n"
".globl dg_sj_set\n"
"dg_sj_set:\n"
"  movq %rbx, 0(%rcx)\n  movq %rbp, 8(%rcx)\n  movq %rdi, 16(%rcx)\n  movq %rsi, 24(%rcx)\n"
"  movq %r12, 32(%rcx)\n  movq %r13, 40(%rcx)\n  movq %r14, 48(%rcx)\n  movq %r15, 56(%rcx)\n"
"  leaq 8(%rsp), %rax\n  movq %rax, 64(%rcx)\n  movq (%rsp), %rax\n  movq %rax, 72(%rcx)\n"
"  movups %xmm6, 80(%rcx)\n  movups %xmm7, 96(%rcx)\n  movups %xmm8, 112(%rcx)\n  movups %xmm9, 128(%rcx)\n"
"  movups %xmm10, 144(%rcx)\n  movups %xmm11, 160(%rcx)\n  movups %xmm12, 176(%rcx)\n  movups %xmm13, 192(%rcx)\n"
"  movups %xmm14, 208(%rcx)\n  movups %xmm15, 224(%rcx)\n"
"  xorl %eax, %eax\n  ret\n"
".p2align 4\n"
".globl dg_sj_long\n"
"dg_sj_long:\n"
"  movq 0(%rcx), %rbx\n  movq 8(%rcx), %rbp\n  movq 16(%rcx), %rdi\n  movq 24(%rcx), %rsi\n"
"  movq 32(%rcx), %r12\n  movq 40(%rcx), %r13\n  movq 48(%rcx), %r14\n  movq 56(%rcx), %r15\n"
"  movups 80(%rcx), %xmm6\n  movups 96(%rcx), %xmm7\n  movups 112(%rcx), %xmm8\n  movups 128(%rcx), %xmm9\n"
"  movups 144(%rcx), %xmm10\n  movups 160(%rcx), %xmm11\n  movups 176(%rcx), %xmm12\n  movups 192(%rcx), %xmm13\n"
"  movups 208(%rcx), %xmm14\n  movups 224(%rcx), %xmm15\n"
"  movq 64(%rcx), %rsp\n  movl $1, %eax\n  jmpq *72(%rcx)\n"
);
#endif
"#
    }

    /// `main` of the helper unit. Test mode: `exe <i>` runs `tests[i]` only (as the C backend).
    pub(super) fn helper_main(&self) -> String {
        let n = self.p.tests.len();
        if n == 0 {
            // release (no backtrace) = LLVM backend: `main` is a forwarder in the user module, so the
            // helper's copy must be reachable from it (and not exported) for `-mlink-builtin-bitcode`.
            let name = if self.bt { "main" } else { "dg_helper_main" };
            return format!(
                "
void dg_clif_entry(void);
int {name}(void) {{
    dg_rt_init();
    dg_clif_entry();
    return dg_rt_exit();
}}
"
            );
        }
        format!(
            "
void dg_clif_entry(int32_t);
int main(int argc, char** argv) {{
    dg_rt_init();
    char* end = NULL;
    long i = argc > 1 ? strtol(argv[1], &end, 10) : -1;
    if (argc < 2 || end == argv[1] || *end || i < 0 || i >= {n}) {{
        fprintf(stderr, \"dg: chỉ số test không hợp lệ\\n\");
        return 2;
    }}
    dg_clif_entry((int32_t)i);
    return dg_rt_exit();
}}
"
        )
    }

    /// Non-static C wrappers: the fixed panic/builder ones plus one per requested `Wrap`.
    pub(super) fn wrappers(&mut self, ws: &[Wrap]) -> String {
        let mut o = String::from(
            "_Noreturn void dg_w_panic_overflow(const char* L) { dg_panic_overflow(L); }\n\
_Noreturn void dg_w_panic_unreachable(void) { dg_panic_cstr(\"unreachable\"); }\n\
_Noreturn void dg_w_panic_div0(const char* L) { dg_panic_div0(L); }
_Noreturn void dg_w_panic_cast(const char* L) { dg_panic_cast(L); }
_Noreturn void dg_w_panic_index(int64_t i, int64_t n, const char* L) { dg_panic_index(i, n, L); }\n\
void dg_w_task_site(const char* L) { dg_loc_p = L; }\n\
void dg_w_sb_init(dg_sb* sb, const char* L) { dg_loc_p = L; memset(sb, 0, sizeof *sb); }\n\
void dg_w_sb_lit(dg_sb* sb, const char* p, int64_t n) { dg_sb_lit(sb, p, n); }\n\
void dg_w_sb_finish(dg_str* out, dg_sb* sb) { *out = dg_sb_finish(sb); }\n\
#ifdef DG_THREADS\n\
static void dg_runx(dg_thread* t) { void* argv[1]; ((void (*)(void**, void*, void**))t->f.code)(t->f.env, t->res, argv); }\n\
static bool dg_poll_x(dg_clo* c) { unsigned char r = 0; void* argv[1] = { 0 }; ((void (*)(void**, void*, void**))c->code)(c->env, &r, argv); return r != 0; }
static void dg_run_job_x(dg_clo* c) { unsigned char r = 0; void* argv[1] = { 0 }; ((void (*)(void**, void*, void**))c->code)(c->env, &r, argv); }
static dg_chan* dg_run_loop_x(dg_clo* c) { dg_chan* r = NULL; void* argv[1] = { 0 }; ((void (*)(void**, void*, void**))c->code)(c->env, &r, argv); return r; }
\n#endif\n",
        );
        let mut by_name: BTreeMap<String, &Wrap> = BTreeMap::new();
        for w in ws {
            by_name.insert(w.name(), w);
        }
        for (name, w) in by_name {
            o.push_str(&self.wrapper(&name, w));
        }
        o
    }

    fn clif_target(&mut self, fid: FuncId) -> ClifTarget {
        let callee = &self.p.funcs[fid];
        let ret = self.cty(&callee.ret);
        let void = matches!(callee.ret, Ty::Unit | Ty::Never);
        let ret_agg = !void && !clif_scalar(&callee.ret);
        let (mut params, mut proto, mut args) = (vec![], vec![], vec![]);
        if ret_agg {
            proto.push(format!("{ret}*"));
            args.push("&r".to_string());
        }
        for (i, &l) in callee.params.iter().enumerate() {
            let t = &callee.locals[l].ty;
            let c = self.cty(t);
            params.push(format!("{c} a{i}"));
            if clif_scalar(t) {
                proto.push(c);
                args.push(format!("a{i}"));
            } else {
                proto.push(format!("{c}*"));
                args.push(format!("&a{i}"));
            }
        }
        let list = |v: Vec<String>| {
            if v.is_empty() {
                "void".to_string()
            } else {
                v.join(", ")
            }
        };
        let own_ret = if ret_agg || void { "void" } else { &ret };
        let assign = if void || ret_agg { "" } else { "r = " };
        ClifTarget {
            decl: format!("{own_ret} dg_clifcb{fid}({});", list(proto)),
            call: format!("{assign}dg_clifcb{fid}({});", args.join(", ")),
            params: list(params),
            ret,
            void,
        }
    }

    pub(super) fn export_shells(&mut self) -> String {
        let exported: BTreeSet<FuncId> = self.p.exports.iter().map(|e| e.1).collect();
        let mut o = String::new();
        for fid in exported {
            let ClifTarget {
                decl,
                ret,
                params,
                call,
                void,
            } = self.clif_target(fid);
            let body = if void {
                call
            } else {
                format!("{ret} r; {call} return r;")
            };
            let name = self.func_cname(fid);
            let _ = writeln!(o, "{decl}\nstatic {ret} {name}({params}) {{ {body} }}");
        }
        o
    }

    fn wrapper(&mut self, name: &str, w: &Wrap) -> String {
        let f = Func {
            name: "w".into(),
            params: vec![],
            ret: Ty::Unit,
            locals: w
                .args
                .iter()
                .map(|t| Local {
                    name: "a".into(),
                    ty: t.clone(),
                })
                .collect(),
            body: vec![],
            extern_c: None,
            c_abi: false,
            c_varargs: false,
            captures: vec![],
            read_only: vec![],
        };
        let has_out = !matches!(w.ret, Ty::Unit | Ty::Never);
        let mut params = vec![];
        if has_out {
            params.push(format!("{}* out", self.cty(&w.ret)));
        }
        if matches!(w.op, WrapOp::FmtVal | WrapOp::FmtSpec) {
            params.push("dg_sb* sb".into());
        }
        if matches!(w.op, WrapOp::CloNew(_)) {
            params.push("void* code".into());
        }
        let mut pro = String::new();
        for (i, t) in w.args.iter().enumerate() {
            let c = self.cty(t);
            if matches!(t, Ty::Ref(_)) {
                params.push(format!("{c} l{i}_a"));
            } else {
                params.push(format!("{c}* p{i}"));
                let _ = write!(pro, "{c} l{i}_a = *p{i}; ");
            }
        }
        if w.op == WrapOp::FmtSpec {
            params.push("uint32_t fill, int32_t align, int32_t zero, int64_t width, int32_t kind, int32_t prec".into());
        }
        let ops: Vec<Operand> = (0..w.args.len())
            .map(|i| Operand::Copy(Place::Local(i)))
            .collect();
        let has_loc = w.op.takes_location();
        if has_loc {
            params.push("const char* L".into());
        }
        self.loc = if has_loc { "L" } else { "NULL" }.into();
        let mut extra = String::new();
        let body = match w.op {
            WrapOp::CFnPtr(fid) => {
                let ClifTarget {
                    decl,
                    ret,
                    params,
                    call,
                    void,
                } = self.clif_target(fid);
                // Same shell as the C backend's `dg_cb<id>`: a panic inside the callback is
                // caught (longjmp) and re-raised when the enclosing `c_abi` call returns.
                let _ = write!(
                    extra,
                    "{decl}
static {ret} dg_ccb{fid}({params}) {{ "
                );
                if void {
                    let _ = writeln!(extra, "if (dg_cabi_depth <= 0) {{ {call} return; }} if (dg_cb_pend) return; jmp_buf jb; jmp_buf* prev = dg_cb_jmp; dg_frame* pb = dg_cb_base; dg_cb_base = dg_fr_top; DG_BT_SAVE(); if (setjmp(jb)) {{ dg_cb_jmp = prev; dg_cb_base = pb; DG_BT_RESTORE(); return; }} dg_cb_jmp = &jb; DG_BT_CALLBACK(); {call} dg_cb_jmp = prev; dg_cb_base = pb; }}");
                } else {
                    let _ = writeln!(extra, "{ret} r; memset(&r, 0, sizeof r); if (dg_cabi_depth <= 0) {{ {call} return r; }} if (dg_cb_pend) return r; jmp_buf jb; jmp_buf* prev = dg_cb_jmp; dg_frame* pb = dg_cb_base; dg_cb_base = dg_fr_top; DG_BT_SAVE(); if (setjmp(jb)) {{ dg_cb_jmp = prev; dg_cb_base = pb; DG_BT_RESTORE(); memset(&r, 0, sizeof r); return r; }} dg_cb_jmp = &jb; DG_BT_CALLBACK(); {call} dg_cb_jmp = prev; dg_cb_base = pb; return r; }}");
                }
                format!("*out = (void*)dg_ccb{fid};")
            }
            WrapOp::CloNew(fid) => {
                // Same block layout as `clo_ctor`, but the code pointer is the Cranelift stub.
                let target = &self.p.funcs[fid];
                let (mut def, mut drops, mut init) = (String::new(), String::new(), String::new());
                for (i, t) in w.args.iter().enumerate() {
                    let c = self.cty(t);
                    let _ = write!(def, " {c} c{i};");
                    drops.push_str(&self.drop_stmt(t, &format!("e->c{i}")));
                    let _ = write!(init, " e->c{i} = l{i}_a; e->p[{i}] = &e->c{i};");
                }
                let n = target.captures.len();
                let _ = write!(
                    extra,
                    "struct dg_cenv_{fid} {{ dg_clo h; void* p[{}];{def} }};
static void dg_cdrop_{fid}(dg_clo* c) {{ struct dg_cenv_{fid}* e = (struct dg_cenv_{fid}*)c; (void)e; {drops} }}
",
                    n + 1
                );
                format!("if (L) dg_loc_p = L; struct dg_cenv_{fid}* e = (struct dg_cenv_{fid}*)dg_alloc(sizeof *e); e->h.rc = 0; e->h.code = (dg_code)code; e->h.drop = dg_cdrop_{fid}; e->h.env = e->p; e->h.envn = {n};{init} *out = &e->h;")
            }
            WrapOp::ThreadScope => {
                let (Ty::Fn(_, r) | Ty::Clo(_, r)) = &w.args[0] else {
                    panic!("dg-cgen: ThreadScope arg {:?}", w.args[0])
                };
                let acc = if matches!(w.args[0], Ty::Clo(..)) {
                    "->"
                } else {
                    "."
                };
                let unit = matches!(**r, Ty::Unit | Ty::Never);
                let rc = self.cty(r);
                let (decl, retp, store) = if unit {
                    (String::new(), "NULL", String::new())
                } else {
                    (format!("{rc} r; "), "&r", "*out = r;".to_string())
                };
                format!("dg_scope s; dg_scope_begin(&s); dg_scope* sp = &s; void* argv[1] = {{ &sp }}; {decl}((void (*)(void**, void*, void**))l0_a{acc}code)(l0_a{acc}env, {retp}, argv); dg_scope_end(&s); {store}")
            }
            WrapOp::TaskSpawn => "if (L) dg_loc_p = L; dg_task_spawn(l0_a, dg_poll_x);".to_string(),
            WrapOp::JobStart if starts_loop(&w.args[0]) => {
                "dg_loc_p = L; dg_loop_start(l0_a, dg_run_loop_x);".to_string()
            }
            WrapOp::JobStart => "dg_loc_p = L; dg_job_start(l0_a, dg_run_job_x);".to_string(),
            WrapOp::ScopeSpawn => {
                let Ty::JoinHandle(r) = &w.ret else {
                    panic!("dg-cgen: ScopeSpawn result {:?}", w.ret)
                };
                let (size, drop) = if matches!(**r, Ty::Unit | Ty::Never) {
                    ("1".to_string(), "NULL".to_string())
                } else {
                    (format!("sizeof({})", self.cty(r)), self.drop_fn(r))
                };
                let spawn = if matches!(w.args[1], Ty::Clo(..)) {
                    "dg_scope_spawn_clo"
                } else {
                    "dg_scope_spawn"
                };
                format!("dg_loc_p = L; *out = {spawn}(l0_a, l1_a, {size}, dg_runx, {drop});")
            }
            WrapOp::Drop => {
                let Ty::Ref(t) = &w.args[0] else {
                    panic!("dg-cgen: Drop wrapper arg {:?}", w.args[0])
                };
                self.drop_stmt(t, "(*l0_a)")
            }
            WrapOp::FmtVal => self.fmt_top(&ops[0], "l0_a".into(), &w.args[0], "sb"),
            WrapOp::FmtSpec => {
                let t = w.args[0].clone();
                let top = self.fmt_top(&ops[0], "l0_a".into(), &t, "target");
                let text = match &t {
                    Ty::Int(k) => {
                        let (f, c) = if k.signed() {
                            ("s", "int64_t")
                        } else {
                            ("u", "uint64_t")
                        };
                        format!("if (kind) dg_sb_radix_{f}(target, ({c})l0_a, kind == 'b' ? 2 : 16, kind == 'X'); else {{ {top} }}")
                    }
                    Ty::Float(_) => format!(
                        "if (prec >= 0) dg_sb_fixed(target, (double)l0_a, (uint32_t)prec); else {{ {top} }}"
                    ),
                    _ => top,
                };
                format!("dg_sb tmp = {{0}}; dg_sb* target = width > 0 ? &tmp : sb; {text} if (width > 0) dg_sb_pad(sb, &tmp, fill, align, zero != 0, width);")
            }
            op => {
                let rv = match op {
                    WrapOp::Builtin(b) => Rvalue::Builtin(b, ops, w.ret.clone()),
                    WrapOp::Bin(b) => Rvalue::Bin(b, ops[0].clone(), ops[1].clone()),
                    WrapOp::Un(u) => Rvalue::Un(u, ops[0].clone()),
                    WrapOp::Cast => Rvalue::Cast(ops[0].clone(), w.ret.clone()),
                    WrapOp::Call(fid) => Rvalue::Call(fid, ops),
                    WrapOp::CallCFn => Rvalue::CallCFn(ops[0].clone(), ops[1..].to_vec()),
                    WrapOp::Clone => Rvalue::Clone(Place::Local(0)),
                    _ => unreachable!(),
                };
                let mut pre = String::new();
                let e = self.rvalue(&f, &rv, &mut pre);
                if has_out {
                    format!("{pre}*out = {e};")
                } else {
                    format!("{pre}(void)({e});")
                }
            }
        };
        self.loc = "NULL".into();
        let nr = if w.ret == Ty::Never { "_Noreturn " } else { "" };
        format!(
            "{extra}{nr}void {name}({}) {{ {pro}{body} }}\n",
            if params.is_empty() {
                "void".to_string()
            } else {
                params.join(", ")
            }
        )
    }
}
