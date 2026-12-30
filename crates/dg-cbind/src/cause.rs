use crate::{KEYWORDS, R_BASELINE, R_NOT_PROJECT};

pub struct Skipped {
    pub name: String,
    pub why: String,
    pub fix: String,
    pub noted: bool,
    pub through_functions: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cause {
    Underscore,
    Baseline,
    NotProject,
    Duplicate,
    Inline,
    MacroFn(String),
    Macro(String),
    Untranslated(String),
    StaticVar,
    VolatileGlobal(Option<String>),
    UncheckedGlobal,
    Volatile,
    VolatileField(Option<String>),
    BitField(String),
    ThroughFunctions(String, String),
    FieldsThroughFunctions,
    NameTaken(String),
    Atomic,
    LongDouble,
    WideNumber(String),
    Complex,
    Vector,
    VaList,
    VariadicCallback,
    FnPointerArray,
    FnPointerGlobal,
    FlexibleArray,
    ArrayPointerField,
    KeywordField,
    AnonymousField,
    Aligned(u32),
    ByValue(String),
    BitFields,
    OverAligned,
    ConstMember,
    NoFields,
    Typedef(String),
    Unknown(String),
}

pub const WRAPPER_PLACE: &str = "; đặt hàm bọc trong một file `.c` thuộc `sources` của `[c-deps]` và khai báo nó trong header được `import c`";

fn wrapper(code: &str, more: &str) -> String {
    format!("viết hàm bọc C, ví dụ `{code}`{more}{WRAPPER_PLACE}")
}

impl Cause {
    pub fn why(&self) -> String {
        use Cause::*;
        match self {
            Underscore => "tên bắt đầu bằng `_`".into(),
            Baseline => R_BASELINE.into(),
            NotProject => R_NOT_PROJECT.into(),
            Duplicate => "tên trùng với khai báo khác".into(),
            Inline => "hàm inline/có thân: C99 không sinh ký hiệu để gọi, trừ khi là `static inline` trong header của project".into(),
            MacroFn(_) => "macro hàm: tham số và kết quả không có kiểu".into(),
            Macro(why) => format!("hằng/macro không dịch được{}", detail(why)),
            Untranslated(why) => format!("zig translate-c không dịch được khai báo này{}", detail(why)),
            StaticVar => "biến `static` trong header: mỗi file C có một bản riêng, Dungeon sẽ đọc nhầm bản".into(),
            VolatileGlobal(None) => "biến toàn cục `volatile` là mảng không ghi độ dài: không kiểm biên được".into(),
            VolatileGlobal(Some(_)) => "biến toàn cục `volatile` chỉ đọc ghi qua hàm, để C giữ đúng nghĩa volatile".into(),
            UncheckedGlobal => "biến toàn cục: không xác định được nó có `volatile` hay không".into(),
            Volatile => "con trỏ `volatile`: đọc ghi qua `ptr` của Dungeon không phải là volatile".into(),
            VolatileField(_) => "field `volatile`: đọc ghi thẳng field từ Dungeon không phải là volatile".into(),
            BitField(_) => "bitfield không có địa chỉ nên chỉ đọc ghi qua hàm".into(),
            ThroughFunctions(why, _) => why.clone(),
            FieldsThroughFunctions => "struct có bitfield hoặc `packed`: Dungeon giữ, truyền và trả cả struct, còn từng field đọc ghi qua hàm".into(),
            NameTaken(n) => format!("hàm đọc ghi `dg` định sinh trùng tên `{n}` đã có trong header"),
            Atomic => "kiểu `_Atomic`: đọc ghi qua `ptr` của Dungeon không nguyên tử, sẽ thành data race".into(),
            LongDouble => "`long double` rộng 64, 80 hoặc 128 bit tùy nền tảng, `float` của Dungeon luôn 64 bit nên sẽ mất chính xác".into(),
            WideNumber(t) => format!("số `{t}`: Dungeon không có kiểu số cùng độ rộng"),
            Complex => "kiểu số phức `_Complex`: Dungeon không có kiểu tương ứng".into(),
            Vector => "kiểu vector SIMD: Dungeon không có kiểu tương ứng".into(),
            VaList => "`va_list` có cấu tạo khác nhau theo nền tảng và chỉ C mới tạo được".into(),
            VariadicCallback => "callback có `...`: hàm Dungeon không nhận được số đối số thay đổi".into(),
            FnPointerArray => "mảng con trỏ hàm: `cfn(..)` không làm phần tử của `array` được".into(),
            FnPointerGlobal => "biến toàn cục là con trỏ hàm: `ptr` không trỏ tới `cfn(..)` được".into(),
            FlexibleArray => "mảng cuối struct không ghi độ dài: Dungeon không kiểm biên được".into(),
            ArrayPointerField => "field là con trỏ tới mảng".into(),
            KeywordField => "tên field trùng từ khóa Dungeon".into(),
            AnonymousField => "struct/union không tên lồng bên trong".into(),
            Aligned(n) => format!("field căn lề {n} byte, khác căn lề tự nhiên của kiểu (`packed` hoặc `_Alignas`)"),
            ByValue(t) => format!("struct C `{t}` chỉ dùng được qua con trỏ `ptr[{t}]`, không truyền theo giá trị được"),
            BitFields => "struct có bitfield: bit không có địa chỉ và cách xếp tùy trình biên dịch C, nên Dungeon chỉ giữ, truyền và trả cả struct".into(),
            OverAligned => "struct cần căn lề trên 16 byte, bộ nhớ của Dungeon chỉ bảo đảm 16, nên chỉ dùng được qua `ptr[...]`".into(),
            ConstMember => "struct có field `const` nên C không cho gán cả struct, và Dungeon chỉ dùng được nó qua `ptr[...]`".into(),
            NoFields => "struct không có field ánh xạ được (`packed`, rỗng, hoặc mọi field đều không hỗ trợ), nên Dungeon chỉ giữ, truyền và trả cả struct".into(),
            Typedef(t) => format!("typedef của C; trong Dungeon viết `{t}`"),
            Unknown(t) => format!("kiểu không ánh xạ được: `{t}`"),
        }
    }

