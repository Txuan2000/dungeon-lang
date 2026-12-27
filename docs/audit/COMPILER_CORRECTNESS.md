# Tính đúng của trình biên dịch

Nguồn `e2f19e2`. Xem bảng chung ở `DEEP_SECURITY_AUDIT.md`.

## So sánh giữa các backend

`scripts/fuzz_backends.py` (mới) sinh chương trình ngẫu nhiên có kiểu đúng: số mọi cỡ, chuỗi Unicode, list, dict, tuple, struct, enum, `Option`, `inout`, `owned`, vòng lặp, `match`, lambda, toán tử `?`.
Mỗi chương trình được dịch bằng nhiều backend rồi so mã thoát, stdout và thông báo panic cùng vị trí.

| Tên | Nghĩa |
|---|---|
| `clif` | Cranelift, bản debug |
| `llvm` | LLVM, `--release` |
| `split` | `--release --incremental`, ép chia nhỏ |
| `c` | mã C qua `zig cc` |
| `san` | mã C cộng UBSan và bộ đếm vùng nhớ còn sống |
| `js` | Node |

| Lượt | Compiler | Backend | Ca chạy | Khác nhau |
|---|---|---|---|---|
| Mầm 1–22 | `e2f19e2` | clif, llvm, split, c, js | 252 | 0 |
| Mầm 30–33 | `e2f19e2` | cả sáu | 48 | 0 |
| Mầm 1000–1149 | `e2f19e2` | clif, llvm, san, js | 2240 | 0 |
| Mầm 1–12, có `?` | `e2f19e2` | clif, san | 144 | 4 chương trình rò bộ nhớ (COR-01) |
| Mầm 1–24, có `?` | đã sửa | clif, llvm, split, san, js | 264 | 0 |

Gần nửa số ca kết thúc bằng panic, nên cả đường lỗi cũng được so. Chương trình bị compiler từ chối hợp lệ (biến đã move) không tính vào.
Thêm 52 ca viết tay ở các biên của số nguyên, số thực, chuỗi, dict, slice, dịch bit: không khác nhau trên debug, release, C, JS.

Giới hạn: bộ sinh chưa tạo thread, `async`, `Rc`, closure cất lại. Nó so chương trình thuần tính toán, không so file hay mạng; phần đó dựa vào `tests/run` chạy trên từng backend.
Dấu vết hàm gọi khác nhau giữa debug và release là theo thiết kế, nên chỉ so thông báo và vị trí.

## COR-01 — Rò bộ nhớ khi thoát giữa biểu thức

- **Mức**: Medium. **Nơi**: `crates/dg-front/src/lower.rs:2221` `consume_expr`, `:2322` `try_`, `:839` `suspend`, `:2737` `arg`.
- **Nguyên nhân**: khi tính xong một phần tử, compiler gạch nó khỏi danh sách "cần giải phóng" vì sắp đưa vào list hay struct. Nếu phần tử sau thoát sớm thì chưa ai nhận nó, và cũng không ai giải phóng.
- **Kích hoạt**: `[a(), b(), c()?]` khi `c` lỗi; cùng dạng với struct, enum, tuple, dict, đối số `owned`, phép gán `xs[f()?] = v`. Cả khi task bị huỷ lúc `await` nằm ở vị trí đó.
- **Ảnh hưởng**: server xử lý nhiều yêu cầu lỗi sẽ phình bộ nhớ dần. Không phải lỗi an toàn bộ nhớ.
- **Bằng chứng**: `c26_early_return_drops` báo 15 vùng nhớ còn sống trên bản cũ, 0 trên bản sửa (debug, release, C). Khi huỷ task: 164 vùng trên bản cũ, 0 sau sửa.
- **Sửa**: giữ các phần tử đã tính trong danh sách cho tới khi mọi phần tử xong. Chỉ xảy ra lúc biên dịch.
- **Không làm chậm**: mã C sinh ra cho cả 9 bài đo trong `bench/` giống hệt từng byte trước và sau.
- **Test**: `tests/run/c26_early_return_drops`, `crates/dg/tests/async_cancel.rs` (ca `operands`).

