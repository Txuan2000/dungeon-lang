# Hệ thống build, cache và hiệu năng

Nguồn `e2f19e2`. Xem bảng chung ở `DEEP_SECURITY_AUDIT.md`.

## BLD-01 — Build dùng lại mã cũ khi sửa header lồng nhau

- **Mức**: High. **Nơi**: `crates/dg/src/toolchain.rs:1441` `hash_c_headers`.
- **Nguyên nhân**: khoá cache chỉ băm header được `import c`, không băm các header mà nó `#include`. Phần dịch header (`translate_c`) thì băm đủ.
- **Kích hoạt**: `lib.h` có `#include "b.h"`, `b.h` có hàm `static inline`. Sửa `b.h` rồi build lại.
- **Ảnh hưởng**: chương trình chạy mã cũ mà không có cảnh báo, ở cả debug, release và `--incremental`. Suy ra từ mã, chưa dựng thử: nếu header con đổi bố cục một struct thì phần mới và phần cũ có thể hiểu khác nhau, tức là hỏng bộ nhớ trong phần C.
- **Bằng chứng**: đổi giá trị trả về từ 91 sang 92, bản cũ vẫn in 91; bản sửa in 92.
- **Sửa**: dùng chung cách băm mà `translate_c` đang dùng, gồm mọi header con trong project.
- **Test**: `crates/dg/tests/c_deps_cases.rs`, `changing_a_header_included_by_the_header_rebuilds`.

## BLD-02 — `dg.lock` nhận `sha256` bất kỳ

- **Mức**: Low. **Nơi**: `crates/dg/src/cdeps.rs:800`, dùng ở `toolchain.rs:754`.
- **Nguyên nhân**: chuỗi này được nối vào đường dẫn cache mà không kiểm dạng.
- **Kích hoạt**: `sha256 = "C:/đường/dẫn/khác"`. `dg run` dịch thư mục đó, không tải, không kiểm băm.
- **Ảnh hưởng**: một thay đổi trông vô hại trong `dg.lock` đổi được mã nguồn C. Người sửa được `dg.lock` thường cũng sửa được `dg.toml`, nên mức thấp.
- **Sửa và test**: chỉ nhận 64 ký tự hex; `cdeps::tests::lock_roundtrip_and_expected`.

## BLD-03 — Object hỏng trong cache được tin

- **Mức**: Low. **Nơi**: `toolchain.rs:907`, `:1152`, `:1504`, `:1699`.
- **Nguyên nhân**: chỉ hỏi file có tồn tại không.
- **Kích hoạt**: file bị cắt về 0 byte, như sau khi mất điện. Tôi giả lập bằng cách cắt file.
- **Ảnh hưởng**: mọi lần build sau báo "lỗi nội bộ của backend llvm" cho tới khi xoá cache.
- **Sửa**: file ngắn hơn 16 byte hoặc bắt đầu bằng toàn số 0 thì dịch lại. Không chống được người cố ý sửa cache; điều đó nằm ngoài mô hình đe doạ.
- **Test**: `toolchain::tests::damaged_objects_are_not_reused`.

## BLD-04 — Tên gói lạ trong index làm `dg` panic

- **Mức**: Low. **Nơi**: `crates/dg/src/registry.rs:166` và `:188`.
- **Nguyên nhân**: `&name[1..]` trên tên rỗng hoặc tên có dấu. Tên chứa `../` còn đổi được địa chỉ tải trên cùng máy chủ.
- **Sửa và test**: kiểm tên như trong `dg.toml`; `registry::tests::index_dependency_names_are_checked`. Chứng minh ở mức hàm, chưa dựng registry giả để xem `dg` panic.

## BLD-05 — Khoá cache không có phiên bản `dg`

- **Mức**: Info. Bản `dg` mới đổi cờ biên dịch mà không đổi mã nguồn runtime sẽ dùng lại object cũ. Chỉ suy ra từ mã. Đã thêm phiên bản vào khoá; lần build đầu sau khi nâng cấp sẽ dịch lại.

## Đã kiểm, không thấy lỗi

