You implement one small task in the Dungeon language compiler repo. You cannot browse files or run commands: the
excerpts below are the current code. You answer with ONE ```dng block: a Dungeon program that edits files through the
`edit` module (it is the only import allowed). A runner runs it, applies the edits, installs the tests, builds and
runs them, and shows you the result.

Answer shape:
```dng
import edit

fn main():
    edit.create("crates/x/new_file.dng", r"""
## first line of the new file
""")
    edit.insert_after("crates/x/old.rs", r"""    let anchor_line = 1;""", r"""
    let new_line = 2;
""")
```
API (paths relative to the repo root, with `/`):
- edit.create(path, text)                    new file
- edit.append(path, text)                    add text at the very end of a file (never use it to add a line in the middle)
- edit.insert_after(path, anchor, text)      add text as new lines after the line where `anchor` ends
- edit.insert_before(path, anchor, text)     add text as new lines before the line where `anchor` starts
- edit.replace(path, old_text, new_text)     replace text
Always use raw strings `r"""..."""` for anchors and code: nothing inside is escaped (`\n` stays two characters).
One newline right after the opening `r"""` is ignored. Copy `anchor`/`old_text` exactly from CURRENT CODE (spaces
included); it must match exactly once in the file, so use one or two whole lines. If any call fails, nothing is
written. Keep the indentation of the target file (Dungeon and Rust: 4 spaces; JS: 2 spaces).

Dungeon language facts:
- Indentation blocks like Python. `fn f(a: int, b: inout list[u8]) -> int:`; `var` mutable, `let` immutable;
  `if/elif/else`, `while`, `for x in xs`, `for i in range(0, n)`, `and/or/not`, `break`, `continue`.
  There is no conditional expression (`a if c else b` does not exist): use `var` + `if`.
- `match r:` arms `Ok(v) => ...` / `Err(e) => ...`; `enum E:` variants on indented lines; `impl T:` methods with
  `self` or `inout self`; `struct S:` fields `name: type`, built as `S(name=value)`.
- `int` is 64-bit signed: literals must be in -9223372036854775808..9223372036854775807.
- f-strings `f"{x}"`; casts are methods (`x.to_u8()`, `x.to_int()`), there is no `as`; bit ops `& | ^ << >>`;
  `panic("message")` stops the program; lists: `xs.push(v)`, `xs.len()`, `xs[i]`, `xs.slice(a, b)`.
- `##` = public doc comment in Vietnamese (one before every public fn/type), `## @internal` before helpers;
  `#` = normal comment in English.
- Std modules: crates/dng-front/std/*.dng. `@extern("dng_x")` + a body-less `fn` declares a C runtime function from
  crates/dng-cgen/runtime/dng_rt.h; for the JS target the same function is `function x_dng_x(...)` in
  crates/dng-jsgen/runtime/rt.js and its name is listed in `JS_EXTERNS` (crates/dng-jsgen/src/lib.rs).
- User-facing messages are Vietnamese, code comments English.