    pub fn fix(&self, name: &str) -> String {
        use Cause::*;
        let member = name.rsplit('.').next().unwrap_or(name);
        let owner = name.split('.').next().unwrap_or(name);
        let is_field = name.contains('.');
        let (code, more) = match self {
            NotProject => return format!("`{name}` đến từ một header khác được include; import thẳng header đó, ví dụ `import c \"stdio.h\"`"),
            Typedef(t) => return format!("viết `{t}` thay cho `{name}`"),
            BitField(usage) | ThroughFunctions(_, usage) | VolatileGlobal(Some(usage)) | VolatileField(Some(usage)) => {
                return format!("trong `unsafe:`: {usage}")
            }
            FieldsThroughFunctions => {
                return format!("trong `unsafe:`: đọc bằng `{name}_get_<field>(s)`, ghi bằng `{name}_set_<field>(s, v)`; `dg bindgen` liệt kê các hàm này")
            }
            VolatileField(None) => return format!("cần đọc ghi `{member}` đúng nghĩa volatile thì {}", wrapper(&format!("int {owner}_{member}(const {owner} *s) {{ return s->{member}; }}"), "")),
            Underscore | Duplicate => (format!("int ten_moi(int x) {{ return {name}(x); }}"), ""),
            Baseline => (format!("int gia_tri(void) {{ return {name}; }}"), ""),
            Inline => (format!("int {name}_goi(int x) {{ return {name}(x); }}"), ", hoặc đổi khai báo thành `static inline`"),
            MacroFn(params) => {
                let ps: Vec<&str> = params.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
                let typed: Vec<String> = ps.iter().map(|p| format!("int {p}")).collect();
                let typed = if typed.is_empty() { "void".to_string() } else { typed.join(", ") };
                (format!("int {name}_int({typed}) {{ return {name}({}); }}", ps.join(", ")), " (đổi `int` thành kiểu cần dùng)")
            }
            Macro(_) => (format!("int {name}_gia_tri(void) {{ return {name}; }}"), " (đổi `int` thành kiểu cần dùng; macro là câu lệnh thì gọi nó trong thân hàm bọc)"),
            Untranslated(_) | Unknown(_) => (format!("int {member}_goi(int x) {{ ... }}"), &*format!(" gọi `{member}` rồi đổi kết quả sang số, con trỏ hoặc struct thường")),
            StaticVar | VolatileGlobal(None) | UncheckedGlobal => (format!("int {name}_doc(void) {{ return {name}; }}"), ""),
            Volatile if is_field => (format!("int {owner}_{member}(const {owner} *s) {{ return *s->{member}; }}"), ""),
            Volatile => (format!("int {name}_doc(void) {{ return *{name}(); }}"), ""),
            Atomic => ("static atomic_int bien; int bien_doc(void) { return atomic_load(&bien); }".into(), &*format!(", để C giữ biến atomic và gọi `{member}`")),
            LongDouble if is_field => (format!("double {owner}_{member}(const {owner} *s) {{ return (double)s->{member}; }}"), ""),
            LongDouble => (format!("double {name}_d(double x) {{ return (double){name}(x); }}"), ""),
            WideNumber(_) => (format!("uint64_t {member}_lo(void) {{ return (uint64_t){member}(); }}"), " và một hàm nữa cho 64 bit cao"),
            Complex => (format!("void {member}_ri(double *re, double *im) {{ double _Complex z = {member}(); *re = creal(z); *im = cimag(z); }}"), ""),
            Vector => (format!("void {member}_ptr(const float *vao, float *ra)"), ", nạp và ghi vector trong thân hàm"),
            VaList => (format!("int {name}_so(const char *fmt, int x)"), ", tạo `va_list` trong C (hàm C có `...` thì gọi thẳng từ Dungeon được)"),
            VariadicCallback => ("static void nhan(const char *fmt, ...) { char s[1024]; va_list a; va_start(a, fmt); vsnprintf(s, sizeof s, fmt, a); va_end(a); cb(s); }".into(), &*format!(", đăng ký `nhan` với `{name}` và để `cb` là callback Dungeon `fn(ptr[u8])`")),
            FnPointerArray => (format!("void (*{owner}_{member}(const {owner} *s, int i))(int) {{ return s->{member}[i]; }}"), ""),
            FnPointerGlobal => (format!("void {name}_dat(void (*f)(int)) {{ {name} = f; }}"), ""),
            FlexibleArray => (format!("int *{owner}_{member}({owner} *s) {{ return s->{member}; }}"), ""),
            AnonymousField => (format!("int {owner}_doc(const {owner} *s) {{ return s->ten_field; }}"), ""),
            ArrayPointerField | KeywordField | Aligned(_) | NameTaken(_) => (format!("int {owner}_{member}(const {owner} *s) {{ return s->{member}; }}"), ""),
            ByValue(t) => (format!("{t} *{t}_moi(void)"), ", cấp phát và giải phóng struct trong C, truyền con trỏ qua lại"),
            OverAligned | ConstMember => (format!("{name} *{name}_moi(void)"), ", cấp phát, đọc và giải phóng struct trong C, truyền con trỏ qua lại"),
            BitFields | NoFields => (format!("int {name}_doc(const {name} *s) {{ return (int)s->ten_field; }}"), ""),
        };
        wrapper(&code, more)
    }

    pub fn skipped(&self, name: &str) -> Skipped {
        use Cause::*;
        let through_functions = matches!(
            self,
            VolatileGlobal(Some(_)) | BitField(_) | ThroughFunctions(..) | FieldsThroughFunctions
        );
        Skipped {
            name: name.to_string(),
            why: self.why(),
            fix: self.fix(name),
            noted: !through_functions
                && !matches!(self, Underscore | Baseline | NotProject | Typedef(_)),
            through_functions,
        }
    }
}

fn detail(why: &str) -> String {
    if why.is_empty() {
        String::new()
    } else {
        format!(": {why}")
    }
}

pub fn dungeon_name(c_name: &str) -> String {
    if KEYWORDS.contains(&c_name) {
        format!("{c_name}_")
    } else {
        c_name.to_string()
    }
}
