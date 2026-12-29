# So sánh Dungeon, Rust, Rattle và C++

Nền: commit `a48fb8d`, 30/12/2026. Hiện trạng Dungeon ở `TECHNICAL_GAPS.md`; mã khoảng cách G-xx lấy từ đó.

**Lưu ý về tác giả.** Tài liệu này do Claude soạn. Claude là mô hình của Anthropic, và Anthropic cũng là nơi làm ra Rattle. Hãy đối chiếu phần Rattle với các nguồn đã liên kết, đừng tin lời tóm tắt ở đây.

## Cách đọc

| Nhãn | Nghĩa |
|---|---|
| **[F]** | Sự thật, có nguồn kèm theo |
| **[H]** | Giả thuyết, chưa có nguồn hay số đo |
| **[R]** | Đề xuất |
| UNKNOWN | Không có bằng chứng |

- Số của Dungeon chỉ lấy từ `TIEN-DO.md` dòng N5: một máy Windows x64, LLVM release, min-of-15, nền `abb01e0`, 27/12/2026, nhiễu khoảng ±10%.
- Không có phép đo Dungeon so với Rattle nào: UNKNOWN.
- Tài liệu này không kết luận Dungeon tốt hơn. Chỗ Dungeon đứng sau được nói rõ.
- Rattle: đọc từ kho tại commit `3237c14` ngày 29-30/12/2026. Nguồn ở mục 8, ký hiệu [Ra-1] tới [Ra-4].

## 1. Thiết kế, mô hình sở hữu, an toàn bộ nhớ (điểm 1-3)

| | Dungeon | Rust | Rattle | C++ |
|---|---|---|---|---|
| Thiết kế | Giống Python, chạy native; "verified" chỉ khi đạt cổng G4 [F] | Ngôn ngữ hệ thống, an toàn bộ nhớ không cần GC [F] [Ru-2] | Giống Rust, kiểu phụ thuộc, kiểu tuyến tính mặc định [F] [Ra-1] | Đa mô hình, tương thích ngược rất dài [F] [Cp-1] |
| Sở hữu | Giá trị (value semantics); mượn chỉ ở biên hàm; `inout`/`owned`; không cú pháp lifetime [F] | Một chủ, mượn `&`/`&mut`, lifetime [F] [Ru-2] | Như Rust, borrow checker kiểu Polonius, không được tin (untrusted) [F] [Ra-1] | Không có kiểm sở hữu trong ngôn ngữ; RAII và con trỏ thông minh theo quy ước [F] [Cp-2] |
| An toàn bộ nhớ | Ngoài `unsafe:` không có UB (mục tiêu S1); 11 lỗ đã tìm ra và sửa; chưa có kiểm thứ hai độc lập [F] | Safe Rust không UB nếu `unsafe` đúng; bản thân tài liệu không viết thẳng câu này [F] [Ru-1] | Có chứng minh, tin phần "trusted" (xem dưới) [F] [Ra-2] | UB là một phần của ngôn ngữ; an toàn bằng guideline và công cụ [F] [Cp-2] [Cp-3] |
| Lỗ đã biết | Rò do vòng `Rc`; không dọn tài nguyên tự động (G-05); luật sở hữu chưa có đặc tả đánh số (G-01) [F] | Cần `unsafe` đúng; Miri không bắt hết UB [F] [Ru-4] | Front end "silently miscompiles some programs" [F] [Ra-2] | Profiles và Safe C++ còn là đề xuất [F] [Cp-4] [Cp-5] |

**Rattle chứng minh gì.** Hợp đồng `requires`/`ensures` viết bằng logic AnTT; chứng minh trên MIR; các backend được chứng minh bảo toàn ngữ nghĩa tới file chạy x86-64 Linux; `unsafe` được chứng minh bằng separation logic [F] [Ra-1] [Ra-3]. Nếu phần tin cậy đúng, file chạy đã kiểm không có UB và thoả hợp đồng của `main` [F] [Ra-1].

**Rattle phải tin gì.** Nhân AnTT, bộ elaborator và cache; front end (nguồn sang MIR); ngữ nghĩa MIR và phát biểu định lý; hợp đồng của std; mô hình x86 và Linux (chỉ test, không chứng minh); driver; bootstrap; Bazel và cache [F] [Ra-2]. Cache AnTT cũ từng chấp nhận mệnh đề sai [F] [Ra-2]. Hợp đồng FFI là tiên đề và việc kiểm dừng ở MIR [F] [Ra-2]. Tràn ngăn xếp và hết bộ nhớ vẫn có thể abort [F] [Ra-2].

