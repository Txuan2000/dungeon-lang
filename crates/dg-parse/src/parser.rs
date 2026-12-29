//! Recursive-descent parser (grammar.ebnf). Errors are Vietnamese, with a `help` saying how
//! to fix; recovery skips to the next line (plus any indented block hanging off it).
use crate::lexer::{lex, FRaw, Tok, Token};
use dg_ast::*;

/// An error was already pushed to `diags`.
pub struct Fail;
type P<T> = Result<T, Fail>;

pub struct Parser<'a> {
    src: &'a str,
    file: FileId,
    toks: Vec<Token>,
    pos: usize,
    last_hi: usize,
    pub next_id: NodeId,
    pub diags: Vec<Diag>,
    brace_reported: bool,
    depth: usize,
    height: usize,
}

pub const MAX_NESTING: usize = 500;

const ITEM_HELP: &str = "ở cấp ngoài cùng chỉ có `fn`, `struct`, `enum`, `trait`, `impl`, `import`, `when`; câu lệnh phải nằm trong hàm, ví dụ `fn main():`";

fn desc(t: &Tok) -> String {
    match t {
        Tok::Ident(s) => format!("`{s}`"),
        Tok::Kw(s) | Tok::Sym(s) => format!("`{s}`"),
        Tok::Int(_) | Tok::Float(_) => "số".into(),
        Tok::Str(_) => "chuỗi".into(),
        Tok::Char(_) => "ký tự".into(),
        Tok::FStr(_) => "f-string".into(),
        Tok::Newline => "cuối dòng".into(),
        Tok::Indent => "thụt lề".into(),
        Tok::Dedent => "hết khối thụt lề".into(),
        Tok::Eof => "cuối file".into(),
    }
}

impl<'a> Parser<'a> {
    pub fn new(src: &'a str, file: FileId, toks: Vec<Token>, next_id: NodeId) -> Self {
        Parser {
            src,
            file,
            toks,
            pos: 0,
            last_hi: 0,
            next_id,
            diags: vec![],
            brace_reported: false,
            depth: 0,
            height: 0,
        }
    }

