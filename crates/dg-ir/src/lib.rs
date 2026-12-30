//! Dungeon IR — shared contract between `dg-front` (producer) and backends (`dg-cgen` today,
//! Cranelift / JS later). See DESIGN.md §IR.
//!
//! Properties:
//! - Fully monomorphized and typed. No generics, no traits, no type inference left.
//! - ANF-style: operands are places or constants; every intermediate value lives in a local.
//! - Ownership is explicit: the frontend emits every `Clone`, every `Drop`, and every move
//!   (a move = `Use(Copy(place))` followed by `Assign(place, Zero)`). Backends never insert
//!   drops/clones on their own, except inside the generated per-type drop/clone/format helpers.
//! - No raw pointers in safe code (N8): `Ty::Ref` is an abstract borrow; `Rvalue::Ref` /
//!   `Place::Deref`. `Ty::Ptr` is the C pointer of FFI (S8); the frontend only lets `unsafe:`
//!   code dereference it (`Builtin::PtrRead/PtrWrite/PtrOffset`).
//! - Backends do the safety checks that are pure functions of an operation: integer overflow
//!   and division by zero (S3), list index bounds (S2), string slice bounds, checked casts.
#![forbid(unsafe_code)]

pub type TypeId = usize; // index into Program::types
pub type FuncId = usize; // index into Program::funcs
pub type LocalId = usize; // index into Func::locals

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IntTy {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
}