## COR-02 — Compiler chạy mãi với generic lớn dần

- **Mức**: Low. **Nơi**: `crates/dg-front/src/lib.rs:695`, `crates/dg-front/src/resolve.rs:1412`.
- **Nguyên nhân**: đã có giới hạn 5000 bản, nhưng mỗi bản lại có kiểu dài gấp bội, nên chi phí tăng theo cấp số nhân trước khi chạm giới hạn. Kiểu dữ liệu thì không có giới hạn nào.
- **Kích hoạt**: `f[T]` gọi `f[list[T]]`, hoặc `struct N[T]` chứa `list[N[list[T]]]`.
- **Ảnh hưởng**: `dg check` và máy chủ ngôn ngữ trong trình soạn thảo đứng, ngốn CPU.
- **Sửa**: từ chối tham số kiểu có hơn 100 phần tử lồng nhau, và báo riêng cho kiểu tự chứa mình với tham số lớn dần. Chương trình bị từ chối thêm chỉ là loại trước đây không dịch xong, hoặc dùng một kiểu có hơn 100 thành phần làm tham số.
- **Test**: `tests/fail/36_generic_calls_grow_forever.dg`, `36_generic_type_grows_forever.dg`.

## COR-03 — Task đang đợi panic khi `main` kết thúc (đã sửa)

- **Mức**: Low. **Nơi**: `crates/dg-cgen/runtime/dg_rt.h:2542` `dg_run_loop`.
- **Hiện tượng**: `main` giữ `Sender`, một task đang `await rx.recv()`. Khi `main` xong, `Sender` bị huỷ, task được đánh thức và panic "kênh đã đóng", mã thoát 101 dù `main` đã chạy trọn.
- **Đối chiếu**: `DESIGN.md` nói `main` xong thì huỷ mọi task còn treo. Đã dựng lại trên debug.
- **Cách sửa**: khi `main` đã xong, `dg_task_wait` gặp kênh đóng thì để task nằm yên và `dg_tasks_end` huỷ nó. Task đang sẵn sàng vẫn chạy như trước, nên không cắt hành vi nào người dùng đang thấy.
- **Test**: `tests/run/c27_waiting_when_main_ends`; bản cũ thoát mã 101.

## COR-04 — JS thức các task sai thứ tự khi máy chậm (đã sửa)

- **Mức**: Low. **Nơi**: `crates/dg-jsgen/runtime/rt.js`, `task_sleep`.
- **Nguyên nhân**: mỗi lần ngủ là một `setTimeout` tính từ giờ thật lúc gọi. Runtime C tính mọi hạn trong một lượt từ cùng một mốc, nên hai đích lệch nhau khi có việc nặng xen giữa.
- **Hiện tượng**: ngủ 60 ms, bận 40 ms, ngủ 30 ms. Native thức cái 30 trước, JS thức cái 60 trước. CI Windows ARM gặp ở `a55_async_nested_groups`.
- **Cách sửa**: JS dùng cùng quy tắc (hạn, thứ tự tạo) và cùng cách chọn mốc như runtime C.
- **Test**: `tests/run/c29_sleep_order`; bản cũ in sai trên JS.

## Đã kiểm khác

- Vòng lặp vô hạn không bị clang coi là UB: `while x != 0` không bao giờ dừng vẫn lặp trên cả bốn cách dịch, không rơi xuống dòng sau.
- Agent phụ kiểm: move, mượn trùng, `Send`, `Rc` và `Weak`, `ref struct`, `async`, số học, gộp vòng lặp của bộ tối ưu. Không thấy chương trình sai nào lọt qua.
- Ghi nhận nhỏ: thông báo lỗi của `slice(1, 0)` in chỉ số cuối, dễ hiểu nhầm; `"a".repeat(số rất lớn)` dùng hết bộ nhớ rồi mới dừng.
