# Thói quen sai khi viết Dungeon

Model đã thấy rất nhiều Python và Rust nên hay "trượt" sang hai ngôn ngữ đó.
Bảng dưới là các lỗi hay gặp nhất. Linter (`tools/dng_lint.py`) bắt được các dòng có dấu ✔.

| Sai (thói quen) | Đúng trong Dungeon | Lint |
| --- | --- | --- |
| `def f(x):` | `fn f(x: int):` | ✔ |
| `fn f(x):` (hàm có tên, thiếu kiểu) | `fn f(x: int):` | ✔ |
| `fn f() {` / `}` | thụt lề + `:` | ✔ |
| `x = 1;` | `let x = 1` | ✔ (`;`) |
| `let mut x = 0` | `var x = 0` | ✔ |
| `&x`, `&mut x`, `&str` | quy ước tham số: mặc định / `inout` / `owned` | ✔ |
| `'a`, `<'a>` | không có lifetime; dùng `ref struct` nếu cần view | ✔ |
| `Vec<T>`, `HashMap<K, V>`, `Option<T>` | `list[T]`, `dict[K, V]`, `Option[T]` | ✔ |
| `null`, `nil` | `None` của `Option` | ✔ |
| `try:` / `except` / `raise` / `throw` | `Result` + `?` | ✔ |
| `println!(...)`, `vec![]`, macro `!` | `print(...)`, `[...]`; không có macro | ✔ |
| `unsafe { ... }` | `unsafe:` + khối thụt lề | ✔ |
| `async def` | `async fn` | ✔ |
| `go f()`, goroutine | `thread.scope` / `async` | ✔ |
| `match x { A => ..., }` | `match x:` + nhánh thụt lề | ✔ |
| `else if` | `elif` | ✔ |
| tab để thụt lề | 4 dấu cách | ✔ |
| `class Foo:` | `struct Foo:` + `impl Foo:` | ✔ |
| `pass` | thân thật, hoặc `panic("TODO")` | ✔ |
| `self.x = ...` trong hàm `fn f(self)` | phải là `inout self` | |
| truyền `let` vào tham số `inout` | khai báo bằng `var` | |
| dùng biến sau khi truyền vào `owned` | clone trước, hoặc không move | |
| lưu reference vào struct thường | `ref struct`, index/handle, hoặc `Rc[T]` | |
| `build.rs` / script tùy ý trong gói | khai báo `[c-deps]` dạng dữ liệu | |
| tự bịa hàm stdlib | `# TODO(dng-spec): ...` và hỏi người dùng | |