| Việc | Kết quả |
|---|---|
| Build cùng nguồn ở hai thư mục, ba chế độ | file giống hệt từng byte |
| `--release` và `--release --incremental` | cùng kết quả trên 86 chương trình panic, `tests/stdin`, 8 chương trình thread và timer (agent phụ), và trên các mầm ngẫu nhiên có `split` |
| Hai build chạy cùng lúc | cả hai thành công, cùng đầu ra (agent phụ) |
| Biến môi trường `CC`, `CFLAGS`, `ZIG_*` | không ảnh hưởng (agent phụ, đọc và chạy) |
| Bộ chia khối gặp dạng LLVM IR lạ hoặc tên trùng | báo lỗi và quay về dịch một lần, không đoán |

Chưa kiểm: đầy ổ, cache là liên kết, dừng giữa lúc ghi (build xong trước khi kịp dừng).

## Thời gian build

Chương trình ngẫu nhiên 1631 dòng và chương trình một dòng, mili giây, một máy đang có việc khác nên sai số khoảng ±20%.

| Chế độ | Lần đầu | Không đổi | Sửa một hàm | Một dòng, lần đầu | Một dòng, không đổi | Khởi động | Cỡ file |
|---|---|---|---|---|---|---|---|
| debug, `e2f19e2` | 1758 | 1003 | 1093 | 196 | 144 | 8,5 | 1045 KB |
| debug, đã sửa | 1727 | 1079 | 1155 | 317 | 125 | 8,2 | 1046 KB |
| release, `e2f19e2` | 7117 | 875 | 4424 | 216 | 123 | 8,3 | 97 KB |
| release, đã sửa | 7587 | 882 | 3937 | 485 | 154 | 8,2 | 98 KB |
| incremental, `e2f19e2` | 5988 | 1555 | 2091 | 271 | 125 | 8,2 | 274 KB |
| incremental, đã sửa | 6445 | 1908 | 2324 | 464 | 167 | 8,5 | 276 KB |

Cột "lần đầu" của bản sửa cao hơn vì khoá cache mới buộc dịch lại phần runtime một lần. Các cột khác nằm trong sai số.
Trên chương trình thật (730 nghìn dòng LLVM IR, đo trước đây): release 57–80 giây, incremental lần đầu 23,6 giây, sửa một chỗ 2,9–5,8 giây, không đổi 2,8 giây.

## Hiệu năng khi chạy

Không có thay đổi: mã C sinh ra cho cả 9 bài đo giống hệt trước và sau. Trong `tests/run`, 201 chương trình giống hệt; 24 chương trình khác đều dùng `std.fs`, `std.http` đã sửa hoặc có `?` giữa biểu thức.
Bộ nhớ khi build không đo riêng trong đợt này.

### PERF-01 — `owned` dùng lần cuối vẫn bị sao chép (đã sửa)

- **Mức**: Low (hiệu năng). **Nơi**: `crates/dg-front/src/lower.rs`, `consume`.
- **Hiện tượng**: `fn wrap(n: owned N) -> N: return N(kids=[n])` sao chép sâu `n` rồi huỷ bản gốc. Xây chuỗi dần thành chi phí bậc hai: 500, 1000, 2000 tầng mất 9, 34, 134 ms ở release. Agent phụ đo 70.000 tầng trên backend C mất 238 giây.
- **Ảnh hưởng**: chỉ chậm, không sai. Rust ở đây di chuyển miễn phí, nên lệch với mục tiêu của dự án.
- **Đề xuất**: khi biến `owned` hoặc biến cục bộ được dùng lần cuối, chuyển quyền sở hữu thay vì sao chép. Kết quả nhìn thấy không đổi. Cần đợt riêng, có đo.
- **Sửa**: `crates/dg-opt/src/last_use.rs`. Chuỗi 2000 tầng: 150 ms còn dưới 1 ms ở debug, 105 ms còn dưới 1 ms ở release, 67 ms còn dưới 1 ms trên JS.
  Trong 245 chương trình của `bench`, `tests/run`, `examples`: 15.082 chỗ sao chép sâu còn 13.467, số lần kiểm biên giữ nguyên (6174).
- **Test**: `crates/dg-opt/tests/last_use.rs` (chỗ phải chuyển và chỗ phải giữ bản sao), `tests/run/c30_last_use`, `c31_last_use_threads`. `scripts/fuzz_backends.py` có thêm bản đối chứng `copies` (`-g`, không chuyển).
