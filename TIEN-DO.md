# Tiến độ Dungeon

Cập nhật 04/12/2026. Đối chiếu theo bảng yêu cầu F/N/S trong `docs/Dungeon-dac-ta-va-yeu-cau.md` §14.
Hợp đồng triển khai chi tiết nằm trong `DESIGN.md`.

Đo lần cuối (04/12/2026): `cargo test --workspace` 368/368, `tests/run_all.sh` 356/356 (chương trình, panic, lỗi biên dịch, FFI, `dng test`, `dng fmt`, Python, mỗi chương trình thêm qua `--target js` và so release với debug), clippy `-D warnings` sạch.
`examples/raylib_game` build và chạy trên windows-x64.

Kế hoạch giai đoạn 5 (chia bước, ưu tiên vận hành được): [docs/KE-HOACH-GIAI-DOAN-5.md](docs/KE-HOACH-GIAI-DOAN-5.md).

## Theo giai đoạn

| Giai đoạn | Trạng thái | Còn thiếu |
| --- | --- | --- |
| 1 — Lõi ngôn ngữ | ✅ Xong (F1, F2, N2, N4, N8, S2–S4, S10); N5 đã đo (`bench/`) | N5 chưa đạt ở nối chuỗi (29× C) và dict (2,7×) |
| 2 — Hệ kiểu | ✅ Xong (F3, F4, F5, F14 `-> ref T`, S1), S19 (fuzz/sanitizer có job CI) | CI trên GitHub (repo riêng `Txuan2000/dungeon-lang`): lint, test Ubuntu + Windows, cross, fuzz, sanitize, scratch xanh (05/12/2026); `repro` đã sửa tại máy (96/96 tái lập), chờ CI |
| 4 — Toolchain | ✅ Đạt tiêu chí đặc tả (bản thu hẹp đã chọn) — **chưa phải bản người khác dùng được**: chưa phát hành, stdlib còn tối thiểu. Hoàn thiện = std cốt lõi + phát hành `0.1.0-alpha` (bước 4.H trong kế hoạch). Đã có: F8, F9, F15, S5, S6, S14, S16, S20, N3; N6 cho debug Linux qua `--backend clif` + linker ELF tự viết (~75 ms so với ~285 ms). **Mốc đạt** (kiểm tại máy): `dng` tĩnh trong image `FROM scratch` build cho linux-x64/arm64 | N1 chưa trọn (zig vẫn cần cho helper C, release, Windows); đường clif chưa là mặc định |
| 5 — Trải nghiệm | Có F10 (`@export_python`, mốc: Python gọi hàm Dungeon), F11 (`dng lsp` + extension VS Code), N7, S15, S17 (`std.random`, `std.crypto`) | async/await (F16), registry (S12), `dng audit` (S13) |
| 6 — Mở rộng | Có F12 (Windows/macOS/wasm32 nhờ zig); crate `dng-jsgen` (F17, S18) và `dng-opt` (F18) xong nhưng **chưa nối vào CLI** | Nối `--target js` + bật tối ưu ở `--release`; Rust/Python/C++ (F13, S9); mốc build giống từng byte trên host Linux và Windows |

## Đã làm được

- **Ngôn ngữ:** thụt lề, `struct`/`enum`/`match` đủ trường hợp, tuple, `list`, `dict` giữ thứ tự chèn,
  f-string có định dạng, chuỗi `"""`, generic, `trait` + method mặc định, `Option`/`Result`/`?`,
  ownership `inout`/`owned` không có lifetime, `ref struct`, `when os/arch`, lambda không thoát
  (bắt biến chỉ đọc), `std.thread.scope` + `channel` + kiểm `Send`/`Sync`. Tràn số, vượt biên, ép kiểu
  sai đều panic ở cả debug lẫn release. Ép kiểu số là method (`x.to_i32()`), không có `x as T`.
- **FFI C:** `import c "x.h"` qua `zig translate-c` (cả macro hằng), callback (`fn(...)` → tên hàm
  top-level), hàm varargs (`@c_varargs`), union (`@c_union`, đọc field trong `unsafe:`), mảng cố định
  `array[T, N]`, `p.cast[U]()`, `[c-deps]` (`url` / `git`+`tag`
  GitHub / `path`) có SHA-256 trong `dng.lock`, `ptr[T]`, `unsafe:` + `@safe`.
- **4.H (04/12/2026):** vị trí panic không còn tốn chi phí khi không panic (vị trí là hằng số truyền vào
  nhánh lỗi; fib 2,1× → 1,46× C); hướng dẫn "Học Dungeon trong 30 phút" (`docs/hoc-dungeon/`, 16 ví dụ
  trong `examples/hoc/` đều nằm trong bộ test); `dng doc` sinh tài liệu Markdown cho std từ chú thích `##`.
