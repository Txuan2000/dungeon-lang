# BUILD_SYSTEM_AUDIT

Phạm vi: bản thân build workspace Rust, pipeline biên dịch Dungeon (`dng build`), cache, package manager (`pkg.rs`, `registry.rs`, `cdeps.rs`), tính tái lập. Nhãn như các báo cáo khác.

## 1. Workspace Rust

| Mục | Kết quả | Nhãn |
|---|---|---|
| `Cargo.lock` được theo dõi và đồng bộ | `--locked` thành công ở mọi lệnh, lockfile không đổi sau audit | VERIFIED |
| Dependency trực tiếp | 13 crate, 179 package tổng; crate lõi không có dependency ngoài | CODE_INSPECTED |
| Phiên bản ghim chính xác | Cranelift `=0.138.0`, `target-lexicon =0.13.6`, `object =0.40.0`; còn lại dùng caret | CODE_INSPECTED |
| Trùng phiên bản | 9 crate có hai phiên bản (`base64`, `block-buffer`, `cpufeatures`, `crypto-common`, `digest`, `getrandom`, `hashbrown`, `sha2`, `syn`): INFERRED: `ed25519-dalek` 2 kéo `sha2 0.10` còn `dng` dùng `sha2 0.11`. Chỉ tăng kích thước/biên dịch, không phải lỗi | VERIFIED (`09_cargo_tree_dups.log`) |
| Thời gian biên dịch lạnh | debug 13 s (đã có cache build), release 147 s (Windows); Linux 39 s lạnh (12 nhân) | VERIFIED |
| Cảnh báo compiler / clippy | 0 / 0 | VERIFIED |
| Edition / MSRV | edition 2021; không có `rust-version` khai báo; chạy với rustc 1.100.1 | CODE_INSPECTED |

## 2. Pipeline biên dịch Dungeon

Frontend (parse → resolve → check/borrowck → lower IR) → `dng-opt` → một trong các backend: Cranelift (debug mặc định, linker PE/ELF tự viết), LLVM (release windows-x64, link bằng linker PE riêng), C (còn lại, qua `zig cc`), JS, Python module. Runtime C `dng_rt.h` được nhúng.

- `release == debug` (cùng đầu ra) 122/122 chương trình trên Windows (`run_all`) — VERIFIED.
- Debug build clif không cần zig cho chương trình không dùng `import c` (CODE_INSPECTED + test `clif_*`). `dng check` không cần zig (README, đã chạy).
- Lùi về C: khi chương trình nằm ngoài tập con của clif/LLVM, ghi chú một dòng (CODE_INSPECTED).
- Toolchain phụ thuộc zig 0.17.1 (ghim SHA-256, tải lần đầu), cache dưới `~/.dng/cache/{zig,build,clif,llvm,obj,cbind,script,src}` — VERIFIED (thư mục tồn tại).

## 3. Tính tái lập (determinism)

| Kiểm tra | Kết quả |
|---|---|
| Build lặp lại cùng đường dẫn | 126/126 giống nhau, hai host |
| Đổi thư mục làm việc | 126/126 giống nhau (script chạy một lần với `cd tests`) |
| Đổi thư mục dự án (debug clif, linux-x64 và windows-x64) | test `debug_clif_reproducible_across_project_dirs` đạt (Windows) — VERIFIED qua `cargo test` |
| Windows host so với Linux host (`--release --target linux-x64`) | 126/126 SHA-256 giống nhau (`repro-windows.txt` so với `repro-linux.txt`) — VERIFIED |
| Dependency gói ngoài (có `[deps]`/`[c-deps]`) | Chưa nằm trong `check_reproducible.sh`; test Linux `reproducible_with_a_dep_and_panic_location_is_package_relative` được `TIEN-DO.md` ghi "hỏng trên CI Linux" cũ; **tôi không chạy được test này trên Linux** vì bin test của `dng` không biên dịch (R-03) → NOT_VERIFIED |
| Cờ quản lý đường dẫn | Vị trí panic dùng đường dẫn tương đối so với gốc project (README, test) |

Nhận xét: tái lập đã được chứng minh cho corpus 126 chương trình trên một target. Mốc "build giống từng byte trên Linux và Windows" đạt cho phạm vi đó; chưa phủ project có dependency, debug, và target khác.

