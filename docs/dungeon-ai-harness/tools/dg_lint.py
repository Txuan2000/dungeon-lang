#!/usr/bin/env python3
"""dg_lint — kiểm tra cú pháp Dungeon (.dg) ở mức bề mặt, dùng khi chưa có compiler.

Mục đích: bắt các lỗi "trượt" sang Python/Rust mà AI hay mắc. Không phải parser đầy đủ.

    python3 tools/dg_lint.py file.dg [file2.dg ...]
    python3 tools/dg_lint.py --stdin < file.dg

Mã thoát: 0 nếu không có error, 1 nếu có.
"""
from __future__ import annotations

import re
import sys
from dataclasses import dataclass


@dataclass
class Diag:
    line: int
    level: str  # "error" | "warning"
    code: str
    msg: str

    def format(self, path: str) -> str:
        return f"{path}:{self.line}: {self.level}[{self.code}]: {self.msg}"


# ---------------------------------------------------------------- tiền xử lý

_STRING_RE = re.compile(r'f?"(?:\\.|[^"\\])*"')
_CHAR_RE = re.compile(r"'(?:\\.|[^'\\])'")


def strip_line(line: str) -> str:
    """Bỏ nội dung chuỗi, ký tự và chú thích; giữ nguyên độ dài thụt lề."""
    s = _STRING_RE.sub('""', line)
    s = _CHAR_RE.sub("''", s)
    if "#" in s:
        s = s[: s.index("#")]
    return s.rstrip()


_TOKEN_RE = re.compile(
    r'#[^\n]*|f?"""(?P<triple>(?:\\.|[^\\])*?)"""(?P<rest>[^\n]*)|"(?:\\.|[^"\\\n])*"|\'(?:\\.|[^\'\\\n])\'', re.S)


def blank_triple_strings(text: str) -> str:
    return _TOKEN_RE.sub(
        lambda m: m[0] if m["triple"] is None else '""' + m["rest"] + "\n" * m["triple"].count("\n"), text)


_DICT_OPEN = re.compile(r"(?:[=(,\[:{]|\breturn)\s*\{\s*$")


def hide_dict_braces(code: str, inside: bool) -> str:
    if inside or _DICT_OPEN.search(code):
        return code.replace("{", "[").replace("}", "]")
    return code


def indent_of(raw: str) -> str:
    return raw[: len(raw) - len(raw.lstrip(" \t"))]


def paren_delta(code: str) -> int:
    return sum(code.count(c) for c in "([") - sum(code.count(c) for c in ")]")


# ---------------------------------------------------------------- luật theo dòng

BANNED = [
    (re.compile(r"^\s*def\s+\w"), "E101", "Dungeon dùng `fn`, không dùng `def`"),
    (re.compile(r"^\s*class\s+\w"), "E102", "Dungeon không có `class`: dùng `struct` + `impl`"),
    (re.compile(r"\blet\s+mut\b"), "E103", "không có `let mut`: dùng `var`"),
    (re.compile(r"&\s*mut\b"), "E104", "không có `&mut`: dùng tham số `inout`"),
    (re.compile(r"(?:^|[\s(,:=\[])&['A-Za-z_\[]"), "E105",
     "không có reference `&`: dùng quy ước tham số (mặc định / `inout` / `owned`)"),
    (re.compile(r"'[A-Za-z_]\w*"), "E106", "không có lifetime (`'a`): dùng `ref struct` nếu cần view"),
    (re.compile(r"\b(?:Vec|HashMap|HashSet|Box|Option|Result|Rc|Arc|list|dict)\s*<"), "E107",
     "generic dùng ngoặc vuông: `list[T]`, `Option[T]`, `dict[K, V]`"),
    (re.compile(r"\b(?:null|nil|NULL)\b"), "E108", "không có null: dùng `Option[T]` với `None`"),
    (re.compile(r"^\s*(?:try|except|finally)\b"), "E109", "không có exception: dùng `Result` + `?`"),
    (re.compile(r"\b(?:raise|throw)\b"), "E109", "không có exception: trả `Err(...)`"),
    (re.compile(r"\b\w+!\s*[(\[]"), "E110", "không có macro (`println!`, `vec!`): dùng hàm thường"),
    (re.compile(r"\bunsafe\s*\{"), "E111", "khối unsafe viết `unsafe:` + thụt lề"),
    (re.compile(r"\basync\s+def\b"), "E112", "dùng `async fn`, không dùng `async def`"),
    (re.compile(r"^\s*go\s+\w+\s*\("), "E113", "không có goroutine: dùng `thread.scope` hoặc `async`"),
    (re.compile(r"\{\s*$"), "E114", "khối lệnh dùng `:` + thụt lề, không dùng `{`"),
    (re.compile(r"^\s*\}"), "E114", "khối lệnh dùng thụt lề, không dùng `}`"),
    (re.compile(r"\belse\s+if\b"), "E115", "dùng `elif`, không dùng `else if`"),
    (re.compile(r"^\s*(?:pub\s+)?impl\b.*\bfor\b.*\{"), "E114", "`impl` mở khối bằng `:`"),
]

_FN_HEADER = re.compile(r"^\s*(?:async\s+)?fn\s+([A-Za-z_]\w*)\s*(\[[^\]]*\])?\s*"
                        r"\(((?:[^()]|\((?:[^()]|\([^()]*\))*\))*)\)\s*(->\s*.+?)?\s*:\s*$")
_LAMBDA = re.compile(r"\bfn\s*\(")