- **05/12/2026:** build tái lập không phụ thuộc cách gõ đường dẫn (vị trí panic dùng đường dẫn tương đối so với
  gốc project hoặc thư mục file chính); `std.process` (`run`, `run_timeout`, không qua shell, từ chối `.bat`/`.cmd`
  trên Windows), `os.exe_path()`; script build có `build.run` khi được cấp `[permissions.x] run = [...]`.
- **Công cụ:** `run`, `build`, `check`, `test` (`@test`, `assert`, `assert_eq`), `fmt` (một kiểu, có
  `--check`), `add` (`raylib`, `sqlite`), `new`, `targets`, `bindgen`, `emit-c`; 8 target; build tái lập;
  Zig ghim hash; hardening PIE/RELRO/NX/stack protector; `--deny-unsafe`; LSP: lỗi khi gõ, hover,
  outline, nhảy định nghĩa, gợi ý.

## Giới hạn đã biết — xử lý ở giai đoạn sau

Gom từ báo cáo của các đợt và review. Cột "Xử lý" là giai đoạn nên giải quyết; khi làm xong một mục thì
xóa dòng đó và ghi vào phần "Đã làm được".

**Ngôn ngữ**

| Giới hạn | Hiện trạng / cách né | Xử lý |
| --- | --- | --- |
| Tham chiếu trong `ref struct`: chỉ tạo bằng `let` bất biến từ lời gọi `-> ref`, field chỉ đọc, không trả về/không `inout` | Luật an toàn tối thiểu | 5 |
| Trait có tham số kiểu: chưa có method mặc định, bound trên tham số trait, `impl` cho kiểu cụ thể `W[int]` | — | 5 |
| `to_upper`/`to_lower` chỉ Latin/Hy Lạp/Kirin 1-1 (`ß` giữ nguyên); chỉ có `xs.join(sep)`; lỗi `sort` trên kiểu không Ord nhắc tên nội bộ `__list_sort` | — | 5 |

**Thread / runtime**

| Giới hạn | Hiện trạng / cách né | Xử lý |
| --- | --- | --- |
| Panic trong module Python thành `RuntimeError` nhưng giá trị của lời gọi bị hủy giữa chừng bị rò | longjmp không chạy drop | 5 |
| Module Python mới thử trên CPython 3.14, chưa thử bản 3.8–3.13 thật | Chỉ dùng API có trong stable ABI từ 3.2 | 5 |
| Hiệu năng dict: dictcount ~1,70–1,79× C (mục tiêu ≤ 1,7×) sau khi `d[k] op= v` chỉ tra băm 1 lần; còn `if d.contains(k): d[k] += 1` tra 2 lần | Gộp `contains` + truy cập cùng khóa ở `dng-opt` | 6 |
| `ir::Builtin::SetLoc` còn trong IR chỉ làm dấu vị trí lúc biên dịch (không sinh mã); vài panic sâu (extern C random/stdin, `recv`, `spawn`) vẫn đặt vị trí qua biến thread-local trước lời gọi; panic hết bộ nhớ không in vị trí | Gắn vị trí vào từng `Rvalue`/`Place` cần tái cấu trúc IR | 5 |
| `std.process`: trên Windows tiến trình con thừa kế mọi handle thừa kế được (không chỉ hai đầu pipe); timeout chỉ kill tiến trình con, không kill cháu; `build.run` trong script: khi script quá giờ, tiến trình con có thể sống tiếp trên POSIX (Windows đã có Job Object); mã POSIX mới kiểm biên dịch chéo, chưa chạy trên Linux/macOS thật | Ghi `shortcut:` trong code | 5 |
| Gốc project = thư mục hiện tại; `dng` chưa tự tìm `dng.toml` ở thư mục cha | Chạy `dng` từ gốc project | 5 |
| Panic không có backtrace tên hàm; panic trong module Python không có vị trí | — | 5 |
| `std.fs.rename` trên Windows xóa đích trước (không nguyên tử); `remove` chỉ file/thư mục rỗng; `std.fs` trả `Result[bool, …]` vì chưa có Result rỗng | — | 5 |
| Chưa chạy chương trình stdin/args/fs trên runtime wasi thật | Chỉ kiểm build | 6 |
| Raylib macOS chưa có bảng (cần Cocoa, không thử được) | Linux đã chạy qua `linux-x64-gnu` + `[host-deps]` | 6 |
| Script build: không giới hạn bộ nhớ trên macOS | Thời gian có giới hạn | 6 |