## 4. Cache và vô hiệu hóa

| Thành phần | Khóa | Nhận xét | Nhãn |
|---|---|---|---|
| Helper C (clif/LLVM) | SHA-256 của zig version + target + mã helper + nội dung header (`hash_c_headers`, `toolchain.rs`) | Header `#include` gián tiếp không vào khóa (đã có từ trước); đường dẫn tuyệt đối đã được loại khỏi khóa ở 12/12 | CODE_INSPECTED |
| Bản dựng (`cache/build`) | hash đầu vào | Ghi tệp tạm rồi `rename` | CODE_INSPECTED |
| Gói (`cache/pkg/<sha256>/`) | băm cây `.dng-tree-sha256`, đặt chỉ đọc | `verify` chạy ở mỗi build; **không chạy ở nhánh offline của dependency `git`** (R-12) | CODE_INSPECTED |
| Chỉ mục registry | Cache trong bộ nhớ theo tiến trình (`registry.rs:129-168`); **không có cache trên đĩa** cho tệp chỉ mục; advisory có cache đĩa (`registry.rs:392`) | Khớp ghi chú "file chỉ mục chưa cache" của `TIEN-DO.md`: mỗi `dng build` có registry dep phải gọi mạng nếu chưa có `dng.lock` đủ | CODE_INSPECTED |
| Cache LSP | LSP gọi `pkg::offline_packages` mỗi lần; không có cache phân tích giữa các yêu cầu | Đúng với `TIEN-DO.md` (phân tích lại cả project mỗi lần tìm tham chiếu) | CODE_INSPECTED |

## 5. Package manager

| Chức năng | Trạng thái | Bằng chứng |
|---|---|---|
| `[deps]` path, git (github/gitlab/codeberg/sr.ht qua archive), registry | Implemented | `packages.rs` 14 test, `registry.rs` 10 test đạt (Windows); `pkg.rs` |
| Phân giải bắc cầu (transitive) | Implemented với giới hạn | `pkg.rs:135` "(and theirs, transitively)"; `TIEN-DO.md`: dependency gián tiếp có script phải khai lại ở `[deps]` gốc, gói chưa dùng `[c-deps]` — **không kiểm lại bằng chạy** |
| MVS (minimal version selection) + `dng.lock` | Implemented | `registry::mvs`; `dng.lock` mẫu tại `examples/raylib_game/dng.lock` |
| TOFU cho git dep không có hash | Implemented (cảnh báo) | `pkg.rs:225-232` in cảnh báo, ghi hash vào `dng.lock` |
| `dng audit` (advisory) | Implemented (offline thử với 0 gói) | `10_cli_audit.log` |
| `dng publish`, chữ ký chỉ mục, kiểm `@chủ` ↔ tài khoản GitHub | Not implemented | `TIEN-DO.md`; không có lệnh trong `main.rs` |
| Chế độ offline | Có cho LSP (`resolve(m, root, true)`) và `audit --offline`; build thường cần mạng lần đầu | CODE_INSPECTED |
| Phục hồi lỗi | Gói hỏng trong cache → lỗi rõ ("bị sửa hoặc hỏng… xóa thư mục đó rồi build lại"); đối tượng cache ghi qua tệp tạm rồi `rename` (chịu được hai tiến trình `dng` cùng build) | CODE_INSPECTED |

## 6. Vấn đề liên quan

R-03 (test Linux không biên dịch, ảnh hưởng đến cả test tái lập có dependency), R-12 (LSP/offline không kiểm băm git), R-09 (không quét lỗ hổng), R-04 (CI không tự chạy nên các kiểm tra tái lập `repro-linux`/`repro-compare` không còn hiệu lực).

## 7. Khuyến nghị

1. Thêm một project có `[deps]` (path + git băm) vào `check_reproducible.sh` và chạy trên cả hai host.
2. Bao các header gián tiếp vào khóa cache helper C bằng cách chạy `cc -MM` hoặc băm toàn bộ thư mục include.
3. Cache tệp chỉ mục registry trên đĩa có kiểm ETag/băm để `dng build` chạy offline khi `dng.lock` đã đủ.