**Dungeon nên rút ra.** Cách Dungeon bỏ lifetime và mượn lưu được là đánh đổi có chủ đích; cái giá là sao chép nhiều hơn và một số chương trình đúng bị từ chối [F]. Dungeon thua Rust ở chỗ có công trình hình thức (RustBelt) cho mô hình của nó; Dungeon chưa có gì tương đương, và luật chỉ có bằng văn xuôi (G-01). **[R]** Viết luật sở hữu có số hiệu và thêm một bộ kiểm độc lập trên IR (G-01, G-06). Cách Rattle tách "bộ kiểm không được tin" khỏi nhân đáng học: bộ kiểm sở hữu sai thì chứng minh vẫn bắt được. Với Dungeon, tương ứng là `owncheck` trên IR trong `ARCHITECTURE_TARGET.md`.

## 2. Hệ kiểu và kiểm chứng (điểm 4-5)

| | Dungeon | Rust | Rattle | C++ |
|---|---|---|---|---|
| Hệ kiểu | Có kiểu tĩnh, generic; chưa có trait object [F] | Trait, generic, kiểu tĩnh mạnh [H] | Kiểu phụ thuộc, tuyến tính [F] [Ra-1] | Template, kiểu tĩnh yếu hơn về an toàn [H] |
| Kiểm chứng | `requires`/`ensures` kiểm lúc chạy; `dg verify` qua Bitwuzla cho một tập con [F] | Công cụ ngoài: Kani, Verus, Miri [F] [Ru-4] [Ru-5] [Ru-6] | Chứng minh bắt buộc cho "verified executable" [F] [Ra-1] | Công cụ ngoài; không có trong ngôn ngữ [H] |
| Ranh giới | In ra phần `not_checked` [F] | Kani: bit-precise, harness do người viết; Verus: một tập con của Rust, đang phát triển [F] | Phần tin ở mục 1 | UNKNOWN (chưa khảo sát công cụ C++) |
| Mức chín | 91 chứng minh CBMC cho runtime; 37 bản hỏng cố ý [F] | Miri chỉ kiểm lần chạy đã chạy, không chứng minh sound [F] [Ru-4]; RustBelt chứng minh một tập con thực tế [F] [Ru-7] | Research preview [F] [Ra-1] | UNKNOWN |

**Dungeon nên rút ra.** Mức kiểm chứng của Dungeon là "dần dần": chưa chứng minh được thì chương trình vẫn chạy và phép kiểm vẫn còn [F]. Rattle đi hướng khác: bảo đảm của nó chỉ có khi file chạy đã được chứng minh [F] [Ra-1]. Dungeon còn thiếu chứng minh về kết thúc, bất biến kiểu dữ liệu, `str`, `dict`, `async` (G-14). **[R]** Học cách Rattle nói rõ phần tin cậy, nhưng không đổi sang kiểu phụ thuộc: đã ghi ở `FINAL_VISION.md` mục 7. Với kết quả SMT, giữ quyết định D-3: không dùng để bỏ phép kiểm lúc chạy.

## 3. Kiến trúc trình biên dịch, backend, runtime (điểm 6-8)

| | Dungeon | Rust | Rattle | C++ |
|---|---|---|---|---|
| Kiến trúc | Một IR có kiểu, sở hữu tường minh; borrowck trong `dg-front` [F] | MIR là nơi borrow check; nhiều tầng IR [H] [Ru-8] | Front end sang MIR, chứng minh trên MIR [F] [Ra-1] | Nhiều trình biên dịch độc lập (GCC, Clang, MSVC) [H] |
| Backend | C, Cranelift (debug), LLVM (release), JS; linker riêng ELF/PE [F] | LLVM mặc định [H]; Cranelift tuỳ chọn trên nightly, SIMD chưa hỗ trợ [F] [Ru-9] | Backend chứng minh tới x86-64 Linux [F] [Ra-1] | Tuỳ trình biên dịch [H] |
| Runtime | Runtime C 9.300 dòng + std Dungeon 24.300 dòng, không có `unsafe:`; `async`, thread có phạm vi [F] | Runtime nhỏ; std dùng nhiều `unsafe` [H] | Thread, Mutex, async; panic là SIGILL, không unwind; không glibc [F] [Ra-2] | Thư viện chuẩn, không runtime bắt buộc [H] |
| Phần phải tin | Tới 9.900 dòng sinh mã, 9.300 dòng runtime C, linker, LLVM [F] (`ARCHITECTURE_TARGET.md` mục 5) | rustc, LLVM [H] | Xem mục 1 | Toàn bộ trình biên dịch [H] |