**FFI C**

| Giới hạn | Hiện trạng / cách né | Xử lý |
| --- | --- | --- |
| Callback C truyền dưới dạng `void*` | Hợp lệ với zig cc mặc định, cảnh báo nếu bật `-pedantic` | 6 (khi có backend tự viết) |
| Hằng struct có field mảng: zig translate-c không dịch được compound literal lồng của C | cbind/frontend hỗ trợ, nhưng chỉ kiểm bằng đầu vào viết tay | 6 |

**Backend JS / tối ưu IR**

| Giới hạn | Hiện trạng / cách né | Xử lý |
| --- | --- | --- |
| Tối ưu IR chưa gập số học `f32`, ép float↔int, chuỗi; chỉ gập `Switch` ngay sau phép gán variant | Cố ý thận trọng | 6 |
| JS: khi đệ quy quá sâu, JS xả stdout trước khi chết, C có thể mất phần stdout đang đệm | Cả hai đều chết với SIGSEGV/0xC00000FD | 6 |

**Chưa làm / lệch so với đặc tả (rà soát 04/12/2026)**

| Hạng mục | Hiện trạng | Xử lý |
| --- | --- | --- |
| N5 sau đợt L1 (`bench/run.sh`, Windows, best-of-7): nbody 0,97×, sieve 1,12×, fib 1,42×, dict 1,68×, nối chuỗi ~1,7× so với C | Chi phí còn lại chủ yếu là kiểm tràn số/biên (bắt buộc theo S2/S3) | 6 (tối ưu IR bỏ kiểm khi chứng minh được) |
| `git =` chỉ hỗ trợ github.com, gitlab.com, codeberg.org, git.sr.ht qua archive | Host khác báo lỗi rõ | 5 |
| S20: kênh báo lỗi riêng tư | `SECURITY.md` còn `<email bảo mật — điền sau>` | Ngay (người dùng cung cấp email) |
| `dng add <gói>` | Chỉ có danh mục C dep (`raylib`, `sqlite`); gói Dungeon cần registry | 5 |
| Cú pháp tự thêm ngoài đặc tả | `const` (chỉ binding), `array[T, N]`, `@c_type/@c_partial/@c_union/@c_varargs`, `@test`, `assert`, `p.cast[U]()`, `null_ptr()` | Đưa vào đặc tả nếu giữ |


**Công cụ**

