# Chương 4. Sở hữu và module

## Ba cách truyền tham số

Không có GC và không có cú pháp lifetime. Quy ước ở tham số:

| Viết | Ý nghĩa |
| --- | --- |
| `inv: Inventory` | mượn chỉ đọc (mặc định) |
| `inv: inout Inventory` | mượn để sửa; biến truyền vào phải là `var` |
| `inv: owned Inventory` | nhận quyền sở hữu: biến phía gọi bị move |

Phía gọi không viết thêm ký hiệu. Gán tạo bản sao độc lập (ngữ nghĩa giá trị), và dùng biến sau khi đã move
là lỗi biên dịch.

```dg
struct Inventory:
    items: list[str]

fn count(inv: Inventory) -> int:
    return inv.items.len()

fn add_item(inv: inout Inventory, item: str):
    inv.items.push(item)

fn consume(inv: owned Inventory) -> list[str]:
    return inv.items

fn main():
    var bag = Inventory(items=[])
    add_item(bag, "kiếm")
    add_item(bag, "khiên")
    print(count(bag))

    var copy = bag
    add_item(copy, "mũ")
    print(count(bag), count(copy))

    let items = consume(bag)
    print(items)
```

```text
2
2 3
["kiếm", "khiên"]
```

Nếu thêm `print(count(bag))` sau `consume(bag)`, `dg check` báo lỗi biên dịch vì `bag` đã bị move.
Chương trình đầy đủ: [`08_ownership.dg`](../../examples/hoc/08_ownership.dg).

## Module

`import geometry` nạp `geometry.dg` nằm cạnh file chính (trong project: `src/geometry.dg`); `import game.world`
nạp `game/world.dg`. Dùng tên qua tiền tố module. Thư viện chuẩn dùng `import std.fs`, `import std.json`...

`geometry.dg`:

```dg
struct Point:
    x: int
    y: int

impl Point:
    fn manhattan(self) -> int:
        return self.x.abs() + self.y.abs()

fn origin() -> Point:
    return Point(x=0, y=0)
```

`main.dg`:

```dg
import geometry

fn main():
    let p = geometry.Point(x=3, y=-4)
    print(p.manhattan())
    print(geometry.origin().manhattan())
```

```sh
cd examples/hoc/09_modules
dg run main.dg
```

```text
7
0
```

Gói (package) nằm ở `[deps]` trong `dg.toml`; `dg add` thêm giúp bạn: `dg add @chủ/tên` (registry), `dg add tên --git URL --tag TAG`
hoặc `dg add tên --path thư_mục`. Mã C thì khai ở `[c-deps]`.

Tiếp theo: [Chương 5. Làm việc với hệ thống](05-he-thong.md).
