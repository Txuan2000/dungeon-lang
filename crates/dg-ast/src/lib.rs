//! Shared contract: source map, diagnostics and the Dungeon AST.
//! Produced by `dg-parse`, consumed by `dg-front`. Do not change without updating DESIGN.md.
#![forbid(unsafe_code)]

// ---------------------------------------------------------------- sources & spans

pub type FileId = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Span {
    pub file: FileId,
    pub lo: u32, // byte offset, inclusive
    pub hi: u32, // byte offset, exclusive
}

impl Span {
    pub fn new(file: FileId, lo: usize, hi: usize) -> Span {
        Span {
            file,
            lo: lo as u32,
            hi: hi as u32,
        }
    }
    pub fn to(self, other: Span) -> Span {
        Span {
            file: self.file,
            lo: self.lo.min(other.lo),
            hi: self.hi.max(other.hi),
        }
    }
}

pub struct SourceFile {
    pub name: String, // shown in diagnostics, e.g. "examples/02_fizzbuzz.dg" or "<std>/fs.dg"
    pub src: String,
}

#[derive(Default)]
pub struct SourceMap {
    pub files: Vec<SourceFile>,
    /// Dir the paths embedded in generated code (panic locations) are relative to.
    pub loc_root: std::path::PathBuf,
    pub mark_statements: bool,
}

impl SourceMap {
    /// File name for code generation: relative to `loc_root`, `/` separators, so the output
    /// does not depend on how the path was typed. Names outside the root (`<std>/..`) stay as is.
    pub fn loc_name(&self, id: FileId) -> String {
        let name = &self.get(id).name;
        let p = std::path::Path::new(name);
        let rel = p.strip_prefix(&self.loc_root).unwrap_or(p);
        if rel.has_root() || rel.is_absolute() {
            return name.replace('\\', "/");
        }
        let parts: Vec<_> = rel
            .components()
            .filter(|c| !matches!(c, std::path::Component::CurDir))
            .map(|c| c.as_os_str().to_string_lossy())
            .collect();
        parts.join("/")
    }
    pub fn add(&mut self, name: impl Into<String>, src: impl Into<String>) -> FileId {
        self.files.push(SourceFile {
            name: name.into(),
            src: src.into(),
        });
        (self.files.len() - 1) as FileId
    }
    pub fn get(&self, id: FileId) -> &SourceFile {
        &self.files[id as usize]
    }
    /// 1-based (line, column); column counts chars, not bytes.
    pub fn line_col(&self, id: FileId, offset: u32) -> (usize, usize) {
        let src = &self.get(id).src;
        let off = (offset as usize).min(src.len());
        let before = &src[..off];
        let line = before.matches('\n').count() + 1;
        let line_start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
        (line, src[line_start..off].chars().count() + 1)
    }
}

// ---------------------------------------------------------------- diagnostics

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Debug)]
pub struct Diag {
    pub severity: Severity,
    pub msg: String, // Vietnamese, e.g. "biến `bag` đã bị move"
    pub span: Span,
    pub notes: Vec<(Span, String)>, // secondary labels
    pub help: Option<String>,       // "cách sửa: ..." (N7)
}

impl Diag {
    pub fn error(span: Span, msg: impl Into<String>) -> Diag {
        Diag {
            severity: Severity::Error,
            msg: msg.into(),
            span,
            notes: vec![],
            help: None,
        }
    }
    pub fn warning(span: Span, msg: impl Into<String>) -> Diag {
        Diag {
            severity: Severity::Warning,
            msg: msg.into(),
            span,
            notes: vec![],
            help: None,
        }
    }
    pub fn note(mut self, span: Span, msg: impl Into<String>) -> Diag {
        self.notes.push((span, msg.into()));
        self
    }
    pub fn help(mut self, msg: impl Into<String>) -> Diag {
        self.help = Some(msg.into());
        self
    }

    /// Renders like:
    /// ```text
    /// lỗi: biến `bag` đã bị move
    ///   --> main.dg:12:11
    ///    |
    /// 12 |     print(count(bag))
    ///    |           ^^^^^^^^^^
    ///    = ghi chú (main.dg:11:21): move tại đây
    ///    = cách sửa: ...
    /// ```
    pub fn render(&self, sm: &SourceMap) -> String {
        let kind = match self.severity {
            Severity::Error => "lỗi",
            Severity::Warning => "cảnh báo",
        };
        let mut out = format!("{kind}: {}\n", self.msg);
        let f = sm.get(self.span.file);
        let (line, col) = sm.line_col(self.span.file, self.span.lo);
        out += &format!("  --> {}:{}:{}\n", f.name, line, col);
        if let Some(text) = f.src.lines().nth(line - 1) {
            let w = line.to_string().len();
            let (_, end_col) = sm.line_col(self.span.file, self.span.hi);
            let (end_line, _) = sm.line_col(self.span.file, self.span.hi);
            let line_chars = text.chars().count();
            let carets = if end_line == line && end_col > col {
                end_col - col
            } else {
                (line_chars + 1).saturating_sub(col).max(1)
            };
            out += &format!(
                "{:w$} |\n{line} | {text}\n{:w$} | {}{}\n",
                "",
                "",
                " ".repeat(col - 1),
                "^".repeat(carets.max(1))
            );
        }
        for (sp, n) in &self.notes {
            let (l, c) = sm.line_col(sp.file, sp.lo);
            out += &format!("   = ghi chú ({}:{l}:{c}): {n}\n", sm.get(sp.file).name);
        }
        if let Some(h) = &self.help {
            out += &format!("   = cách sửa: {h}\n");
        }
        out
    }
}