**Dungeon nên rút ra.** Dungeon thua Rattle ở chỗ chưa có đặc tả ngữ nghĩa IR (G-06): so chéo ba backend chỉ cho biết chúng giống nhau, không cho biết bên nào đúng [F]. Cả ba backend dùng chung hàm phụ và runtime C [F]. **[R]** Viết đặc tả IR và trình thông dịch tham chiếu (G-06); ghi lại lý do cho mỗi phép kiểm biên bị bỏ (G-07). Về thư viện C, cả hai đều phải tin: Rattle coi hợp đồng FFI là tiên đề, Dungeon chỉ cho gọi trong `unsafe:`; hướng thu nhỏ lõi C ở `ARCHITECTURE_TARGET.md` mục 2 là đúng.

## 4. Hiệu năng và công cụ (điểm 9-10)

| | Dungeon | Rust | Rattle | C++ |
|---|---|---|---|---|
| Hiệu năng | Xem bảng dưới | Tràn số: bật ở debug, tắt ở release [F] [Ru-10] | Zlib ~1,5× libdeflate: sơ bộ, một máy AMD EPYC 9R45 [F] [Ra-4]; "debug nhanh gấp 10 lần Rust" và "<100 ms incremental" là mục tiêu chưa đo [F] [Ra-1] | UNKNOWN (không đo trong tài liệu này) |
| Build | Release chương trình lớn: 57-80 s, `--incremental` 2,9-5,8 s (730 nghìn dòng LLVM IR) [F] (G-17) | Cranelift giúp debug nhanh hơn, theo README [F] [Ru-9] | Chưa có số công bố [F] | UNKNOWN |
| Công cụ | Gói semver, LSP, DWARF/PDB; chưa có profiler, coverage, REPL, workspace [F] | Cargo, rustup, Clippy, rustfmt [H] | Bazel; không có registry; LSP, debugger, formatter: UNKNOWN; không có line debug info [F] [Ra-1] [Ra-2] | Đa dạng, tuỳ nền tảng, không thống nhất [H] |

Số đo Dungeon (ms; Dungeon / C / Rust / Rust có kiểm tràn) [F] (`TIEN-DO.md`, N5):

| Bài | Dungeon | C | Rust | Rust+kiểm tràn |
|---|---|---|---|---|
| fib | 442 | 309 | 294 | 488 |
| dictcount | 84 | 68 | 111 | 110 |
| sieve | 86 | 75 | 94 | 93 |
| nbody | 119 | 118 | 121 | 119 |
| strbuild | 58 | 57 | 57 | 57 |
| shortlist | 74 | 72 | 89 | 88 |
| records | 208 | 336 | 460 | 465 |
| shapes | 122 | 152 | 156 | 143 |

fib chậm hơn C 1,43 lần và hơn Rust không kiểm tràn 1,5 lần; phần chênh là kiểm tràn bắt buộc theo S3 [F]. Bảng không có Rattle vì không có phép đo: UNKNOWN. Không có bảng cho Linux và macOS (G-13).

**Dungeon nên rút ra.** Dungeon thua Rust ở công cụ dày dặn và thua cả hai ở chỗ chưa canh hồi quy hiệu năng trong CI (G-13). Bài học từ Rattle: đừng công bố mục tiêu như "nhanh gấp 10 lần" khi chưa đo, và nêu rõ số mới chỉ từ một máy. **[R]** Đưa `bench/run.sh` vào CI có ngưỡng (G-13); thêm log, backtrace release, profiler (G-09).

## 5. Hệ sinh thái, đa nền tảng, sẵn sàng sản xuất (điểm 11-13)

| | Dungeon | Rust | Rattle | C++ |
|---|---|---|---|---|
| Hệ sinh thái | Registry có semver, chưa có chữ ký gói; ứng dụng lớn nhất ~600 dòng [F] (G-11, G-16) | Rất lớn; số liệu cụ thể: UNKNOWN trong tài liệu này | Không có package manager, không nhận đóng góp [F] [Ra-1] [Ra-2] | Rất lớn, nhiều thập kỷ [H] |
| Đa nền tảng | Bản cài: windows-x64, linux-x64; CI test thêm macOS, ARM64; có backend JS [F] | Tier 1: Linux/Windows/macOS; wasm32 là tier 2 [F] [Ru-3] | Chỉ x86-64 Linux, không glibc [F] [Ra-2] | Rất rộng [H] |
| Sẵn sàng sản xuất | 0.1.6, chưa có chính sách ổn định (G-12), chưa self-host [F] | Ferrocene đủ chuẩn ISO 26262 ASIL D, IEC 61508 SIL 3, IEC 62304 Class C [F] [Ru-11]; edition giữ tương thích [F] [Ru-12] | "Research preview. Not maintained"; chưa kiểm toán an toàn; không dùng cho sản xuất [F] [Ra-1] | ISO/IEC 14882:2024 (C++23) [F] [Cp-1] |
| Ổn định | Chưa có edition [F] | Edition opt-in, crate khác edition vẫn dùng chung [F] [Ru-12] | Không bảo trì [F] | Chuẩn quốc tế; an toàn đang bàn: profiles (P3081), Safe C++ (P3390) [F] [Cp-4] [Cp-5] |

