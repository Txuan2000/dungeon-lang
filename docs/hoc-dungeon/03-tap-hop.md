# Chương 3. Tập hợp và closure

## list, dict, str

`list[T]`, `dict[K, V]` (giữ thứ tự chèn; khóa là số nguyên, `bool`, `char` hoặc `str`) và `str`. Các method
thay đổi (`push`, `sort`, `reverse`, `insert`, `remove`...) cần biến `var`. Chỉ số ngoài biên hoặc khóa dict
vắng gây panic; dùng `get` để nhận `Option`. Các method viết bằng Dungeon (`sort`, `map`, `replace`,
`to_upper`...) có trong trang prelude của `dng doc`.

```dng
    var xs = [5, 3, 8, 1]
    xs.push(9)
    xs.sort()
    print(xs, xs.len(), xs[0], xs.contains(8))
    print(xs.slice(1, 3), xs.index_of(8))
    xs.reverse()
    print(xs)
```

```dng
    var scores = {"Lan": 10, "Minh": 8}
    scores["Dung"] = 7
    scores["Lan"] += 1
    print(scores, scores.get("Minh"), scores.get("Hoa"))
    for name in scores:
        print(name, scores[name])
    print(scores.keys(), scores.values())
```

```dng
    let s = "  Xin chào, Dungeon  "
    let t = s.trim()
    print(t, t.len(), t.chars().len())
    print(t.to_upper(), t.replace("Dungeon", "thế giới"))
    print(t.contains("chào"), t.starts_with("Xin"), t.find("Dungeon"))
    let parts = "a,b,c".split(",")
    print(parts, parts.join("-"))
    print("ha".repeat(3), "7".pad_left(3, '0'), "42".parse_int())
```

```text
[1, 3, 5, 8, 9] 5 1 true
[3, 5] Some(3)
[9, 8, 5, 3, 1]
{"Lan": 11, "Minh": 8, "Dung": 7} Some(8) None
Lan 11
Minh 8
Dung 7
["Lan", "Minh", "Dung"] [11, 8, 7]
Xin chào, Dungeon 18 17
XIN CHÀO, DUNGEON Xin chào, thế giới
true true Some(11)
["a", "b", "c"] a-b-c
hahaha 007 Some(42)
```

Lưu ý: `len()` của `str` đếm byte UTF-8 (18), còn `chars().len()` đếm ký tự (17); `find` trả chỉ số byte.
Chương trình đầy đủ: [`06_collections.dng`](../../examples/hoc/06_collections.dng).

## Closure

Closure viết `fn(x): x * 2` hoặc khối thụt lề. Có thể truyền cho tham số kiểu `fn(A) -> R`, lưu vào biến hoặc
struct, và trả về từ hàm. Giá trị bắt từ ngoài được sao chép lúc tạo closure.

```dng
struct Item:
    name: str
    price: int

fn apply_twice(f: fn(int) -> int, x: int) -> int:
    return f(f(x))

fn make_adder(n: int) -> fn(int) -> int:
    return fn(x: int): x + n

fn main():
    let nums = [1, 2, 3, 4, 5, 6]
    let doubled = nums.map(fn(x): x * 2)
    let limit = 8
    let big = doubled.filter(fn(x): x > limit)
    let sum = nums.reduce(0, fn(acc, x): acc + x)
    print(doubled, big, sum)
    print(nums.any(fn(x): x > 5), nums.all(fn(x): x > 1))
    var items = [Item(name="kiếm", price=30), Item(name="khiên", price=20), Item(name="mũ", price=25)]
    items.sort_by(fn(a, b): a.price - b.price)
    for it in items:
        print(it.name, it.price)
    print(apply_twice(fn(x): x * 3, 2))
    let add5 = make_adder(5)
    print(add5(10))
```

```text
[2, 4, 6, 8, 10, 12] [10, 12] 21
true false
khiên 20
mũ 25
kiếm 30
18
15
```

Chương trình đầy đủ: [`07_closures.dng`](../../examples/hoc/07_closures.dng).

Tiếp theo: [Chương 4. Sở hữu và module](04-so-huu-module.md).
