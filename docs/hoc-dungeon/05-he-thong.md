# Chương 5. Làm việc với hệ thống

## File, tham số, JSON

`std.fs`, `std.path`, `std.os`, `std.json` đều nạp bằng `import std.<tên>`. Thao tác có thể lỗi trả
`Result[_, fs.Error]` nên kết hợp tự nhiên với `?`. `os.args()` là tham số chương trình (không gồm tên chương
trình): `dng run f.dng -- a b` cho `["a", "b"]`. `json.parse` trả `Result[json.Value, json.Error]`; số trong JSON
luôn là `float`.

```dng
import std.fs
import std.json
import std.os
import std.path

fn save_and_load(file: str) -> Result[str, fs.Error]:
    fs.write_text(file, "dòng một\n")?
    fs.append_text(file, "dòng hai\n")?
    return fs.read_text(file)
```

```dng
fn main():
    print(os.args().len())
    let file = "hoc_demo.tmp"
    match save_and_load(file):
        Ok(text) => print(text.lines())
        Err(_) => print("không ghi được file")
    print(fs.exists(file))
    fs.remove(file)
    print(fs.exists(file))
    match fs.read_text("khong_co_file.txt"):
        Ok(_) => print("?")
        Err(fs.Error.NotFound(p)) => print(f"không thấy {p}")
        Err(fs.Error.Io(msg)) => print(msg)
    print(path.join("a", "b.tar.gz"), path.file_name("a/b.tar.gz"), path.extension("a/b.tar.gz"))
```

```dng
    match json.parse("{\"ten\": \"Lan\", \"tuoi\": 20, \"tags\": [1, true, null]}"):
        Err(e) => print(json.describe(e))
        Ok(v) =>
            match v:
                json.Value.Obj(o) =>
                    print(o.keys())
                    match o["ten"]:
                        json.Value.Str(s) => print(s)
                        _ => print("?")
                _ => print("không phải object")
            print(json.to_str(v))
    match json.parse("[1,]"):
        Ok(_) => print("?")
        Err(e) => print(json.describe(e))
```

```text
0
["dòng một", "dòng hai"]
true
false
không thấy khong_co_file.txt
a/b.tar.gz b.tar.gz gz
["ten", "tuoi", "tags"]
Lan
{"ten":"Lan","tuoi":20,"tags":[1,true,null]}
JSON lỗi ở dòng 1, cột 4: ký tự không mong đợi, cần một giá trị JSON
```

Chương trình đầy đủ: [`10_files_json.dng`](../../examples/hoc/10_files_json.dng) (chương trình tự xóa file tạm).

## stdin

`io.read_line()` trả `Option[str]` (`None` ở cuối input); `io.read_all()` đọc phần còn lại.

```dng
import std.io

fn main():
    var total = 0
    var bad = 0
    while true:
        match io.read_line():
            None => break
            Some(line) =>
                match line.trim().parse_int():
                    Some(n) => total += n
                    None => bad += 1
    print(f"tổng = {total}, dòng lỗi = {bad}")
```

Với input `10`, `20`, `abc`, `  5  ` (mỗi giá trị một dòng):

```sh
dng run examples/hoc/11_stdin_sum.dng < examples/hoc/11_stdin_sum.in
```

```text
tổng = 35, dòng lỗi = 1
```

## Thread

`thread.scope` chạy thân của nó, đợi mọi thread được `spawn` bên trong kết thúc rồi trả kết quả; không có thread
thoát khỏi scope. `spawn` trả handle, `join()` lấy kết quả. `thread.channel[T]()` là kênh FIFO: `send` move giá
trị đi, `recv` đợi, `try_recv` trả `Option`. Dữ liệu chuyển giữa thread phải thỏa `Send` (ngầm; loại trừ
`ptr[T]`, `ref struct`, kiểu `fn`...), và biến mà thread mượn chỉ được đọc nên không có data race.
`std.thread` không có trên `wasm32` và chưa có trên đích `js`.

```dng
import std.thread

fn sum(xs: list[int]) -> int:
    var total = 0
    for x in xs:
        total += x
    return total

fn main():
    let xs = [1, 2, 3, 4, 5, 6]
    let left = xs.slice(0, 3)
    let right = xs.slice(3, 6)
    let total = thread.scope(fn(s):
        let a = s.spawn(fn(): sum(left))
        let b = s.spawn(fn(): sum(right))
        return a.join() + b.join()
    )
    print(total)

    let (tx, rx) = thread.channel[int]()
    thread.scope(fn(s):
        s.spawn(fn():
            for i in range(1, 4):
                tx.send(i * i)
        )
    )
    print(rx.recv(), rx.recv(), rx.recv())
```

```text
21
1 4 9
```

Chương trình đầy đủ: [`12_threads.dng`](../../examples/hoc/12_threads.dng). Thứ tự in là tất định vì chỉ có
một nhà sản xuất và các kết quả được `join` theo thứ tự.

Tiếp theo: [Chương 6. Chất lượng và triển khai](06-trien-khai.md).
