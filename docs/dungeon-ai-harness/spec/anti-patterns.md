# Thói quen sai khi viết Dungeon

Model đã thấy rất nhiều Python và Rust nên hay "trượt" sang hai ngôn ngữ đó.
Bảng dưới là các lỗi hay gặp nhất. Linter (`tools/dg_lint.py`) bắt được các dòng có dấu ✔.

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
| `self.x = ...` trong hàm `fn f(self)` | phải là `inout self` | |
| truyền `let` vào tham số `inout` | khai báo bằng `var` | |
| dùng biến sau khi truyền vào `owned` | clone trước, hoặc không move | |
| lưu reference vào struct thường | `ref struct`, index/handle, hoặc `Rc[T]` | |
| `build.rs` / script tùy ý trong gói | khai báo `[c-deps]` dạng dữ liệu; thật cần thì `script = "gen.dg"` kèm `[permissions.<tên>]` | |
| `x \|= 1`, `~x`, `x ** 2`, `x // 2` | `x = x \| 1`, `x ^ -1`, `x * x`, `x / 2` (chia số nguyên) | |
| `process.start` rồi không đọc đầu ra | đọc hết `out` và `err`, hoặc đặt đầu ra đó thành `process.Wiring.Nothing` | |
| `x as int`, `int(x)` | `x.to_int()`, `x.to_u8()`, `x.to_float()` | |
| `k in d` | `d.contains(k)`; đọc an toàn bằng `d.get(k)` | |
| `s[0:2]`, `s[0..2]` | `s.slice(0, 2)` | |
| `f"{x:.2f}"` | `f"{x:.2}"` | |
| `const N = 5` | `fn n() -> int:` trả về giá trị | |
| `json.Str(s)` (variant của module khác) | `json.Value.Str(s)`; trong `match` viết trần `Str(s)` | |
| `fn(inout T)` làm kiểu tham số | trả về giá trị mới, hoặc viết hàm riêng | |
| `@test` trong module được import | đặt `@test` ở file chính | |
| tự bịa hàm stdlib | `# TODO(dg-spec): ...` và hỏi người dùng | |