// ---------------------------------------------------------------- AST

/// Unique per parsed file set; `dg-front` keys side tables by it. Parser assigns
/// increasing ids starting at the `first_id` it is given (see dg-parse API).
pub type NodeId = u32;

#[derive(Clone, Debug)]
pub struct Module {
    pub file: FileId,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug)]
pub struct Attr {
    pub name: String,    // "safe", "export_python", "unchecked", "extern"
    pub args: Vec<Expr>, // `@extern("dg_fs_read")` -> [Str]
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ItemKind {
    Import(Import),
    Fn(FnDecl),
    Struct(StructDecl),
    Enum(EnumDecl),
    Trait(TraitDecl),
    Impl(ImplDecl),
    /// `const NAME: T = <const expr>` — phase 3: only in generated C bindings (and std).
    Const {
        name: String,
        ty: TypeExpr,
        value: Expr,
    },
    /// `when <cond>:` at top level; evaluated by dg-front against the target.
    When {
        cond: Expr,
        items: Vec<Item>,
    },
}

#[derive(Clone, Debug)]
pub struct Item {
    pub attrs: Vec<Attr>,
    pub kind: ItemKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportKind {
    Module, // import std.fs            -> path ["std","fs"], name used: alias or last segment
    C,      // import c "raylib.h"      -> path [header]
    Cpp,
    Rust, // import rust "mycrate"
    Py,   // import py "numpy" as np
}

#[derive(Clone, Debug)]
pub struct Import {
    pub kind: ImportKind,
    pub path: Vec<String>,
    pub alias: Option<String>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Generic {
    pub name: String,
    pub bounds: Vec<TypeExpr>, // `T: Ord + Area`
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamMode {
    Borrow, // default: read-only borrow
    Inout,  // exclusive mutable borrow
    Owned,  // move
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String, // "self" for receivers
    pub mode: ParamMode,
    pub ty: Option<TypeExpr>, // None only for `self` (and lambda params, unsupported for now)
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct FnDecl {
    pub name: String,
    pub generics: Vec<Generic>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>, // None = unit
    pub ret_ref: bool,         // `-> ref T`: read-only borrow of the one borrowed parameter
    pub body: Option<Block>,   // None: trait method signature, or `@extern` fn (std only)
    pub is_async: bool,
    /// attributes of a trait method (items and impl methods carry theirs on `Item`)
    pub attrs: Vec<Attr>,
    pub span: Span, // the signature
}

#[derive(Clone, Debug)]
pub struct StructDecl {
    pub name: String,
    pub is_ref: bool, // `ref struct`
    pub generics: Vec<Generic>,
    pub fields: Vec<Field>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub ty: TypeExpr,
    /// `item: ref int` (only in a `ref struct`): holds a borrow returned by a `-> ref T` fn.
    pub is_ref: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct EnumDecl {
    pub name: String,
    pub generics: Vec<Generic>,
    pub variants: Vec<Variant>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Variant {
    pub name: String,
    pub fields: Vec<TypeExpr>, // positional payload
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct TraitDecl {
    pub name: String,
    pub generics: Vec<Generic>,
    pub methods: Vec<FnDecl>, // body None = required method
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct ImplDecl {
    pub trait_: Option<TypeExpr>, // `impl Area for Shape:` -> Some(Area)
    pub ty: TypeExpr,
    pub methods: Vec<Item>, // ItemKind::Fn only (Item so methods can carry attrs)
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum TypeExpr {
    /// `int`, `Player`, `fs.Error` (path ["fs","Error"]), `list[T]`, `Result[T, E]`.
    Named {
        path: Vec<String>,
        args: Vec<TypeExpr>,
        span: Span,
    },
    /// `(A, B)`; `()` = unit.
    Tuple { elems: Vec<TypeExpr>, span: Span },
    /// Array length in `array[T, 4]` (only valid as the second arg of `array`).
    Len { value: u64, span: Span },
    /// `fn(int, str) -> bool`; `ret: None` = unit. `send`: written `fn(..) -> R + Send` (a closure
    /// type whose values are known to capture only `Send` values).
    Fn {
        params: Vec<TypeExpr>,
        ret: Option<Box<TypeExpr>>,
        send: bool,
        /// `cfn(..) -> R`: a C function pointer (a plain code address, no environment), not a closure.
        c: bool,
        span: Span,
    },
}

impl TypeExpr {
    pub fn span(&self) -> Span {
        match self {
            TypeExpr::Named { span, .. }
            | TypeExpr::Tuple { span, .. }
            | TypeExpr::Fn { span, .. }
            | TypeExpr::Len { span, .. } => *span,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Stmt {
    pub id: NodeId,
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssignOp {
    Set,
    Add,
    Sub,
    Mul,
    Div,
    Mod, // = += -= *= /= %=
}

#[derive(Clone, Debug)]
pub enum StmtKind {
    /// `let p = e` / `var p: T = e`
    Let {
        mutable: bool,
        pat: Pat,
        ty: Option<TypeExpr>,
        value: Expr,
    },
    /// `target op value`; target is Name / Field / Index expression.
    Assign {
        target: Expr,
        op: AssignOp,
        value: Expr,
    },
    Return(Option<Expr>),
    Break,
    Continue,
    Pass,
    If {
        branches: Vec<(Expr, Block)>,
        else_: Option<Block>,
    }, // if + elifs
    While {
        cond: Expr,
        body: Block,
    },
    For {
        pat: Pat,
        iter: Expr,
        body: Block,
    },
    Match {
        scrut: Expr,
        arms: Vec<Arm>,
    },
    Unsafe(Block),
    When {
        cond: Expr,
        body: Block,
    },
    Contract(ContractKind, Expr),
    /// Local fn / struct / ... declared inside a `when` inside a function body is not
    /// supported; only statements.
    Expr(Expr),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContractKind {
    Requires,
    Ensures,
    Invariant,
}

impl ContractKind {
    pub const ALL: [ContractKind; 3] = [Self::Requires, Self::Ensures, Self::Invariant];

    pub fn word(self) -> &'static str {
        match self {
            Self::Requires => "requires",
            Self::Ensures => "ensures",
            Self::Invariant => "invariant",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Arm {
    pub pat: Pat,
    /// `Pat => <simple stmt>` is stored as a one-statement block.
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Pat {
    pub id: NodeId,
    pub kind: PatKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum PatKind {
    Wild, // _
    /// Bare identifier: a binding, OR a unit variant (`None`, `Quit`) — dg-front decides.
    Ident(String),
    /// `Some(x)`, `Shape.Circle(r)` (path ["Shape","Circle"]), `fs.Error.Io(m)`.
    Variant {
        path: Vec<String>,
        args: Vec<Pat>,
    },
    /// Qualified unit variant without parens: `Shape.Empty`.
    Path(Vec<String>),
    Lit(Lit), // 1, -1, "x", 'c', true
    Tuple(Vec<Pat>),
    Or(Vec<Pat>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Lit {
    Int(u128),    // magnitude
    NegInt(u128), // only in patterns: `-1 => ...`
    Float(f64),
    Str(String),
    Char(char),
    Bool(bool),
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub id: NodeId,
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or, // short-circuit
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Clone, Debug)]
pub enum FPart {
    Lit(String),
    Expr(Expr), // `{expr}`
    /// `{expr:spec}`; `spec` is the raw text after `:` (validated by dg-front, see DESIGN.md),
    /// `spec_span` covers it.
    Fmt {
        expr: Expr,
        spec: String,
        spec_span: Span,
    },
    /// `{expr:>{w}}`: like `Fmt`, but width/precision come from nested expressions. `spec` has
    /// each nested `{expr}` replaced by the placeholder `{}`; `args` are those expressions in order.
    FmtDyn {
        expr: Expr,
        spec: String,
        spec_span: Span,
        args: Vec<Expr>,
    },
}

#[derive(Clone, Debug)]
pub struct Arg {
    pub name: Option<String>, // `name="Dung"`
    pub value: Expr,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Lit(Lit),
    FStr(Vec<FPart>),
    Name(String),
    /// `a.b` — field access, module member (`fs.read_text`), qualified variant (`Shape.Circle`).
    Field(Box<Expr>, String),
    Call {
        callee: Box<Expr>,
        args: Vec<Arg>,
    },
    Index(Box<Expr>, Box<Expr>),
    Try(Box<Expr>), // e?
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// `then if cond else else_`
    If {
        cond: Box<Expr>,
        then: Box<Expr>,
        else_: Box<Expr>,
    },
    Tuple(Vec<Expr>),        // (a, b); `()` = unit value
    List(Vec<Expr>),         // [a, b]
    Dict(Vec<(Expr, Expr)>), // {k: v, ...}; `{}` = empty dict
    Lambda {
        is_async: bool,
        params: Vec<Param>,
        ret: Option<TypeExpr>,
        body: Block,
    },
    Await(Box<Expr>),
    Types(Vec<TypeExpr>),
}