**Dungeon nên rút ra.** Dungeon thua rõ ở cả ba điểm: hệ sinh thái, số nền tảng và độ chín. Rust cho thấy điều cần có: cam kết tương thích bằng edition, tier nền tảng có định nghĩa, toolchain được chứng nhận. Cách đặt tier của Rust (nền tảng nào được test sau mỗi thay đổi) áp dụng được ngay cho Dungeon. **[R]** Chốt chính sách phiên bản và edition (G-12, D-6), ghi bảng tier cho Windows, Linux, macOS, ARM64, JS; ký chỉ mục registry (G-11, D-4); viết một ứng dụng lớn để thử ngôn ngữ (G-16). Mục tiêu chứng nhận an toàn (ô tô, y tế) vẫn nằm ngoài phạm vi theo `FINAL_VISION.md` mục 5.

## 6. Dungeon nên học gì, và không nên chép gì

**Nên học**

| Học | Từ | Mã | Làm gì **[R]** |
|---|---|---|---|
| Tách bộ kiểm không được tin khỏi phần phải tin | Rattle [Ra-2] | G-01, G-06 | Thêm `owncheck` trên IR, độc lập với `dg-front` |
| Liệt kê công khai phần tin cậy và lỗi đã biết | Rattle [Ra-2] | G-01 | Giữ bảng TCB ở `ARCHITECTURE_TARGET.md`, cập nhật mỗi cổng |
| Không công bố mục tiêu như số đo | Rattle [Ra-1] | G-13 | Chỉ ghi số có máy, ngày, nhiễu; thêm canh hồi quy CI |
| Cache và bằng chứng cũ có thể sai | Rattle [Ra-2] | G-07 | Khi có bằng chứng bỏ kiểm tra, kiểm lại từng lần dịch |
| Ghi rõ UB phải do `unsafe` đúng | Rust [Ru-1] | G-03, G-04 | Giữ `unsafe:` tối thiểu; mở rộng sanitizer sang Windows/macOS |
| Phép kiểm động cho UB | Miri [Ru-4] | G-02 | Fuzz bộ kiểm sở hữu với ASan; trình thông dịch IR làm vai trò tương tự |
| Model checker cho mã người dùng | Kani [Ru-5] | G-14 | Giữ CBMC cho runtime, mở rộng `dg verify` |
| Edition và tier nền tảng | Rust [Ru-3] [Ru-12] | G-12 | Chốt văn bản trước 0.5, có hiệu lực từ 1.0 |
| Dọn tài nguyên theo phạm vi (RAII/`drop`) | Rust, C++ [Ru-2] [Cp-2] | G-05 | Phương án C ở `ARCHITECTURE_TARGET.md` mục 3 |
| Hợp đồng FFI là tiên đề, kết thúc chứng minh ở biên | Rattle [Ra-2] | G-03 | Ghi rõ trong báo cáo `dg verify` phần nào dừng ở hàm C |

**Không nên chép**

| Không chép | Vì sao |
|---|---|
| Kiểu phụ thuộc và logic AnTT | Chi phí cao, Rattle không bảo trì; đã loại ở `FINAL_VISION.md` mục 7. Xét lại chỉ khi SMT không đủ cho một ứng dụng cụ thể |
| Chỉ có bảo đảm khi đã có chứng minh | Dungeon chọn kiểm chứng dần dần; Rattle còn là research preview [Ra-1] |
| Lifetime kiểu Rust | Dungeon cố ý loại bỏ (F5); đánh đổi là sao chép nhiều hơn |
| Panic là SIGILL không unwind | Dungeon có bắt panic theo phần việc (`tests/run/c49`-`c52`) |
| Chỉ một nền tảng, một cách build (Bazel) | Dungeon cần Windows và Linux ngay; Rattle không chạy trên Windows [Ra-2] |
| Nêu mục tiêu tốc độ trước khi có số đo | Người đọc dễ hiểu nhầm mục tiêu là kết quả |
| Chỉ dùng guideline và công cụ phân tích cho an toàn (hướng C++) | Không chặn được lỗi ở cấp ngôn ngữ; mâu thuẫn với yêu cầu tối thượng của dự án [H] |