    fn inside(&self, toks: Vec<Token>, next_id: NodeId) -> Self {
        Parser {
            depth: self.depth,
            ..Parser::new(self.src, self.file, toks, next_id)
        }
    }

    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> P<T>) -> P<T> {
        self.check_nesting()?;
        let beside = std::mem::take(&mut self.height);
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        self.height = beside.max(self.height + 1);
        r
    }

    fn taller(&mut self) -> P<()> {
        self.height += 1;
        self.check_nesting()
    }

    fn check_nesting(&mut self) -> P<()> {
        if self.depth + self.height < MAX_NESTING {
            return Ok(());
        }
        let span = self.cur_span();
        self.pos = self.toks.len() - 1;
        Err(self.err(
            span,
            format!("code lồng nhau hoặc nối tiếp quá {MAX_NESTING} tầng"),
            "tách bớt ra biến hoặc hàm riêng",
        ))
    }

    // ------------------------------------------------------------ token helpers

    fn tok(&self) -> &Tok {
        &self.toks[self.pos].tok
    }
    fn nth(&self, n: usize) -> &Tok {
        &self.toks[(self.pos + n).min(self.toks.len() - 1)].tok
    }
    fn lo(&self) -> usize {
        self.toks[self.pos].lo
    }
    fn sp(&self, lo: usize, hi: usize) -> Span {
        Span::new(self.file, lo, hi.max(lo))
    }
    fn cur_span(&self) -> Span {
        let t = &self.toks[self.pos];
        self.sp(t.lo, t.hi)
    }
    fn since(&self, lo: usize) -> Span {
        self.sp(lo, self.last_hi)
    }
    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if t.tok != Tok::Eof {
            self.pos += 1;
        }
        if !matches!(t.tok, Tok::Newline | Tok::Indent | Tok::Dedent | Tok::Eof) {
            self.last_hi = t.hi;
        }
        t
    }
    fn is(&self, s: &str) -> bool {
        matches!(self.tok(), Tok::Sym(x) | Tok::Kw(x) if *x == s)
    }
    fn nth_is(&self, n: usize, s: &str) -> bool {
        matches!(self.nth(n), Tok::Sym(x) | Tok::Kw(x) if *x == s)
    }
    fn is_ident(&self, name: &str) -> bool {
        matches!(self.tok(), Tok::Ident(x) if x == name)
    }
    fn eat(&mut self, s: &str) -> bool {
        let ok = self.is(s);
        if ok {
            self.bump();
        }
        ok
    }
    fn id(&mut self) -> NodeId {
        self.next_id += 1;
        self.next_id - 1
    }
    fn err(&mut self, span: Span, msg: impl Into<String>, help: impl Into<String>) -> Fail {
        self.diags.push(Diag::error(span, msg).help(help));
        Fail
    }

    /// "expected X" with targeted messages for habits from other languages.
    fn unexpected(&mut self, what: &str) -> Fail {
        let span = self.cur_span();
        match self.tok().clone() {
            Tok::Sym(";") => self.err(
                span,
                "Dungeon không dùng `;`",
                "xóa `;` — mỗi câu lệnh nằm trên một dòng riêng",
            ),
            Tok::Sym("{") => {
                self.brace_reported = true;
                self.err(
                    span,
                    "Dungeon không dùng `{` để mở khối",
                    "kết thúc dòng bằng `:` rồi thụt thân khối vào 4 dấu cách",
                )
            }
            Tok::Sym("}") => self.err(
                span,
                "Dungeon không dùng `}` để đóng khối",
                "khối kết thúc khi hết thụt lề; xóa `}`",
            ),
            Tok::Sym("<") => self.err(
                span,
                "tham số kiểu dùng ngoặc vuông, không dùng `<>`",
                "viết `fn f[T](...)`, `list[T]`",
            ),
            Tok::Kw(k) if what.contains("mẫu") => self.err(
                span,
                format!("`{k}` là từ khóa, không dùng làm tên được"),
                "đặt tên khác",
            ),
            Tok::Indent => self.err(
                span,
                "thụt lề không mong đợi",
                "bỏ thụt lề, hoặc kết thúc dòng trên bằng `:` để mở khối",
            ),
            t => {
                let found = desc(&t);
                self.err(
                    span,
                    format!("cần {what}, nhưng gặp {found}"),
                    format!("viết {what} tại đây"),
                )
            }
        }
    }
    fn expect(&mut self, s: &str) -> P<Token> {
        if self.is(s) {
            Ok(self.bump())
        } else {
            Err(self.unexpected(&format!("`{s}`")))
        }
    }
    fn ident(&mut self, what: &str) -> P<(String, Span)> {
        match self.tok().clone() {
            Tok::Ident(s) => {
                let t = self.bump();
                Ok((s, self.sp(t.lo, t.hi)))
            }
            Tok::Kw(k) => {
                let span = self.cur_span();
                Err(self.err(
                    span,
                    format!("`{k}` là từ khóa, không dùng làm tên được"),
                    "đặt tên khác",
                ))
            }
            _ => Err(self.unexpected(what)),
        }
    }
    fn end_stmt(&mut self) -> P<()> {
        if matches!(self.tok(), Tok::Newline) {
            self.bump();
            return Ok(());
        }
        let prev_dedent = self.pos > 0 && matches!(self.toks[self.pos - 1].tok, Tok::Dedent);
        if prev_dedent || matches!(self.tok(), Tok::Dedent | Tok::Eof) {
            return Ok(());
        }
        Err(self.unexpected("cuối dòng"))
    }

    /// Skip the rest of the line, plus an indented block hanging off it.
    fn sync(&mut self) {
        let mut depth = 0;
        loop {
            match self.tok() {
                Tok::Eof => return,
                Tok::Newline if depth == 0 => {
                    self.bump();
                    if !matches!(self.tok(), Tok::Indent) {
                        return;
                    }
                }
                Tok::Indent => {
                    depth += 1;
                    self.bump();
                }
                Tok::Dedent => {
                    if depth == 0 {
                        return;
                    }
                    depth -= 1;
                    self.bump();
                    if depth == 0 {
                        return;
                    }
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    /// A `}` line after a reported `{` adds no information: skip it silently.
    fn skip_close_brace(&mut self) -> bool {
        if !(self.brace_reported && self.is("}")) {
            return false;
        }
        self.bump();
        if matches!(self.tok(), Tok::Newline) {
            self.bump();
        }
        true
    }

    fn comma<T>(&mut self, close: &str, mut f: impl FnMut(&mut Self) -> P<T>) -> P<Vec<T>> {
        let mut v = vec![];
        while !self.is(close) {
            v.push(f(self)?);
            if !self.eat(",") {
                break;
            }
        }
        self.expect(close)?;
        Ok(v)
    }
    fn trailing_comma(&self) -> bool {
        self.pos >= 2 && self.toks[self.pos - 2].tok == Tok::Sym(",")
    }

    /// NEWLINE INDENT { f } DEDENT, with per-entry recovery.
    fn indented<T>(&mut self, mut f: impl FnMut(&mut Self) -> P<T>) -> P<Vec<T>> {
        if !matches!(self.tok(), Tok::Newline) {
            let span = self.cur_span();
            return Err(self.err(
                span,
                "sau `:` phải xuống dòng",
                "đưa thân khối xuống dòng mới, thụt vào 4 dấu cách",
            ));
        }
        self.bump();
        if !matches!(self.tok(), Tok::Indent) {
            let span = self.cur_span();
            return Err(self.err(
                span,
                "cần một khối thụt lề",
                "thụt các dòng của khối vào thêm 4 dấu cách so với dòng có `:`",
            ));
        }
        self.bump();
        let mut v = vec![];
        loop {
            match self.tok().clone() {
                Tok::Dedent => {
                    self.bump();
                    break;
                }
                Tok::Eof => break,
                Tok::Newline => {
                    self.bump();
                    continue;
                }
                _ if self.skip_close_brace() => continue,
                _ => {}
            }
            match f(self) {
                Ok(x) => v.push(x),
                Err(_) => self.sync(),
            }
        }
        Ok(v)
    }

    // ------------------------------------------------------------ items

    pub fn module(&mut self) -> Vec<Item> {
        let mut items = vec![];
        loop {
            match self.tok().clone() {
                Tok::Eof => break,
                Tok::Newline | Tok::Dedent => {
                    self.bump();
                }
                _ if self.skip_close_brace() => {}
                _ => match self.item() {
                    Ok(it) => items.push(it),
                    Err(_) => self.sync(),
                },
            }
        }
        items
    }

    fn attrs(&mut self) -> P<Vec<Attr>> {
        let mut attrs = vec![];
        while self.is("@") {
            let lo = self.bump().lo;
            let (name, _) = self.ident("tên thuộc tính sau `@`")?;
            let args = if self.eat("(") {
                self.comma(")", |p| p.expr())?
            } else {
                vec![]
            };
            attrs.push(Attr {
                name,
                args,
                span: self.since(lo),
            });
            self.end_stmt()?;
            while matches!(self.tok(), Tok::Newline) {
                self.bump();
            }
        }
        Ok(attrs)
    }

    fn item(&mut self) -> P<Item> {
        let lo = self.lo();
        let attrs = self.attrs()?;
        let has_extern = attrs.iter().any(|a| a.name == "extern");
        let kind = match self.tok().clone() {
            Tok::Kw("import") => ItemKind::Import(self.import()?),
            Tok::Kw("fn") => ItemKind::Fn(self.fn_decl(false, has_extern)?),
            Tok::Ident(s) if s == "def" => ItemKind::Fn(self.fn_decl(false, has_extern)?),
            Tok::Kw("async") => {
                self.bump();
                ItemKind::Fn(self.fn_decl(true, has_extern)?)
            }
            Tok::Kw("struct" | "ref") => ItemKind::Struct(self.struct_decl()?),
            // contextual keyword: `const` stays a normal identifier everywhere else
            Tok::Ident(s) if s == "const" && matches!(self.nth(1), Tok::Ident(_)) => {
                self.bump();
                let (name, _) = self.ident("tên hằng")?;
                self.expect(":")?;
                let ty = self.ty()?;
                self.expect("=")?;
                let value = self.expr()?;
                self.end_stmt()?;
                ItemKind::Const { name, ty, value }
            }
            Tok::Kw("enum") => ItemKind::Enum(self.enum_decl()?),
            Tok::Kw("trait") => ItemKind::Trait(self.trait_decl()?),
            Tok::Kw("impl") => ItemKind::Impl(self.impl_decl()?),
            Tok::Kw("when") => {
                self.bump();
                let cond = self.expr()?;
                self.expect(":")?;
                let items = self.indented(|p| p.item())?;
                ItemKind::When { cond, items }
            }
            Tok::Ident(s) if s == "class" => {
                let span = self.cur_span();
                return Err(self.err(
                    span,
                    "Dungeon không có `class`",
                    "dùng `struct` cho dữ liệu và `impl Tên:` cho phương thức",
                ));
            }
            Tok::Kw("let" | "var" | "if" | "for" | "while" | "match" | "return")
            | Tok::Ident(_) => {
                let span = self.cur_span();
                return Err(self.err(span, "câu lệnh không được nằm ngoài hàm", ITEM_HELP));
            }
            _ => {
                return Err(self.unexpected(
                    "khai báo (`fn`, `struct`, `enum`, `trait`, `impl`, `import`, `when`)",
                ))
            }
        };
        Ok(Item {
            attrs,
            kind,
            span: self.since(lo),
        })
    }

    fn import(&mut self) -> P<Import> {
        let lo = self.bump().lo;
        let kind = match (self.tok(), self.nth(1)) {
            (Tok::Ident(k), Tok::Str(_)) if k == "c" => ImportKind::C,
            (Tok::Ident(k), Tok::Str(_)) if k == "cpp" => ImportKind::Cpp,
            (Tok::Ident(k), Tok::Str(_)) if k == "rust" => ImportKind::Rust,
            (Tok::Ident(k), Tok::Str(_)) if k == "py" => ImportKind::Py,
            _ => ImportKind::Module,
        };
        let path = if kind == ImportKind::Module {
            let mut path = vec![self.ident("tên module")?.0];
            while self.eat(".") {
                path.push(self.ident("tên module")?.0);
            }
            path
        } else {
            self.bump();
            match self.bump().tok {
                Tok::Str(s) => vec![s],
                _ => unreachable!(),
            }
        };
        let alias = if self.eat("as") {
            Some(self.ident("tên viết tắt sau `as`")?.0)
        } else {
            None
        };
        let span = self.since(lo);
        self.end_stmt()?;
        Ok(Import {
            kind,
            path,
            alias,
            span,
        })
    }

    fn generics(&mut self) -> P<Vec<Generic>> {
        if self.is("<") {
            let span = self.cur_span();
            self.err(
                span,
                "tham số kiểu dùng ngoặc vuông, không dùng `<>`",
                "viết `fn f[T: Ord](...)`, `struct S[T]:`",
            );
            self.bump();
            let gs = self.comma_gt(|p| p.generic())?;
            return Ok(gs);
        }
        if !self.eat("[") {
            return Ok(vec![]);
        }
        self.comma("]", |p| p.generic())
    }
    fn generic(&mut self) -> P<Generic> {
        let (name, span) = self.ident("tên tham số kiểu")?;
        let mut bounds = vec![];
        if self.eat(":") {
            bounds.push(self.ty()?);
            while self.eat("+") {
                bounds.push(self.ty()?);
            }
        }
        Ok(Generic {
            name,
            bounds,
            span: span.to(self.since(span.lo as usize)),
        })
    }
    /// `a, b>` after a wrongly used `<`; splits `>>`.
    fn comma_gt<T>(&mut self, mut f: impl FnMut(&mut Self) -> P<T>) -> P<Vec<T>> {
        let mut v = vec![];
        while !self.is(">") && !self.is(">>") {
            v.push(f(self)?);
            if !self.eat(",") {
                break;
            }
        }
        if self.is(">>") {
            let t = &mut self.toks[self.pos];
            t.tok = Tok::Sym(">");
            t.lo += 1;
            self.last_hi = t.lo;
            return Ok(v);
        }
        self.expect(">")?;
        Ok(v)
    }

    fn fn_decl(&mut self, is_async: bool, allow_no_body: bool) -> P<FnDecl> {
        let lo = self.lo();
        if self.is_ident("def") {
            let span = self.cur_span();
            let help = if is_async {
                "dùng `async fn`"
            } else {
                "dùng `fn` để khai báo hàm"
            };
            self.err(span, "Dungeon không có `def`", help);
            self.bump();
        } else {
            self.expect("fn")?;
        }
        let (name, _) = self.ident("tên hàm")?;
        let generics = self.generics()?;
        self.expect("(")?;
        let params = self.comma(")", |p| p.param(true))?;
        let mut ret_ref = false;
        let ret = if self.eat("->") {
            ret_ref = self.eat("ref");
            Some(self.ty()?)
        } else {
            None
        };
        let span = self.since(lo);
        let body = if self.is(":") {
            self.bump();
            Some(self.block_with(&[ContractKind::Requires, ContractKind::Ensures])?)
        } else if allow_no_body && matches!(self.tok(), Tok::Newline) {
            self.bump();
            None
        } else {
            return Err(self.unexpected("`:` và thân hàm"));
        };
        Ok(FnDecl {
            name,
            generics,
            params,
            ret,
            ret_ref,
            body,
            is_async,
            attrs: vec![],
            span,
        })
    }

    fn param(&mut self, named_fn: bool) -> P<Param> {
        let lo = self.lo();
        self.no_ampersand()?;
        let mut mode = ParamMode::Borrow;
        if (self.is("inout") || self.is("owned"))
            && matches!(self.nth(1), Tok::Ident(s) if s == "self")
        {
            mode = if self.bump().tok == Tok::Kw("inout") {
                ParamMode::Inout
            } else {
                ParamMode::Owned
            };
        }
        let (name, nspan) = self.ident("tên tham số")?;
        if name == "self" {
            return Ok(Param {
                name,
                mode,
                ty: None,
                span: self.since(lo),
            });
        }
        let ty = if self.eat(":") {
            self.no_ampersand()?;
            if self.eat("inout") {
                mode = ParamMode::Inout;
            } else if self.eat("owned") {
                mode = ParamMode::Owned;
            }
            Some(self.ty()?)
        } else {
            if named_fn {
                self.err(
                    nspan,
                    format!("tham số `{name}` thiếu kiểu"),
                    format!("ghi kiểu cho tham số, ví dụ `{name}: int`"),
                );
            }
            None
        };
        Ok(Param {
            name,
            mode,
            ty,
            span: self.since(lo),
        })
    }

    /// Reports and skips a Rust-style `&` / `&mut` prefix (recoverable).
    fn no_ampersand(&mut self) -> P<()> {
        if self.is("&") {
            let lo = self.bump().lo;
            if self.is_ident("mut") {
                self.bump();
            }
            let span = self.since(lo);
            self.err(
                span,
                "Dungeon không có tham chiếu `&` / `&mut`",
                "phía gọi không viết ký hiệu; khai báo tham số mặc định (mượn đọc), `inout` (mượn sửa) hoặc `owned` (nhận sở hữu)",
            );
        }
        Ok(())
    }

    fn ty(&mut self) -> P<TypeExpr> {
        self.nested(|p| p.ty_inner())
    }
    fn ty_inner(&mut self) -> P<TypeExpr> {
        let lo = self.lo();
        if let Tok::Int(v) = *self.tok() {
            self.bump();
            return Ok(TypeExpr::Len {
                value: u64::try_from(v).unwrap_or(u64::MAX),
                span: self.since(lo),
            });
        }
        self.no_ampersand()?;
        let cfn = self.is_ident("cfn") && self.nth_is(1, "(");
        if cfn {
            self.bump();
        }
        if cfn || self.eat("fn") {
            self.expect("(")?;
            let params = self.comma(")", |p| p.ty())?;
            let ret = if self.eat("->") {
                Some(Box::new(self.ty()?))
            } else {
                None
            };
            // `+ Send` binds to the nearest `fn` type; parenthesize an inner one to avoid that
            let send = self.is("+") && matches!(self.nth(1), Tok::Ident(n) if n == "Send");
            if send {
                self.bump();
                self.bump();
            }
            return Ok(TypeExpr::Fn {
                params,
                ret,
                send,
                c: cfn,
                span: self.since(lo),
            });
        }
        if self.eat("(") {
            let elems = self.comma(")", |p| p.ty())?;
            if elems.len() == 1 && !self.trailing_comma() {
                return Ok(elems.into_iter().next().unwrap());
            }
            return Ok(TypeExpr::Tuple {
                elems,
                span: self.since(lo),
            });
        }
        let mut path = vec![self.ident("kiểu")?.0];
        while self.is(".") && matches!(self.nth(1), Tok::Ident(_)) {
            self.bump();
            path.push(self.ident("kiểu")?.0);
        }
        let args = if self.eat("[") {
            self.comma("]", |p| p.ty())?
        } else if self.is("<") {
            let lt = self.bump();
            let args = self.comma_gt(|p| p.ty())?;
            let inner = self.src[lt.hi..self.last_hi.max(lt.hi)]
                .strip_suffix('>')
                .unwrap_or_default()
                .trim();
            let name = path.join(".");
            let fixed = match name.as_str() {
                "Vec" => "list",
                "HashMap" | "BTreeMap" => "dict",
                n => n,
            };
            self.err(
                self.sp(lo, self.last_hi),
                "kiểu generic dùng ngoặc vuông, không dùng `<>`",
                format!("viết `{fixed}[{inner}]`"),
            );
            args
        } else {
            vec![]
        };
        Ok(TypeExpr::Named {
            path,
            args,
            span: self.since(lo),
        })
    }

    fn struct_decl(&mut self) -> P<StructDecl> {
        let lo = self.lo();
        let is_ref = self.eat("ref");
        self.expect("struct")?;
        let (name, _) = self.ident("tên struct")?;
        let generics = self.generics()?;
        let span = self.since(lo);
        // `struct sqlite3` with no body: opaque C type (only accepted in C bindings)
        if matches!(self.tok(), Tok::Newline | Tok::Eof) {
            self.end_stmt()?;
            return Ok(StructDecl {
                name,
                is_ref,
                generics,
                fields: vec![],
                span,
            });
        }
        self.expect(":")?;
        let fields = self.indented(|p| {
            let (name, nspan) = p.ident("tên field")?;
            p.expect(":")?;
            let is_ref = p.eat("ref");
            let ty = p.ty()?;
            let span = p.since(nspan.lo as usize);
            p.end_stmt()?;
            Ok(Field {
                name,
                ty,
                is_ref,
                span,
            })
        })?;
        Ok(StructDecl {
            name,
            is_ref,
            generics,
            fields,
            span,
        })
    }

    fn enum_decl(&mut self) -> P<EnumDecl> {
        let lo = self.bump().lo;
        let (name, _) = self.ident("tên enum")?;
        let generics = self.generics()?;
        let span = self.since(lo);
        self.expect(":")?;
        let variants = self.indented(|p| {
            let (name, nspan) = p.ident("tên variant")?;
            let fields = if p.eat("(") {
                p.comma(")", |p| p.ty())?
            } else {
                vec![]
            };
            let span = p.since(nspan.lo as usize);
            p.end_stmt()?;
            Ok(Variant { name, fields, span })
        })?;
        Ok(EnumDecl {
            name,
            generics,
            variants,
            span,
        })
    }

    fn trait_decl(&mut self) -> P<TraitDecl> {
        let lo = self.bump().lo;
        let (name, _) = self.ident("tên trait")?;
        let generics = self.generics()?;
        let span = self.since(lo);
        self.expect(":")?;
        let methods = self.indented(|p| {
            let attrs = p.attrs()?;
            let is_async = p.eat("async");
            let mut f = p.fn_decl(is_async, true)?;
            f.attrs = attrs;
            Ok(f)
        })?;
        Ok(TraitDecl {
            name,
            generics,
            methods,
            span,
        })
    }

    fn impl_decl(&mut self) -> P<ImplDecl> {
        let lo = self.bump().lo;
        let first = self.ty()?;
        let (trait_, ty) = if self.eat("for") {
            (Some(first), self.ty()?)
        } else {
            (None, first)
        };
        let span = self.since(lo);
        self.expect(":")?;
        let methods = self.indented(|p| {
            let it = p.item()?;
            if !matches!(it.kind, ItemKind::Fn(_)) {
                return Err(p.err(
                    it.span,
                    "trong `impl` chỉ được khai báo `fn`",
                    "đưa khai báo này ra cấp ngoài cùng",
                ));
            }
            Ok(it)
        })?;
        Ok(ImplDecl {
            trait_,
            ty,
            methods,
            span,
        })
    }

    // ------------------------------------------------------------ statements

    fn block(&mut self) -> P<Block> {
        self.block_with(&[])
    }

    fn block_with(&mut self, contracts: &[ContractKind]) -> P<Block> {
        let lo = self.last_hi;
        let mut at_start = true;
        let stmts = self.indented(|p| {
            let kind = p.contract_word().filter(|k| contracts.contains(k));
            at_start &= kind.is_some();
            match kind {
                Some(kind) if at_start => p.contract(kind),
                _ => p.stmt(),
            }
        })?;
        Ok(Block {
            stmts,
            span: self.sp(lo, self.last_hi),
        })
    }

    fn contract_word(&self) -> Option<ContractKind> {
        let Tok::Ident(word) = self.tok() else {
            return None;
        };
        let kind = ContractKind::ALL.into_iter().find(|k| k.word() == word)?;
        let used_as_a_name = matches!(
            self.nth(1),
            Tok::Newline
                | Tok::Dedent
                | Tok::Eof
                | Tok::Sym(
                    "=" | "+="
                        | "-="
                        | "*="
                        | "/="
                        | "%="
                        | "."
                        | "["
                        | ":"
                        | ","
                        | ")"
                        | "?"
                        | "=="
                )
        );
        (!used_as_a_name).then_some(kind)
    }

    fn contract(&mut self, kind: ContractKind) -> P<Stmt> {
        let lo = self.bump().lo;
        let cond = self.expr()?;
        self.end_stmt()?;
        Ok(self.mk_stmt(StmtKind::Contract(kind, cond), lo))
    }

    fn mk_stmt(&mut self, kind: StmtKind, lo: usize) -> Stmt {
        Stmt {
            id: self.id(),
            kind,
            span: self.since(lo),
        }
    }

    fn stmt(&mut self) -> P<Stmt> {
        self.nested(|p| p.stmt_inner())
    }
    fn stmt_inner(&mut self) -> P<Stmt> {
        let lo = self.lo();
        let span = self.cur_span();
        let next = self.nth(1).clone();
        let next_is_word = matches!(
            next,
            Tok::Ident(_) | Tok::Kw(_) | Tok::Str(_) | Tok::FStr(_)
        );
        match self.tok().clone() {
            Tok::Kw("let" | "var") => self.let_stmt(),
            Tok::Kw("if") => self.if_stmt(),
            Tok::Kw("while") => {
                self.bump();
                let cond = self.expr()?;
                self.expect(":")?;
                let body = self.block_with(&[ContractKind::Invariant])?;
                Ok(self.mk_stmt(StmtKind::While { cond, body }, lo))
            }
            Tok::Kw("for") => {
                self.bump();
                let pat = self.pat()?;
                self.expect("in")?;
                let iter = self.expr()?;
                self.expect(":")?;
                let body = self.block_with(&[ContractKind::Invariant])?;
                Ok(self.mk_stmt(StmtKind::For { pat, iter, body }, lo))
            }
            Tok::Kw("match") => {
                self.bump();
                let scrut = self.expr()?;
                self.expect(":")?;
                let arms = self.indented(|p| p.arm())?;
                Ok(self.mk_stmt(StmtKind::Match { scrut, arms }, lo))
            }
            Tok::Kw("unsafe") => {
                self.bump();
                self.expect(":")?;
                let b = self.block()?;
                Ok(self.mk_stmt(StmtKind::Unsafe(b), lo))
            }
            Tok::Kw("when") => {
                self.bump();
                let cond = self.expr()?;
                self.expect(":")?;
                let body = self.block()?;
                Ok(self.mk_stmt(StmtKind::When { cond, body }, lo))
            }
            Tok::Kw("elif" | "else") => Err(self.err(
                span,
                "`elif`/`else` không đi sau `if` nào",
                "kiểm tra thụt lề: `elif`/`else` phải thẳng cột với `if`",
            )),
            Tok::Kw("fn" | "struct" | "enum" | "trait" | "impl" | "import")
                if !matches!(next, Tok::Sym("(")) =>
            {
                Err(self.err(
                    span,
                    "không khai báo được bên trong thân hàm",
                    "đưa khai báo này ra cấp ngoài cùng của file",
                ))
            }
            Tok::Kw("async") => Err(self.err(
                span,
                "không khai báo được hàm bên trong thân hàm",
                "đưa `async fn` ra cấp ngoài cùng của file",
            )),
            Tok::Ident(s) => match s.as_str() {
                "requires" | "ensures" if next_is_word => Err(self.err(
                    span,
                    format!("`{s}` chỉ đứng ở đầu thân hàm có tên"),
                    "đưa dòng này lên ngay dưới chữ ký hàm, trước mọi câu lệnh khác",
                )),
                "invariant" if next_is_word => Err(self.err(
                    span,
                    "`invariant` chỉ đứng ở đầu thân vòng lặp",
                    "đưa dòng này lên ngay dưới `while ...:` hoặc `for ...:`, trước mọi câu lệnh khác",
                )),
                "def" => Err(self.err(
                    span,
                    "Dungeon không có `def`",
                    "dùng `fn` (và khai báo hàm ở cấp ngoài cùng)",
                )),
                "class" => Err(self.err(
                    span,
                    "Dungeon không có `class`",
                    "dùng `struct` + `impl`, ở cấp ngoài cùng",
                )),
                "try" | "except" | "finally" if matches!(next, Tok::Sym(":")) || next_is_word => {
                    Err(self.err(
                        span,
                        format!("Dungeon không có exception (`{s}`)"),
                        "trả về `Result[T, E]` và dùng `?` để chuyển lỗi lên hàm gọi",
                    ))
                }
                "raise" | "throw" if next_is_word => Err(self.err(
                    span,
                    format!("Dungeon không có exception (`{s}`)"),
                    "trả về `Err(...)` trong hàm có kiểu `Result[T, E]`",
                )),
                "go" if next_is_word => Err(self.err(
                    span,
                    "Dungeon không có goroutine (`go`)",
                    "dùng `thread.scope(fn(s): ...)` hoặc `async fn`",
                )),
                _ => self.simple_stmt(),
            },
            _ => self.simple_stmt(),
        }
    }

    /// expression / assignment / return / break / continue, then end of line.
    fn simple_stmt(&mut self) -> P<Stmt> {
        let lo = self.lo();
        let kind = if self.eat("return") {
            let v = if matches!(
                self.tok(),
                Tok::Newline | Tok::Dedent | Tok::Eof | Tok::Sym(";")
            ) {
                None
            } else {
                Some(self.expr()?)
            };
            StmtKind::Return(v)
        } else if self.eat("break") {
            StmtKind::Break
        } else if self.eat("continue") {
            StmtKind::Continue
        } else if self.eat("pass") {
            StmtKind::Pass
        } else {
            let e = self.expr()?;
            let op = match self.tok() {
                Tok::Sym("=") => Some(AssignOp::Set),
                Tok::Sym("+=") => Some(AssignOp::Add),
                Tok::Sym("-=") => Some(AssignOp::Sub),
                Tok::Sym("*=") => Some(AssignOp::Mul),
                Tok::Sym("/=") => Some(AssignOp::Div),
                Tok::Sym("%=") => Some(AssignOp::Mod),
                _ => None,
            };
            match op {
                Some(op) => {
                    if !matches!(
                        e.kind,
                        ExprKind::Name(_) | ExprKind::Field(..) | ExprKind::Index(..)
                    ) {
                        self.err(
                            e.span,
                            "không gán được vào biểu thức này",
                            "vế trái phải là biến, field (`a.b`) hoặc phần tử (`xs[i]`)",
                        );
                    }
                    self.bump();
                    let value = self.expr()?;
                    StmtKind::Assign {
                        target: e,
                        op,
                        value,
                    }
                }
                None => StmtKind::Expr(e),
            }
        };
        let s = self.mk_stmt(kind, lo);
        self.end_stmt()?;
        Ok(s)
    }

    fn let_stmt(&mut self) -> P<Stmt> {
        let lo = self.lo();
        let mut mutable = self.bump().tok == Tok::Kw("var");
        if !mutable && self.is_ident("mut") && matches!(self.nth(1), Tok::Ident(_) | Tok::Sym("("))
        {
            let span = self.sp(lo, self.toks[self.pos].hi);
            self.err(
                span,
                "Dungeon không có `let mut`",
                "dùng `var` cho biến thay đổi được: `var x = ...`",
            );
            self.bump();
            mutable = true;
        }
        let pat = self.pat()?;
        let ty = if self.eat(":") {
            Some(self.ty()?)
        } else {
            None
        };
        if !self.is("=") {
            let span = self.cur_span();
            return Err(self.err(
                span,
                "biến phải được khởi tạo khi khai báo",
                "viết `= giá_trị` sau tên biến",
            ));
        }
        self.bump();
        let value = self.expr()?;
        let s = self.mk_stmt(
            StmtKind::Let {
                mutable,
                pat,
                ty,
                value,
            },
            lo,
        );
        self.end_stmt()?;
        Ok(s)
    }

    fn if_stmt(&mut self) -> P<Stmt> {
        let lo = self.bump().lo;
        let mut branches = vec![];
        let cond = self.expr()?;
        self.expect(":")?;
        branches.push((cond, self.block()?));
        let mut else_ = None;
        loop {
            if self.eat("elif") {
            } else if self.is("else") && self.nth_is(1, "if") {
                let span = self.sp(self.lo(), self.toks[self.pos + 1].hi);
                self.err(span, "Dungeon không có `else if`", "dùng `elif`");
                self.bump();
                self.bump();
            } else if self.eat("else") {
                self.expect(":")?;
                else_ = Some(self.block()?);
                break;
            } else {
                break;
            }
            self.taller()?;
            let cond = self.expr()?;
            self.expect(":")?;
            branches.push((cond, self.block()?));
        }
        Ok(self.mk_stmt(StmtKind::If { branches, else_ }, lo))
    }

    fn arm(&mut self) -> P<Arm> {
        let lo = self.lo();
        let pat = self.pat()?;
        if !self.is("=>") {
            let span = self.cur_span();
            return Err(self.err(
                span,
                format!("cần `=>` sau mẫu, nhưng gặp {}", desc(self.tok())),
                "viết nhánh dạng `Mẫu => biểu_thức` hoặc `Mẫu =>` rồi khối thụt lề",
            ));
        }
        self.bump();
        let body = if matches!(self.tok(), Tok::Newline) {
            self.block()?
        } else {
            let s = self.simple_stmt()?;
            Block {
                span: s.span,
                stmts: vec![s],
            }
        };
        Ok(Arm {
            pat,
            body,
            span: self.since(lo),
        })
    }

    // ------------------------------------------------------------ patterns

    fn pat(&mut self) -> P<Pat> {
        let lo = self.lo();
        let first = self.pat_one()?;
        if !self.is("|") {
            return Ok(first);
        }
        let mut alts = vec![first];
        while self.eat("|") {
            alts.push(self.pat_one()?);
        }
        Ok(Pat {
            id: self.id(),
            kind: PatKind::Or(alts),
            span: self.since(lo),
        })
    }

    fn pat_one(&mut self) -> P<Pat> {
        self.nested(|p| p.pat_inner())
    }
    fn pat_inner(&mut self) -> P<Pat> {
        let lo = self.lo();
        let kind = match self.tok().clone() {
            Tok::Ident(s) if s == "_" => {
                self.bump();
                PatKind::Wild
            }
            Tok::Ident(s) => {
                self.bump();
                let mut path = vec![s];
                while self.is(".") {
                    self.bump();
                    path.push(self.ident("tên sau `.`")?.0);
                }
                if self.eat("(") {
                    PatKind::Variant {
                        path,
                        args: self.comma(")", |p| p.pat())?,
                    }
                } else if path.len() == 1 {
                    PatKind::Ident(path.pop().unwrap())
                } else {
                    PatKind::Path(path)
                }
            }
            Tok::Sym("-") => {
                self.bump();
                match self.bump().tok {
                    Tok::Int(v) => PatKind::Lit(Lit::NegInt(v)),
                    Tok::Float(f) => PatKind::Lit(Lit::Float(-f)),
                    _ => {
                        let span = self.since(lo);
                        return Err(self.err(
                            span,
                            "sau `-` trong mẫu phải là số",
                            "viết ví dụ `-1 => ...`",
                        ));
                    }
                }
            }
            Tok::Sym("(") => {
                self.bump();
                let mut ps = self.comma(")", |p| p.pat())?;
                if ps.len() == 1 && !self.trailing_comma() {
                    return Ok(ps.pop().unwrap());
                }
                PatKind::Tuple(ps)
            }
            t => match self.lit(&t) {
                Some(l) => {
                    self.bump();
                    PatKind::Lit(l)
                }
                None => return Err(self.unexpected("mẫu (pattern)")),
            },
        };
        Ok(Pat {
            id: self.id(),
            kind,
            span: self.since(lo),
        })
    }

    fn lit(&self, t: &Tok) -> Option<Lit> {
        Some(match t {
            Tok::Int(v) => Lit::Int(*v),
            Tok::Float(f) => Lit::Float(*f),
            Tok::Str(s) => Lit::Str(s.clone()),
            Tok::Char(c) => Lit::Char(*c),
            Tok::Kw("true") => Lit::Bool(true),
            Tok::Kw("false") => Lit::Bool(false),
            _ => return None,
        })
    }

    // ------------------------------------------------------------ expressions

    fn mk(&mut self, kind: ExprKind, lo: usize) -> Expr {
        Expr {
            id: self.id(),
            kind,
            span: self.since(lo),
        }
    }
    fn bin(&mut self, op: BinOp, l: Expr, r: Expr) -> Expr {
        let span = l.span.to(r.span);
        Expr {
            id: self.id(),
            kind: ExprKind::Binary(op, Box::new(l), Box::new(r)),
            span,
        }
    }

    pub fn expr(&mut self) -> P<Expr> {
        self.nested(|p| p.expr_inner())
    }
    fn expr_inner(&mut self) -> P<Expr> {
        let t = self.or_expr()?;
        if self.eat("if") {
            let cond = self.or_expr()?;
            self.expect("else")?;
            let e = self.expr()?;
            let span = t.span.to(e.span);
            return Ok(Expr {
                id: self.id(),
                kind: ExprKind::If {
                    cond: Box::new(cond),
                    then: Box::new(t),
                    else_: Box::new(e),
                },
                span,
            });
        }
        Ok(t)
    }
    fn or_expr(&mut self) -> P<Expr> {
        let mut l = self.and_expr()?;
        while self.eat("or") {
            self.taller()?;
            let r = self.and_expr()?;
            l = self.bin(BinOp::Or, l, r);
        }
        Ok(l)
    }
    fn and_expr(&mut self) -> P<Expr> {
        let mut l = self.not_expr()?;
        while self.eat("and") {
            self.taller()?;
            let r = self.not_expr()?;
            l = self.bin(BinOp::And, l, r);
        }
        Ok(l)
    }
    fn not_expr(&mut self) -> P<Expr> {
        let lo = self.lo();
        if self.eat("not") {
            let e = self.nested(|p| p.not_expr())?;
            return Ok(self.mk(ExprKind::Unary(UnOp::Not, Box::new(e)), lo));
        }
        let l = self.binary(0)?;
        let Some(op) = self.cmp_op() else {
            return Ok(l);
        };
        self.bump();
        let r = self.binary(0)?;
        let e = self.bin(op, l, r);
        if self.cmp_op().is_some() {
            let span = self.cur_span();
            self.err(
                span,
                "không nối chuỗi phép so sánh",
                "tách ra, ví dụ `a < b and b < c`",
            );
        }
        Ok(e)
    }
    fn cmp_op(&self) -> Option<BinOp> {
        Some(match self.tok() {
            Tok::Sym("==") => BinOp::Eq,
            Tok::Sym("!=") => BinOp::Ne,
            Tok::Sym("<") => BinOp::Lt,
            Tok::Sym("<=") => BinOp::Le,
            Tok::Sym(">") => BinOp::Gt,
            Tok::Sym(">=") => BinOp::Ge,
            _ => return None,
        })
    }
    /// Levels 0..6: | ^ & (<< >>) (+ -) (* / %), then unary.
    fn binary(&mut self, level: usize) -> P<Expr> {
        const LEVELS: &[&[(&str, BinOp)]] = &[
            &[("|", BinOp::BitOr)],
            &[("^", BinOp::BitXor)],
            &[("&", BinOp::BitAnd)],
            &[("<<", BinOp::Shl), (">>", BinOp::Shr)],
            &[("+", BinOp::Add), ("-", BinOp::Sub)],
            &[("*", BinOp::Mul), ("/", BinOp::Div), ("%", BinOp::Mod)],
        ];
        if level == LEVELS.len() {
            return self.unary();
        }
        let mut l = self.binary(level + 1)?;
        while let Some(&(_, op)) = LEVELS[level].iter().find(|(s, _)| self.is(s)) {
            self.bump();
            self.taller()?;
            let r = self.binary(level + 1)?;
            l = self.bin(op, l, r);
        }
        Ok(l)
    }
    fn unary(&mut self) -> P<Expr> {
        let lo = self.lo();
        if self.eat("-") {
            let e = self.nested(|p| p.unary())?;
            return Ok(self.mk(ExprKind::Unary(UnOp::Neg, Box::new(e)), lo));
        }
        if self.is("!") {
            let span = self.cur_span();
            self.err(span, "Dungeon không dùng `!` để phủ định", "dùng `not`");
            self.bump();
            let e = self.nested(|p| p.unary())?;
            return Ok(self.mk(ExprKind::Unary(UnOp::Not, Box::new(e)), lo));
        }
        if self.is("&") {
            self.no_ampersand()?;
            return self.nested(|p| p.unary());
        }
        if self.eat("await") {
            // `await f()?` is `(await f())?`: the `?` applies to the awaited value
            let e = self.postfix_ex(false)?;
            let mut a = self.mk(ExprKind::Await(Box::new(e)), lo);
            while self.eat("?") {
                self.taller()?;
                a = self.mk(ExprKind::Try(Box::new(a)), lo);
            }
            return Ok(a);
        }
        self.postfix()
    }
    fn postfix(&mut self) -> P<Expr> {
        self.postfix_ex(true)
    }
    fn postfix_ex(&mut self, allow_try: bool) -> P<Expr> {
        let lo = self.lo();
        let mut e = self.primary()?;
        loop {
            if ["(", "[", ".", "?"].iter().any(|s| self.is(s)) {
                self.taller()?;
            }
            if self.eat(".") {
                let name = match self.tok().clone() {
                    Tok::Int(v) => {
                        self.bump();
                        v.to_string()
                    }
                    _ => self.ident("tên field/phương thức sau `.`")?.0,
                };
                e = self.mk(ExprKind::Field(Box::new(e), name), lo);
            } else if self.eat("(") {
                let args = self.comma(")", |p| p.arg())?;
                e = self.mk(
                    ExprKind::Call {
                        callee: Box::new(e),
                        args,
                    },
                    lo,
                );
            } else if self.eat("[") {
                let i = self.index_or_types()?;
                e = self.mk(ExprKind::Index(Box::new(e), Box::new(i)), lo);
            } else if allow_try && self.eat("?") {
                e = self.mk(ExprKind::Try(Box::new(e)), lo);
            } else if self.is("!") && matches!(e.kind, ExprKind::Name(_)) {
                let ExprKind::Name(n) = &e.kind else {
                    unreachable!()
                };
                let help = match n.as_str() {
                    "println" | "print" | "eprintln" => "dùng hàm `print(...)`".to_string(),
                    "vec" => "dùng list literal `[...]`".to_string(),
                    "format" => "dùng f-string `f\"...{x}...\"`".to_string(),
                    "panic" | "unreachable" | "todo" => "dùng hàm `panic(\"...\")`".to_string(),
                    _ => format!("gọi hàm thường `{n}(...)`"),
                };
                let span = e.span.to(self.cur_span());
                self.err(span, format!("Dungeon không có macro (`{n}!`)"), help);
                self.bump();
            } else {
                return Ok(e);
            }
        }
    }
    fn index_or_types(&mut self) -> P<Expr> {
        let lo = self.lo();
        let start = (self.pos, self.last_hi, self.diags.len());
        let value = self.expr().and_then(|e| self.expect("]").map(|_| e));
        if value.is_ok() {
            return value;
        }
        let failed = (self.pos, self.last_hi);
        let errors = self.diags.split_off(start.2);
        (self.pos, self.last_hi) = (start.0, start.1);
        if let Ok(types) = self.comma("]", |p| p.ty()) {
            if !types.is_empty() && self.diags.len() == start.2 {
                return Ok(self.mk(ExprKind::Types(types), lo));
            }
        }
        self.diags.truncate(start.2);
        self.diags.extend(errors);
        (self.pos, self.last_hi) = failed;
        value
    }
    fn arg(&mut self) -> P<Arg> {
        let lo = self.lo();
        let name = match (self.tok(), self.nth(1)) {
            (Tok::Ident(n), Tok::Sym("=")) => {
                let n = n.clone();
                self.bump();
                self.bump();
                Some(n)
            }
            _ => None,
        };
        let value = self.expr()?;
        Ok(Arg {
            name,
            value,
            span: self.since(lo),
        })
    }

    fn primary(&mut self) -> P<Expr> {
        let lo = self.lo();
        let t = self.tok().clone();
        if let Some(l) = self.lit(&t) {
            self.bump();
            return Ok(self.mk(ExprKind::Lit(l), lo));
        }
        let kind = match t {
            Tok::FStr(parts) => {
                self.bump();
                ExprKind::FStr(self.fstring(parts))
            }
            Tok::Ident(n) => {
                let span = self.cur_span();
                self.bump();
                if n == "null" || n == "nil" {
                    self.err(
                        span,
                        format!("Dungeon không có `{n}`"),
                        "dùng `None` (kiểu `Option[T]`)",
                    );
                    ExprKind::Name("None".into())
                } else {
                    ExprKind::Name(n)
                }
            }
            Tok::Sym("(") => {
                self.bump();
                let mut es = self.comma(")", |p| p.expr())?;
                if es.len() == 1 && !self.trailing_comma() {
                    return Ok(es.pop().unwrap());
                }
                ExprKind::Tuple(es)
            }
            Tok::Sym("[") => {
                self.bump();
                ExprKind::List(self.comma("]", |p| p.expr())?)
            }
            // The lexer only lets `{` reach expression position as a dict bracket.
            Tok::Sym("{") => {
                self.bump();
                ExprKind::Dict(self.comma("}", |p| {
                    let k = p.expr()?;
                    if !p.is(":") {
                        let span = p.cur_span();
                        return Err(p.err(
                            span,
                            format!("cần `:` sau khóa của dict, nhưng gặp {}", desc(p.tok())),
                            "viết dict dạng `{khóa: giá_trị, ...}` (Dungeon không có set literal)",
                        ));
                    }
                    p.bump();
                    Ok((k, p.expr()?))
                })?)
            }
            Tok::Kw("fn") | Tok::Kw("async") => {
                let is_async = self.eat("async");
                self.expect("fn")?;
                self.expect("(")?;
                let params = self.comma(")", |p| p.param(false))?;
                let ret = if self.eat("->") {
                    Some(self.ty()?)
                } else {
                    None
                };
                self.expect(":")?;
                let body = if matches!(self.tok(), Tok::Newline) {
                    self.block()?
                } else {
                    let elo = self.lo();
                    let e = self.expr()?;
                    let s = self.mk_stmt(StmtKind::Expr(e), elo);
                    Block {
                        span: s.span,
                        stmts: vec![s],
                    }
                };
                ExprKind::Lambda {
                    is_async,
                    params,
                    ret,
                    body,
                }
            }
            _ => return Err(self.unexpected("biểu thức")),
        };
        Ok(self.mk(kind, lo))
    }

    fn fstring(&mut self, parts: Vec<FRaw>) -> Vec<FPart> {
        let mut out = vec![];
        for p in parts {
            match p {
                FRaw::Lit(s) => out.push(FPart::Lit(s)),
                p @ (FRaw::Expr(..) | FRaw::ExprDyn(..)) => {
                    let (a, b, spec, nested) = match p {
                        FRaw::Expr(a, b, s) => (a, b, s, vec![]),
                        FRaw::ExprDyn(a, b, s, n) => (a, b, Some(s), n),
                        FRaw::Lit(_) => unreachable!(),
                    };
                    if self.src[a..b].trim().is_empty() {
                        self.err(
                            self.sp(a - 1, b + 1),
                            "biểu thức trống trong f-string",
                            "viết biểu thức trong `{}`, hoặc `{{` để in dấu `{`",
                        );
                        continue;
                    }
                    let (toks, diags) = lex(self.file, self.src, a, b, true);
                    self.diags.extend(diags);
                    let mut sub = self.inside(toks, self.next_id);
                    if let Ok(expr) = sub.expr() {
                        if !matches!(sub.tok(), Tok::Eof) {
                            let what = if spec.is_some() {
                                "`:` hoặc `}`"
                            } else {
                                "`}`"
                            };
                            sub.unexpected(what);
                        }
                        let mut args = vec![];
                        let mut text = String::new();
                        if let Some((s, e)) = spec {
                            let mut at = s;
                            for &(na, nb) in &nested {
                                text.push_str(&self.src[at..na - 1]);
                                text.push_str("{}");
                                at = nb + 1;
                                let (toks, diags) = lex(self.file, self.src, na, nb, true);
                                self.diags.extend(diags);
                                let mut ns = self.inside(toks, sub.next_id);
                                if let Ok(x) = ns.expr() {
                                    if !matches!(ns.tok(), Tok::Eof) {
                                        ns.unexpected("`}`");
                                    }
                                    args.push(x);
                                }
                                sub.next_id = ns.next_id;
                                self.diags.append(&mut ns.diags);
                            }
                            text.push_str(&self.src[at..e]);
                        }
                        out.push(match spec {
                            Some((s, e)) if !nested.is_empty() => FPart::FmtDyn {
                                expr,
                                spec: text,
                                spec_span: self.sp(s, e),
                                args,
                            },
                            Some((s, e)) => FPart::Fmt {
                                expr,
                                spec: self.src[s..e].to_string(),
                                spec_span: self.sp(s, e),
                            },
                            None => FPart::Expr(expr),
                        });
                    }
                    self.height = self.height.max(sub.height);
                    self.next_id = sub.next_id;
                    self.diags.append(&mut sub.diags);
                }
            }
        }
        out
    }
}