| Giới hạn | Hiện trạng / cách né | Xử lý |
| --- | --- | --- |
| Backend clif: module Python (`--python`) vẫn qua C; chương trình có callback sở hữu giá trị heap lùi về C; c-dep có `libs` dùng zig link | 98/98 chương trình test đi clif | 5 |
| Linker tự viết (static-PIE, linux-x64): chưa có IFUNC, link động, TLS descriptor; không gộp CIE, không tail-merge chuỗi; `SHF_MERGE` chỉ entsize 1; `.symtab` thiếu symbol do linker tạo; bỏ section debug nén; PIE báo lỗi với `R_X86_64_32` tới symbol cần dời hoặc `R_X86_64_64` trong section chỉ đọc | Gặp trường hợp chưa hỗ trợ → lùi về zig | 6 |
| Khóa bí mật ký phát hành chỉ có một bản ở `%USERPROFILE%\.dng-release-key\` | Mất là không ký được bản cập nhật cho các bản đã cài → cần sao lưu ngoại tuyến | Ngay (việc của người giữ khóa) |

## Đợt 1 (04/12/2026) — đã xong

Làm bằng subagent Sonnet (Copilot và Antigravity hết quota), prompt gốc trong `docs/tasks/`:

- `@export_python`: `dng build --python file.dng` → `.pyd`/`.so` theo stable ABI của CPython (abi3, không
  cần `Python.h`); `tests/python/` chạy trong `run_all.sh` khi có `python`.
- `std.random` (`secure_int`, `secure_bytes`, `rng`) và `std.crypto.constant_time_eq`; test 53, 54.
- `crates/dng-jsgen`: IR → JavaScript, 44/55 chương trình `tests/run` khớp backend C từng byte trên node.
- `crates/dng-opt`: gập hằng, gập nhánh, bỏ code chết, bỏ biến tạm thừa, lan truyền hằng; 62 chương trình
  khớp trước/sau tối ưu.
- Review tìm ra lỗi runtime C: NaN/vô cực in khác nhau theo libc (`-nan(ind)` trên Windows) → đã chuẩn hóa
  `nan`/`inf`/`-inf` ở mọi đường in; test 56.

## Đợt sửa các mục chưa làm/chưa đạt (04/12/2026)

24 giới hạn đã xử lý (4 subagent Sonnet + reviewer; không test cũ nào bị nới lỏng — đã so với bản chụp):
F14 `-> ref T`, `@unchecked`, suy kiểu lambda sau các đối số khác, hover tham số lambda, `ptr == ptr`, chỉ số
kiểu nguyên bất kỳ, ghi phần tử mảng trong union; `recv()` panic khi kênh đóng, thread Windows dùng
`<windows.h>`, `secure_bytes` một lời gọi, panic trong module Python → `RuntimeError`, `.so` Python cho
Linux dùng glibc, kiểm độ dài mảng struct C với header; `--target js`, std `fs`/`random`/`crypto` trên JS,
`--release` chạy `dng-opt`, cache `path` dep băm mọi file, `pack.sh` chạy trên host bất kỳ; cbind trùng tên,
bug `dng fmt` (comment sau `@attr`), đường dẫn `dng fmt` thống nhất `/`, định dạng `examples/`, test LSP với
`import c`; N5 đo bằng `bench/run.sh`.

## Đợt L1 + L2a (04/12/2026)

L1 (17 mục): module người dùng, tham chiếu trong `ref struct`, `split_half`, nối chuỗi tại chỗ (29× → ~1,7× C),
dict nhanh hơn, bỏ `NOMINMAX`, panic trong callback C được ném lại, Python ≥ 3.8, `-pthread` cho glibc, chạy không
cần `HOME`, `git =` thêm gitlab/codeberg/sr.ht, sửa JS (thông báo lỗi `fs`, làm tròn `i64→f32`, đệ quy sâu),
tối ưu IR thêm, linker tự viết sinh static-PIE + RELRO + symbol/`.eh_frame`.
L2a: closure thoát (lưu/trả về được, bắt theo giá trị), format lồng `{x:>{w}}`, Cranelift đầy đủ hơn và là
backend mặc định cho debug (Linux ~85 ms so với ~267 ms backend C), S11 `[permissions]` + script build trong
sandbox, `[host-deps]`. 4 test cũ kiểm chính các giới hạn vừa gỡ đã được đổi theo đồng ý của người dùng.

## Phát hành npm

Cấu hình trong `npm/` (theo mẫu của ngd): gói `@dungeon2k/dng` (lệnh `dng`, chọn binary qua
`optionalDependencies`, `install.js` tự cài bù khi npm bỏ qua gói nền tảng) + `@dungeon2k/dng-win32-x64` +
`@dungeon2k/dng-linux-x64` (musl tĩnh, build trong WSL). Version lấy từ `[workspace.package]` của
`Cargo.toml`; ba `package.json` phải trùng. Phát hành: tạo `npm/.env` từ `npm/.env.example` (NPM_TOKEN),
rồi `npm/publish.sh` (chạy `pack.sh`: build Windows + WSL, sinh THIRD-PARTY-LICENSES.txt, `npm pack --dry-run`).
`0.1.0-alpha.1`: `pack.sh` đã chạy trọn (04/12/2026, khóa thật), cài thử gói Windows bằng npm và gói Linux trong WSL
đều chạy. **Đã publish `0.1.0-alpha.1` lên npm (05/12/2026)**, cài thử từ npm trên Windows chạy đúng. Cài một lệnh không cần node: `scripts/install.ps1` / `scripts/install.sh` (tải tarball
từ registry npm, kiểm `dist.integrity` + `SHA256SUMS`, cài vào `%LOCALAPPDATA%\dng\bin` / `~/.local/bin`).

Chữ ký số + `dng self-update` (S14): mỗi gói nền tảng chứa thêm `dng(.exe).sig` (Ed25519 thô 64 byte trên
đúng bytes của binary) và `SHA256SUMS`; `pack.sh` ký + verify, bắt buộc env `DNG_SIGNING_KEY`. `dng self-update
[--check]` đọc `https://registry.npmjs.org/@dungeon2k/dng-<plat>/latest`, so version (semver), tải tarball (chỉ
https), kiểm `dist.integrity` (sha512), kiểm chữ ký bằng khóa công khai biên dịch sẵn rồi mới thay binary.
`PUBLIC_KEY_HEX` trong `crates/dng/src/release.rs` là khóa thật; khóa bí mật ở `%USERPROFILE%\.dng-release-key\`
(ngoài repo, cần sao lưu ngoại tuyến). Phát hành: `export DNG_SIGNING_KEY=<thư mục>/dng-release.key`, chạy
`npm/publish.sh`.