def split_top_level(s: str) -> list[str]:
    parts, depth, cur = [], 0, []
    for ch in s:
        if ch in "([":
            depth += 1
        elif ch in ")]":
            depth -= 1
        if ch == "," and depth == 0:
            parts.append("".join(cur))
            cur = []
        else:
            cur.append(ch)
    if "".join(cur).strip():
        parts.append("".join(cur))
    return [p.strip() for p in parts]


def check_fn_params(code: str, ln: int, out: list[Diag]) -> tuple[str, bool] | None:
    m = _FN_HEADER.match(code)
    if not m:
        return None
    name, _gen, params, ret = m.groups()
    for p in split_top_level(params):
        if p in ("self", "inout self", "owned self"):
            continue
        if ":" not in p:
            out.append(Diag(ln, "error", "E201", f"tham số `{p}` của `fn {name}` thiếu kiểu"))
    return name, ret is not None


# ---------------------------------------------------------------- lint

def lint_source(text: str) -> list[Diag]:
    out: list[Diag] = []
    raw_lines = blank_triple_strings(text).split("\n")
    lines = [(i + 1, raw, strip_line(raw)) for i, raw in enumerate(raw_lines)]
    code_lines = [(ln, raw, code) for ln, raw, code in lines if code.strip()]

    depth = 0                      # độ sâu ngoặc mở từ các dòng trước
    prev_indent = 0
    prev_opens_block = False
    prev_ln = 0
    # ngăn xếp ngữ cảnh: (indent, kind, name, has_ret)
    ctx: list[tuple[int, str, str, bool]] = []
    match_children: dict[int, int] = {}   # indent của match -> indent nhánh đầu tiên

    for idx, (ln, raw, code) in enumerate(code_lines):
        ind = indent_of(raw)
        continuation = depth > 0
        code = hide_dict_braces(code, continuation)

        if "\t" in ind:
            out.append(Diag(ln, "error", "E001", "thụt lề bằng tab: dùng 4 dấu cách"))
        n = len(ind.replace("\t", "    "))

        if not continuation:
            if n % 4 != 0:
                out.append(Diag(ln, "error", "E002", f"thụt lề {n} dấu cách: phải là bội số của 4"))
            if prev_opens_block and n <= prev_indent:
                out.append(Diag(prev_ln, "error", "E003", "dòng mở khối (`:` hoặc `=>`) nhưng dòng sau không thụt vào"))
            if not prev_opens_block and n > prev_indent and idx > 0:
                out.append(Diag(ln, "error", "E004", "thụt lề tăng mà dòng trước không mở khối"))

        # đóng các ngữ cảnh đã kết thúc
        while ctx and n <= ctx[-1][0] and not continuation:
            ctx.pop()
        for k in [k for k in match_children if n <= k and not continuation]:
            del match_children[k]

        # luật cấm
        for rx, cde, msg in BANNED:
            if rx.search(code):
                out.append(Diag(ln, "error", cde, msg))
        if code.rstrip().endswith(";"):
            out.append(Diag(ln, "warning", "W001", "không cần `;` cuối dòng"))

        # hàm có tên: kiểu tham số + ngữ cảnh return
        fn_info = check_fn_params(code, ln, out)
        if fn_info:
            ctx.append((n, "fn", fn_info[0], fn_info[1]))
        elif re.match(r"^\s*(?:async\s+)?fn\s+[A-Za-z_]", code) and not code.rstrip().endswith(":"):
            # chữ ký trong trait: `fn area(self) -> float`
            pass
        elif _LAMBDA.search(code) and code.rstrip().endswith(":"):
            ctx.append((n, "lambda", "", True))

        # return có giá trị trong hàm không khai báo `->`
        m = re.match(r"^\s*return\s+\S", code)
        if m and ctx:
            _ci, kind, name, has_ret = ctx[-1]
            if kind == "fn" and not has_ret:
                out.append(Diag(ln, "error", "E202", f"`fn {name}` trả về giá trị nhưng thiếu `-> Kiểu`"))

        # nhánh match phải có `=>`
        for mind, child in list(match_children.items()):
            if n > mind and not continuation:
                if child == -1:
                    match_children[mind] = child = n
                if n == child and "=>" not in code:
                    out.append(Diag(ln, "error", "E301", "nhánh `match` phải có dạng `Pattern => ...`"))
        if re.match(r"^\s*match\b.*:\s*$", code):
            match_children[n] = -1

        stripped_end = code.rstrip()
        opens = stripped_end.endswith(":") or stripped_end.endswith("=>")
        if not continuation:
            prev_indent = n
            prev_opens_block = opens
            prev_ln = ln
        else:
            # dòng nằm trong ngoặc (lambda nhiều dòng, đối số xuống dòng):
            # không kiểm tra thụt lề, chỉ nhớ dòng đó có mở khối hay không
            prev_opens_block = opens
            prev_ln = ln
        depth = max(0, depth + paren_delta(code))

    if code_lines and prev_opens_block:
        out.append(Diag(prev_ln, "error", "E003", "file kết thúc ngay sau dòng mở khối"))
    out.sort(key=lambda d: (d.line, d.code))
    return out


def main(argv: list[str]) -> int:
    if not argv or argv[0] in ("-h", "--help"):
        print(__doc__)
        return 0
    sources = [("<stdin>", sys.stdin.read())] if argv[0] == "--stdin" else [
        (p, open(p, encoding="utf-8").read()) for p in argv
    ]
    errors = 0
    for path, text in sources:
        for d in lint_source(text):
            print(d.format(path))
            errors += d.level == "error"
    if errors == 0:
        print(f"OK: {len(sources)} file, không có lỗi")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
