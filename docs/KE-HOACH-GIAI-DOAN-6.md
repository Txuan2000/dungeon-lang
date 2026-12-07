# Kế hoạch giai đoạn 6 — MVP, Windows trước

Chốt 07/12/2026 (người dùng: "cũng làm MVP giai đoạn 6 trước", đồng ý cả 5 hạng mục). Kiểm chứng tại máy, chỉ
Windows (CI tạm chạy tay vì hết phút Actions). Phần bị dời ghi thành nợ trong `TIEN-DO.md`.

| # | Hạng mục | MVP | Dời (nợ) |
| --- | --- | --- | --- |
| 1 | Runtime dựng sẵn | `dng_rt.h` → thư viện tĩnh cho `windows-x64` (debug + release), đóng gói cùng `dng`; build chương trình không biên dịch lại runtime | Target khác |
| 2 | Linker PE/COFF tự viết | Exe Windows x64 tĩnh từ object chương trình + runtime dựng sẵn + import lib hệ thống (kernel32, ws2_32…); không cần zig để link; trường hợp chưa hỗ trợ (vd. `[c-deps]`) lùi về zig | DLL, PDB/debug info, ARM64, Mach-O |
| 3 | Release qua LLVM IR | `--release`: IR Dungeon → LLVM IR → LLVM của zig (`zig cc x.ll -O3`), không qua C; output và hiệu năng ≥ bản C | Nhúng LLVM vào `dng`; debug info |
| 4 | Hiệu năng | Gộp `contains` + truy cập cùng khóa của dict (dictcount ~1,6–1,8× → mục tiêu ~1,3× C); bỏ kiểm biên/tràn khi tối ưu IR chứng minh được (vòng `for i in range(len(xs))`) | Tối ưu lớn hơn |
| 5 | Nợ nhỏ giá trị cao | LSP: định dạng khi lưu, code action (`@safe`, `.to_i32()`); `dng add` cho gói registry | Inlay hint; `dng publish` + Ed25519 |

Dời toàn bộ: liên thông Rust/Python/C++ (F13), WASI chạy thật, epoll/kqueue, closure/trait async, thread chạy song
song với async, TLS/UDP/DNS bất đồng bộ, thử CPython 3.8–3.13, phần cần Linux (ASan/TSan/fuzz, lỗi build tái lập
có gói phụ thuộc).

**Mốc nghiệm thu:** trên Windows, `dng build --release` một chương trình Dungeon thuần không gọi zig để biên dịch
C hay link (zig chỉ còn là bộ tối ưu LLVM); mọi test đạt; hiệu năng ≥ bản C hiện tại; build tái lập vẫn giữ.

**Trạng thái (07/12/2026):** đợt 2 phần ráp — release mặc định LLVM và link debug bằng linker PE riêng trên windows-x64 đã xong (xem DESIGN.md "Ráp đợt 2").

**Đợt:** 1) runtime dựng sẵn ‖ linker PE/COFF (độc lập, test trên object) ‖ backend LLVM IR; 2) ráp: build Windows
không zig + hiệu năng + LSP/`dng add`. Ước lượng 5–7 đợt, 6–9 giờ.