impl IntTy {
    pub fn signed(self) -> bool {
        matches!(self, IntTy::I8 | IntTy::I16 | IntTy::I32 | IntTy::I64)
    }
    pub fn bits(self) -> u32 {
        match self {
            IntTy::I8 | IntTy::U8 => 8,
            IntTy::I16 | IntTy::U16 => 16,
            IntTy::I32 | IntTy::U32 => 32,
            IntTy::I64 | IntTy::U64 => 64,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FloatTy {
    F32,
    F64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    Unit,  // never stored in a local; unit-returning calls use Stmt::Eval
    Never, // return type of functions that never return (panic)
    Bool,
    Char,           // Unicode scalar value (32-bit)
    Int(IntTy),     // `int` == Int(I64)
    Float(FloatTy), // `float` == Float(F64)
    Str,            // immutable UTF-8, cheap clone (refcount / shared view)
    List(Box<Ty>),  // growable, value semantics: Clone = deep copy
    /// Insertion-ordered hash map, value semantics (Clone = deep copy). Key is Int/Bool/Char/Str.
    Dict(Box<Ty>, Box<Ty>),
    Adt(TypeId),  // monomorphized struct / enum / tuple
    Ref(Box<Ty>), // borrow (read-only or inout — the frontend already enforced which)
    /// C pointer `T*` (`ptr[T]`), Copy, may be null. Pointee: Int/Float/Bool/Ptr/Adt (C struct,
    /// incl. opaque). Display: `ptr(0x1f2e3d)` / `ptr(null)`. Zero = null.
    Ptr(Box<Ty>),
    /// Closure value `fn(params) -> ret` (phase 4). Copy, non-owning: a code pointer plus a
    /// pointer to an environment that lives in the frame that created it (the frontend never
    /// lets a closure outlive that frame, except `ScopeSpawn`, which copies the environment).
    Fn(Vec<Ty>, Box<Ty>),
    /// `thread.scope` handle passed to the scope body. Copy; valid only inside the body.
    Scope,
    /// Fixed-size array `array[T, N]` (C arrays in struct fields). Copy; elements are numbers,
    /// bool, Ptr, C structs or Arrays. Display like a list `[1, 2]`. Zero = all elements zero.
    /// `Place::Index` on it is bounds-checked against N.
    Array(Box<Ty>, u32),
    /// C function pointer (callback param of a C binding fn). Copy. Only made by
    /// `Rvalue::CFnPtr`; only ever passed to `c_abi` calls. Params/ret are C-ABI types
    /// (Int/Float/Bool/Ptr/Adt C struct; ret may be Unit).
    CFn(Vec<Ty>, Box<Ty>),
    /// Handle of a spawned thread producing `T`. Not Copy; Drop = no-op (the scope joins).
    JoinHandle(Box<Ty>),
    /// Channel ends, shared and thread-safe. Not Copy: Clone = refcount++ (atomic), Drop = --.
    Sender(Box<Ty>),
    Receiver(Box<Ty>),
    Rc(Box<Ty>, bool),
    Weak(Box<Ty>),
    /// Escaping closure value `fn(params) -> ret` (owned, heap environment). NOT Copy: Clone =
    /// refcount++ (atomic), Drop = refcount-- and, at zero, drop the captured values and free.
    /// Made by `Rvalue::CloNew`; captures are held BY VALUE. `Zero` = null (Drop ignores it).
    /// Called with `CallFn` (operand of type Clo, not consumed); `CloView` gives a borrowed
    /// `Ty::Fn` for params of non-escaping `fn` type. Param types follow the `Fn` convention.
    Clo(Vec<Ty>, Box<Ty>),
}

impl Ty {
    /// Copy types are duplicated bitwise and never dropped.
    pub fn is_copy(&self) -> bool {
        matches!(
            self,
            Ty::Unit
                | Ty::Never
                | Ty::Bool
                | Ty::Char
                | Ty::Int(_)
                | Ty::Float(_)
                | Ty::Ref(_)
                | Ty::Ptr(_)
                | Ty::Fn(..)
                | Ty::Scope
                | Ty::Array(..)
                | Ty::CFn(..)
        )
    }
}

#[derive(Clone, Debug)]
pub struct TypeDef {
    /// Source-level display name, unique per instance: "Player", "Option[int]", "(int, str)".
    pub name: String,
    pub kind: TypeDefKind,
    /// `Some("Color")`: a struct from an imported C header (`@c_type("Color")` in the binding).
    /// Backends use the header's own definition (`typedef Color dg_tN;`), never emit one;
    /// `fields` name a subset of the C fields by their C names (all fields: numbers, bool, Ptr,
    /// other C structs). Opaque C types have no fields and only appear as `Ptr` pointees.
    /// C structs are POD: the frontend treats them as Copy (no Clone/Drop/move-zeroing emitted);
    /// backends copy them bitwise, Drop is a no-op, Zero is `{0}`.
    pub c_name: Option<String>,
    /// With `c_name`: the C type is a union. `fields` are its members (all at offset 0); the
    /// frontend only lets `unsafe:` code read them; a value is built with exactly one member.
    /// Display: `Name(..)` (the active member is unknown).
    pub c_union: bool,
}

#[derive(Clone, Debug)]
pub enum TypeDefKind {
    /// Struct or tuple. Display: `Player(name="Dung", hp=10)` / tuple `(1, "a")`.
    Struct {
        fields: Vec<(String, Ty)>,
        is_tuple: bool,
    },
    /// Tagged union; tag = variant index (u32). Display: `Circle(1.0)`, `Quit`.
    /// Layout rule relied upon by builtins: Option = [Some(T), None], Result = [Ok(T), Err(E)].
    Enum { variants: Vec<(String, Vec<Ty>)> },
}

#[derive(Clone, Debug)]
pub struct Program {
    pub types: Vec<TypeDef>,
    pub funcs: Vec<Func>,
    pub entry: FuncId, // user `main`, signature `fn main()`; in test mode: tests[0] (unused)
    /// `@test` functions (`fn name():`), in source order. Non-empty only when compiled in test
    /// mode; then the backend's `main(argc, argv)` runs only `tests[atoi(argv[1])]` and exits 0
    /// (a failing test panics → exit 101). Display name, function.
    pub tests: Vec<(String, FuncId)>,
    /// Headers of `import c "x.h"`, in import order; backends `#include "x.h"` each once.
    pub c_headers: Vec<String>,
    /// `@export_python` functions (`dg build --python`), in source order: Python-visible name,
    /// function. Non-empty only in that mode; then the backend emits a CPython extension module
    /// (`PyInit_<name>`) instead of `main`, and `entry` is not required to be `fn()`.
    /// Signatures: params `Int(I64)`/`Float(F64)`/`Bool` by value or `Ref(Str)` / `Ref(List(T))`
    /// with T = Int(I64)/Float(F64)/Bool/Str; return one of those (owned) or Unit.
    pub exports: Vec<(String, FuncId)>,
}

#[derive(Clone, Debug)]
pub struct Local {
    pub name: String, // source name for readability ("hero", "tmp"); not unique
    pub ty: Ty,       // never Unit/Never
}

#[derive(Clone, Debug)]
pub struct Func {
    /// Unique, human readable: "main", "Shape.area", "largest[Shape]", "fs.read_text".
    pub name: String,
    pub params: Vec<LocalId>, // params are locals; their types may be Ty::Ref(..)
    pub ret: Ty,              // Unit / Never allowed
    pub locals: Vec<Local>,
    pub body: Vec<Stmt>,
    /// `Some(sym)`: body is empty; calls go to C runtime function `sym` with the same
    /// signature (Ref(T) params => `T*`). Used by std (runtime symbols, `c_abi == false`) and
    /// by C bindings (`c_abi == true`).
    pub extern_c: Option<String>,
    /// `extern_c` names a function of an imported C header, called with the C ABI using the
    /// header's own prototype: Int/Float/Bool/Ptr as the C scalar, Adt (C struct) by value,
    /// Ref(Adt C struct) as `T*`, and a `Str` param as a temporary NUL-terminated copy
    /// (`const char*`, freed right after the call). Returns: Unit/Int/Float/Bool/Ptr/Adt C struct.
    pub c_abi: bool,
    /// With `c_abi`: the C function is variadic (`...`). A `Call` may pass extra args after
    /// `params`, each Int/Float/Bool/Ptr/Str (Str → temporary NUL-terminated copy, like params);
    /// C default argument promotions apply.
    pub c_varargs: bool,
    /// Lambda bodies (phase 4): locals of type `Ref(T)` that are filled from the closure
    /// environment, in capture order, before the body runs. Empty for ordinary functions.
    /// A function with captures is only ever called through `Rvalue::CallFn` on a closure made
    /// by `Rvalue::Closure`; one with no captures may also be the target of `Closure`.
    pub captures: Vec<LocalId>,
    pub read_only: Vec<LocalId>,
}

impl Func {
    pub fn c_access(&self) -> Option<(&str, &str)> {
        self.extern_c.as_deref().and_then(c_access)
    }

    pub fn takes_pointer_for(&self, param: &Ty, given: &Ty) -> bool {
        let Ty::Ptr(given) = given else {
            return false;
        };
        let reads = self.c_access().is_some_and(|(verb, _)| verb == "get");
        self.c_abi
            && match param {
                Ty::Ref(wanted) => wanted == given,
                Ty::Str => **given == Ty::Int(IntTy::U8),
                Ty::Adt(_) => reads && *param == **given,
                _ => false,
            }
    }
}

pub fn c_access(symbol: &str) -> Option<(&str, &str)> {
    symbol.split_once(':')
}

#[derive(Clone, Debug)]
pub enum Place {
    Local(LocalId),
    /// `*p` where p: Ref(T) -> T
    Deref(Box<Place>),
    /// struct/tuple field by index
    Field(Box<Place>, usize),
    /// payload field of an enum variant: (enum place, variant index, field index).
    /// Only valid when the tag is known to be that variant.
    VariantField(Box<Place>, usize, usize),
    /// list or `Ty::Array` element; backend bounds-checks (panic "chỉ số ngoài phạm vi").
    Index(Box<Place>, Box<Operand>),
    /// `Index` proven in range by dg-opt (index `>= 0` and `< len` on every path): backends skip the
    /// bounds check. Only dg-opt creates it; otherwise identical to `Index`.
    IndexU(Box<Place>, Box<Operand>),
}

#[derive(Clone, Debug)]
pub enum Operand {
    /// Bitwise copy of the place. For non-Copy types this is only emitted as part of a move
    /// (followed by Assign(place, Zero)) or to read a value that is consumed in the same op.
    Copy(Place),
    Const(Const),
}

#[derive(Clone, Debug)]
pub enum Const {
    Int(i128, IntTy), // value fits the type (frontend checked)
    Float(f64, FloatTy),
    Bool(bool),
    Char(char),
    Str(String), // static literal; owned str result (cloning a literal is free)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    // ints: overflow-checked (panic "tràn số nguyên"); Div/Mod check zero + MIN/-1.
    // floats: IEEE. Str: only Add (concat -> new owned str).
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    WrapAdd,
    WrapSub,
    WrapMul, // ints only, wrapping (two's complement)
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr, // ints; rhs is same type; panics if rhs < 0 or >= bits
    // comparisons -> Bool. Operands: ints, floats, Bool, Char, Str (byte-wise lexicographic).
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg, // ints: overflow-checked (MIN); floats
    Not, // Bool
}

#[derive(Clone, Debug)]
pub struct FmtSpec {
    pub fill: char,             // default ' '
    pub align: Option<Align>,   // None = default (numbers right, everything else left)
    pub zero: bool, // `0` flag: pad numbers with zeros after the sign (ignored if align set)
    pub width: u32, // minimum width in chars (Unicode scalar values), 0 = none
    pub precision: Option<u32>, // floats only: digits after the point (fixed notation)
    pub kind: Option<char>, // ints only: 'x' | 'X' | 'b'; negatives print '-' then the magnitude
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
    Center, // extra padding char goes to the right
}

#[derive(Clone, Debug)]
pub enum FmtPart {
    Lit(String),
    /// Display a value of type `ty` (the operand is NOT consumed).
    /// Display rules: str/char raw at top level; inside composites str is quoted "x" and
    /// char quoted 'c'; float shortest round-trip with ".0" if integral (6.0, 3.14159);
    /// bool true/false; list [1, 2]; struct Player(name="Dung", hp=10); tuple (1, 2);
    /// enum Circle(1.0) / Quit; Ref(T) displays T.
    Val(Operand, Ty),
    /// Like Val, formatted with a spec (`{x:>5}`); the frontend only emits specs valid for `ty`.
    Spec(Operand, Ty, FmtSpec),
    /// Like `Spec`, with width and/or precision taken at run time from `Int(I64)` operands
    /// (`{x:>{w}}`). `spec.width`/`spec.precision` are ignored where an operand is given (a
    /// precision operand still needs the type to be a float). The frontend has already
    /// checked the operands are in range (width 0..=1000, precision 0..=100), backends don't.
    SpecDyn(Operand, Ty, FmtSpec, Option<Operand>, Option<Operand>),
}

/// Runtime operations. Argument conventions are listed per op; `&x` means an operand of
/// type Ref(..). "owned" args are consumed (moved into the op). Results are owned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    // ---- io
    PrintStr, // (s: str) -> unit; writes s + "\n" to stdout
    // ---- str (args by value but NOT consumed; results owned)
    StrLen,        // (s) -> int (bytes)
    StrAt,         // (s, i: int) -> char; i must be a char boundary, else panic
    StrSlice,      // (s, a: int, b: int) -> str; byte range, boundaries checked
    StrLines,      // (s) -> list[str]
    StrSplit,      // (s, sep: str) -> list[str]
    StrTrim,       // (s) -> str (ASCII + Unicode whitespace both ends)
    StrParseInt,   // (s) -> Option[int]  (result Ty given in Rvalue::Builtin)
    StrContains,   // (s, needle: str) -> bool
    StrStartsWith, // (s, p: str) -> bool
    StrEndsWith,   // (s, p: str) -> bool
    StrChars,      // (s) -> list[char]
    // ---- list (first arg is &list)
    ListLen,    // (&list) -> int
    ListPush,   // (&list, owned elem) -> unit
    ListPop,    // (&list) -> Option[T]
    ListRemove, // (&list, i: int) -> T (bounds-checked)
    ListInsert, // (&list, i: int, owned elem) -> unit (0 <= i <= len)
    ListExtend, // (&list[T], &list[T]) -> unit (appends clones)
    ListClear,  // (&list) -> unit (drops elements)
    // ---- dict (first arg is &dict; keys/values compared and hashed by value; insertion order)
    DictLen,      // (&dict) -> int
    DictGet,      // (&dict, key) -> Option[V] (clone of the value; key not consumed)
    DictAt, // (&dict, key) -> V (clone); missing key panics "khóa không tồn tại: <key display>"
    DictRef, // (&dict, key) -> &V (pointer to the value slot, valid until the next insert/remove); missing key panics like DictAt
    DictContains, // (&dict, key) -> bool
    DictFind, // (&dict, key) -> int: slot index of the key, -1 if missing (made by dg-opt only; valid until the next insert/remove)
    DictSlot, // (&dict, slot int from DictFind, key) -> &V: pointer to that slot, no lookup, no panic (dg-opt only; key is used only by backends without slots)
    DictInsert, // (&dict, owned key, owned value) -> unit; existing key: old value dropped, position kept
    DictRemove, // (&dict, key) -> Option[V] (value moved out; later keys keep their order)
    DictKeys,   // (&dict) -> list[K] (clones, insertion order)
    DictValues, // (&dict) -> list[V] (clones, insertion order)
    DictClear,  // (&dict) -> unit
    // ---- numbers
    IntAbs,    // (x) -> same int type, overflow-checked
    FloatSqrt, // (x) -> same float type
    FloatAbs,  // (x) -> same float type
    // ---- char
    CharIsDigit, // (c) -> bool (ASCII 0-9)
    CharIsAlpha, // (c) -> bool (Unicode alphabetic; ASCII fast path)
    CharIsSpace, // (c) -> bool
    // ---- process
    Panic, // (msg: str) -> never; prints "panic: <msg>" to stderr, exit code 101
    Unreachable,
    /// (loc: str literal "file:line:col") -> unit; a compile-time marker, never run: it names the source
    /// location of the operations that follow in the same straight-line run of statements (it ends at the
    /// start/end of any nested block). Backends bake it into the panic path of each op that can panic (a
    /// static string passed only on failure), so nothing is stored at run time. A panic prints it on a
    /// second line `  tại <loc>`.
    SetLoc,
    // ---- C pointers (S8; the frontend allows all but PtrIsNull only inside `unsafe:`)
    PtrIsNull,  // (p: ptr[T]) -> bool
    PtrRead,    // (p: ptr[T]) -> T (copy of *p; T is Copy or a C struct); null panics
    PtrWrite,   // (p: ptr[T], v: T) -> unit (*p = v); null panics
    PtrOffset,  // (p: ptr[T], n: int) -> ptr[T] (p + n elements, unchecked)
    PtrToStr,   // (p: ptr[u8]) -> str (copy of the NUL-terminated C string; null -> "")
    ListAsPtr,  // (&list[T]) -> ptr[T] (element buffer; valid until the list is resized/dropped)
    ArrayToStr, // (&array[u8, N]) -> str: bytes up to the first NUL (or all N), invalid UTF-8 → U+FFFD
    // ---- list (phase 4)
    ListSlice, // (&list, a: int, b: int) -> list[T] (clones of [a, b); bounds-checked like StrSlice)
    // ---- std.thread (phase 4; never on wasm32 — the frontend rejects `import std.thread` there)
    /// (body: Fn([Scope], R)) -> R. Calls body with a fresh scope, then joins every thread
    /// spawned on it, then returns body's result. A panic in any thread ends the process (101).
    ThreadScope,
    /// (s: Scope, f: Fn([], R)) -> JoinHandle[R]. Copies f's environment to the heap and runs f
    /// on a new OS thread. The frontend guarantees everything f captures outlives the scope and
    /// is only read (S5).
    ScopeSpawn,
    JoinWait,   // (&JoinHandle[R]) -> R: waits for the thread, returns a Clone of its result
    ChannelNew, // () -> (Sender[T], Receiver[T]) (ret Ty = that tuple Adt); unbounded FIFO
    ChannelSend, // (&Sender[T], owned v: T) -> unit
    ChannelRecv, // (&Receiver[T]) -> T; blocks until a value arrives
    ChannelNext, // (&Receiver[T]) -> Option[T]; blocks, None once every sender is gone
    ChannelTryRecv, // (&Receiver[T]) -> Option[T]; never blocks
    RcNew,
    RcGet,
    RcSet,
    RcReplace,
    RcBegin,
    RcEnd,
    RcPtrEq,
    RcDowngrade,
    RcUpgrade,
    // ---- async/await (5.5). A future is a `Receiver[T]` (`Receiver[u8]` carrying 0 for a unit
    // result): the producer sends once. Before `asynclower` runs (the JS backend never runs it) an
    // `async` function is marked by `AsyncFn` as its first statement; its `ret` is the future type
    // `Receiver[T]` while `Return` operands have type `T`.
    /// `(unit: bool) -> unit` marker (`unit` = the result is `()`, carried as a `u8` 0): first
    /// statement of an async function's body; never executed.
    AsyncFn,
    /// `(rx: Receiver[T]) -> T` (`Unit` for a `Receiver[u8]` unit future): suspend until the
    /// future has its value; consumes `rx`. Only inside an async function, at the top level of an
    /// `Assign`/`Eval` (a suspension point).
    Await,
    /// `(body: Fn/Clo([Scope], R)) -> R`: a task group. Calls `body` with a group handle (a
    /// `Scope` value), then suspends until every task registered with `GroupSpawn` has finished.
    /// A suspension point like `Await`.
    TaskGroup,
    /// `(g: Scope, rx: Receiver[T]) -> Receiver[T]`: make the group wait for the task behind `rx`;
    /// returns `rx` itself (moved through).
    GroupSpawn,
    /// `(ms: int) -> Receiver[u8]`: a future that completes (value 0) after `ms` milliseconds.
    Sleep,
    /// `(job: Clo([], ())) -> unit`: run `job` on a background thread; the event loop keeps turning.
    JobStart,
    JobCount,
    /// `() -> bool`: the current task was cancelled (a sibling in its group panicked). The front end
    /// emits `if Cancelled() { <the drops of a `return`>; return }` right after every `Await` /
    /// `TaskGroup`; `asynclower` resumes a cancelled task past its suspension point without a value.
    Cancelled,
    // ---- produced by `asynclower` only (the stackful-free executor interface)
    /// `(poll: Clo([], bool)) -> unit`: create a task running `poll` (returns true when finished,
    /// false after registering what it waits for), take ownership of it and poll it once now.
    TaskSpawn,
    /// `(&Receiver[T]) -> unit`: wake the current task when that future gets its value.
    TaskWait,
    /// `() -> Scope`: a new task group.
    GroupNew,
    /// `(g: Scope) -> bool`: true when no registered task is pending; else wake the current task
    /// when the last one finishes and return false.
    GroupWait,
    /// `(g: Scope) -> unit`: free the group (all its tasks finished).
    GroupEnd,
    /// `() -> unit`: wake the current task right away (it goes to the back of the ready queue).
    TaskYield,
    /// `(&Receiver[T]) -> unit`: run the event loop until that future has a value; panics when
    /// nothing is left that could produce it (deadlock). Entry glue of `async fn main`.
    RunLoop,
}

#[derive(Clone, Debug)]
pub enum Rvalue {
    Use(Operand),
    /// Borrow a place -> Ref(T). Frontend guarantees the place outlives the ref.
    Ref(Place),
    Bin(BinOp, Operand, Operand),
    Un(UnOp, Operand),
    /// Numeric conversion, checked: panics if the value does not fit (float->int: NaN/out of
    /// range panics, truncates toward zero). Also char->u32/int and int->char (invalid panics).
    /// Also Ptr(T) -> Ptr(U): reinterpret the pointer, no check (frontend: `p.cast[U]()`, unsafe).
    Cast(Operand, Ty),
    /// Call a function; args consumed per callee param type (Ref params get Ref operands).
    Call(FuncId, Vec<Operand>),
    /// `ret` is the result type (needed for Option/list results).
    Builtin(Builtin, Vec<Operand>, Ty),
    /// Operands are moved in (frontend already cloned/zeroed as needed).
    Struct(TypeId, Vec<Operand>),
    Variant(TypeId, u32, Vec<Operand>),
    List(Ty, Vec<Operand>), // element type, elements moved in
    /// Dict literal: key type, value type, (key, value) pairs moved in; a later duplicate key
    /// replaces the earlier value (position of the first occurrence kept).
    Dict(Ty, Ty, Vec<(Operand, Operand)>),
    /// Deep copy of the place's value (str: cheap share).
    Clone(Place),
    /// Make a closure value (`Ty::Fn`) for `func`: `captures` are borrows (operands of type
    /// `Ref(T)`, in the order of `func.captures`) stored in an environment that lives in the
    /// current frame. Remaining params of `func` are the closure's params.
    Closure(FuncId, Vec<Operand>),
    /// Call a closure value: (closure operand of type Fn, args).
    CallFn(Operand, Vec<Operand>),
    /// Escaping closure: a new heap `Ty::Clo` for `func`. `captures` are VALUES (moved in; the
    /// frontend cloned them), one per `func.captures` local whose type is `Ref(T)` -- the operand
    /// has type `T`. At call time `func` receives references to the stored values.
    CloNew(FuncId, Vec<Operand>),
    /// Borrowed `Ty::Fn` view of a `Ty::Clo` operand (not consumed; valid while the Clo lives).
    CloView(Operand),
    /// C function pointer (`Ty::CFn`) to a top-level function with no captures whose params and
    /// ret are C-ABI types (all params by value). Backends emit a C-ABI wrapper if needed.
    CFnPtr(FuncId),
    /// Call through a C function pointer: (operand of type `Ty::CFn`, args by value). Unsafe in the source
    /// language (the pointer may be null or dangle); the backends emit a C-ABI indirect call.
    CallCFn(Operand, Vec<Operand>),
    /// Fixed-size array literal: element type, exactly N elements (moved in).
    Array(Ty, Vec<Operand>),
    /// Enum tag of an Adt enum place, as u32 (compare with Const::Int(_, U32)).
    Tag(Place),
    /// Build a new owned str.
    Format(Vec<FmtPart>),
    /// The all-zero value of a type. Zero is always a valid "empty" value that Drop ignores
    /// (empty str, empty list, enum variant 0 with zeroed payload, 0, false).
    Zero(Ty),
}

#[derive(Clone, Debug)]
pub enum Stmt {
    /// place = rvalue. Does NOT drop the old value (frontend emits Drop before if needed).
    Assign(Place, Rvalue),
    /// Evaluate for side effects (unit/never-returning calls, builtins).
    Eval(Rvalue),
    /// Run the destructor of the place's type (recursive). No-op for zeroed values.
    Drop(Place),
    If {
        cond: Operand,
        then: Vec<Stmt>,
        els: Vec<Stmt>,
    },
    /// Infinite loop; leave with Break / Return.
    Loop(Vec<Stmt>),
    Break,    // innermost Loop
    Continue, // innermost Loop
    Return(Option<Operand>),
    /// Dispatch on enum tag; `default` runs when no case matches (frontend puts an
    /// "unreachable" panic there for exhaustive matches).
    Switch {
        scrut: Place,
        cases: Vec<(u32, Vec<Stmt>)>,
        default: Vec<Stmt>,
    },
    Contract(Clause, Vec<Stmt>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clause {
    Requires,
    Old,
    Ensures(Option<LocalId>),
    Invariant,
}

pub mod asynclower;
pub mod caught;
pub mod contract;
pub mod owncheck;
pub mod prune;
pub mod validate;