## 7. Điều chưa xác nhận

- Số đo hiệu năng Dungeon so với Rattle: không có (UNKNOWN).
- LSP, debugger, formatter của Rattle: UNKNOWN.
- Hiệu năng C++ trong tài liệu này: UNKNOWN, không khảo sát.
- Kích thước hệ sinh thái Rust (số crate, số người dùng) và C++: UNKNOWN.
- Trạng thái Polonius trong rustc: UNKNOWN; trang rustc-dev-guide chỉ là chuyển hướng khi đọc.
- Câu "safe Rust không gây UB" không có trong một câu duy nhất ở Reference; chỉ suy ra từ đoạn về tính sound [Ru-1].
- Các ô gắn [H] ở bảng (trait Rust, LLVM mặc định, nhiều compiler C++, hệ sinh thái Cargo) là kiến thức chung, chưa kiểm nguồn trong lần soạn này.
- Hiện trạng Safe C++ (P3390) sau bản R0 và quyết định cuối của WG21 về profiles: chưa xác nhận. Nguồn chỉ cho thấy P3081R2 (2025-02-04) và kế hoạch P4186R0 (2026-04-13) hướng tới C++29.

## 8. Nguồn

**Dungeon (trong repo)**
- `docs/roadmap/TECHNICAL_GAPS.md`, `ARCHITECTURE_TARGET.md`, `FINAL_VISION.md`
- `docs/AN-TOAN-BO-NHO.md`
- `TIEN-DO.md` (dòng N5, benchmark)

**Rattle** (commit `3237c1496bb7566637d2bacf51c67d8c984d4e56`, đọc 29-30/12/2026)
- [Ra-1] README: https://github.com/anthropics/rattle
- [Ra-2] THREAT_MODEL: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/docs/THREAT_MODEL.md
- [Ra-3] GUIDE: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/docs/GUIDE.md
- [Ra-4] zlib: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/examples/zlib/README.md

**Rust**
- [Ru-1] Behavior considered undefined: https://doc.rust-lang.org/reference/behavior-considered-undefined.html
- [Ru-2] The Rust Book, ownership: https://doc.rust-lang.org/book/ch04-01-what-is-ownership.html
- [Ru-3] Platform support: https://doc.rust-lang.org/rustc/platform-support.html
- [Ru-4] Miri: https://github.com/rust-lang/miri
- [Ru-5] Kani: https://github.com/model-checking/kani
- [Ru-6] Verus: https://github.com/verus-lang/verus
- [Ru-7] RustBelt (POPL 2018): https://plv.mpi-sws.org/rustbelt/popl18/
- [Ru-8] rustc-dev-guide, borrow check: https://rustc-dev-guide.rust-lang.org/borrow_check.html (chỉ đọc được trang chuyển hướng; khẳng định "borrow check trên MIR" dựa trên [Ra-1] và [Cp-5] cùng nói về MIR, nên xem là [H] cho rustc)
- [Ru-9] Cranelift backend: https://github.com/rust-lang/rustc_codegen_cranelift
- [Ru-10] Codegen options (overflow-checks): https://doc.rust-lang.org/rustc/codegen-options/index.html
- [Ru-11] Ferrocene: https://ferrocene.dev/
- [Ru-12] Edition Guide: https://doc.rust-lang.org/edition-guide/editions/index.html

**C++**
- [Cp-1] isocpp.org, the Standard: https://isocpp.org/std/the-standard
- [Cp-2] C++ Core Guidelines: https://isocpp.github.io/CppCoreGuidelines/CppCoreGuidelines
- [Cp-3] Định nghĩa UB (bản N4659, C++17): https://ece.uvic.ca/~frodo/cppdraft/n4659/html/defns.undefined
- [Cp-4] P3081R2, Core safety profiles for C++26: https://isocpp.org/files/papers/P3081R2.pdf ; kế hoạch P4186R0: https://www.open-std.org/jtc1/sc22/wg21/docs/papers/2026/p4186r0
- [Cp-5] P3390R0, Safe C++: https://www.open-std.org/jtc1/sc22/wg21/docs/papers/2024/p3390r0.html
