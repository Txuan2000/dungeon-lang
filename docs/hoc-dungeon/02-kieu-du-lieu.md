# Chương 2. Kiểu dữ liệu

## struct, impl, enum, match, trait

`struct` gom trường; phương thức nằm trong `impl`. `self` mượn đọc, `inout self` mượn để sửa.
`enum` mỗi biến thể có thể mang dữ liệu, và `match` phải phủ mọi trường hợp (thiếu là lỗi biên dịch).
`trait` khai báo hành vi chung.

```dg
struct Player:
    name: str
    hp: int

impl Player:
    fn is_alive(self) -> bool:
        return self.hp > 0

    fn hit(inout self, damage: int):
        self.hp -= damage

enum Shape:
    Circle(float)
    Rect(float, float)
    Empty

trait Area:
    fn area(self) -> float

impl Area for Shape:
    fn area(self) -> float:
        match self:
            Circle(r) => return 3.0 * r * r
            Rect(w, h) => return w * h
            Empty => return 0.0
```

```dg
fn describe(s: Shape) -> str:
    match s:
        Circle(r) => return f"tròn bán kính {r}"
        Rect(w, h) => return f"chữ nhật {w} x {h}"
        Empty => return "rỗng"

fn main():
    var hero = Player(name="Dung", hp=10)
    hero.hit(4)
    print(hero.name, hero.hp, hero.is_alive())
    hero.hit(20)
    print(hero.hp, hero.is_alive())
    let shapes = [Circle(2.0), Rect(3.0, 4.0), Empty]
    for s in shapes:
        print(describe(s), s.area())
```

```text
Dung 6 true
-14 false
tròn bán kính 2.0 12.0
chữ nhật 3.0 x 4.0 12.0
rỗng 0.0
```

Chương trình đầy đủ: [`04_structs_enums.dg`](../../examples/hoc/04_structs_enums.dg).

## Option, Result và `?`

Không có `null` và không có exception. Giá trị có thể vắng là `Option[T]` (`Some(x)` / `None`); thao tác có thể
lỗi trả `Result[T, E]` (`Ok(x)` / `Err(e)`). Toán tử `?` trả `Err` lên hàm gọi ngay khi gặp lỗi.
`panic("...")` chỉ dành cho lỗi lập trình.

```dg
fn find_even(xs: list[int]) -> Option[int]:
    for x in xs:
        if x % 2 == 0:
            return Some(x)
    return None

fn parse_age(s: str) -> Result[int, str]:
    match s.parse_int():
        Some(n) =>
            if n < 0:
                return Err("tuổi âm")
            return Ok(n)
        None => return Err(f"không phải số: {s}")

fn total_age(a: str, b: str) -> Result[int, str]:
    let x = parse_age(a)?
    let y = parse_age(b)?
    return Ok(x + y)
```

```dg
fn main():
    match find_even([1, 3, 6, 7]):
        Some(v) => print(f"chẵn đầu tiên: {v}")
        None => print("không có số chẵn")
    print(find_even([1, 3]))
    print(total_age("20", "22"))
    print(total_age("20", "abc"))
    print(total_age("-1", "5"))
```

```text
chẵn đầu tiên: 6
None
Ok(42)
Err("không phải số: abc")
Err("tuổi âm")
```

Khi không cần `match`: `opt.unwrap_or(0)`, `opt.is_some()`, `opt.map(f)`, `opt.ok_or(lỗi)?`, `kq.map_err(f)?`. Một nhánh `match` nhận
được nhiều mẫu: `1 | 2 | 3 => ...`, `Err(Missing(m) | Bad(m)) => ...`.

Chương trình đầy đủ: [`05_option_result.dg`](../../examples/hoc/05_option_result.dg).

Tiếp theo: [Chương 3. Tập hợp và closure](03-tap-hop.md).
