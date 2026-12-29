# Kiến trúc mục tiêu

Nền: commit `a48fb8d`. Nhãn [F], [H], [R] giải thích ở `FINAL_VISION.md`. Không đề xuất viết lại: mọi thay đổi dưới đây là thêm lớp kiểm hoặc tách file.

## 1. Đường dịch

```mermaid
flowchart LR
  S[Mã nguồn .dg] --> P[dg-parse]
  P --> F[dg-front: kiểu, sở hữu, Send]
  F --> IR[dg-ir: một IR, sở hữu tường minh]
  IR --> V[Kiểm cấu trúc và kiểu]
  IR --> O[Kiểm sở hữu trên IR - MỚI]
  IR --> A[Hạ async]
  A --> OPT[dg-opt]
  OPT --> TV[Kiểm lại phép bỏ kiểm tra - MỚI]
  OPT --> C1[Cranelift: debug]
  OPT --> C2[LLVM: release]
  OPT --> C3[C: đường lùi, sanitizer]
  IR --> C4[JS]
  IR --> I[Trình thông dịch tham chiếu - MỚI]
  IR --> VF[dg-verify: SMT]
  C1 --> L[dg-link / zig]
  C2 --> L
  C3 --> L
  L --> B[File chạy]
  RT[Runtime C + std viết bằng Dungeon] --> L
```

| Thành phần | Hiện nay [F] | Mục tiêu [R] |
|---|---|---|
| `dg-front` | `check.rs` 7.150 dòng gộp suy luận kiểu, sở hữu, `Send`, `@no_panic` | Ba bước ở `ARCHITECTURE-REVIEW.md` mục A (`ast_walk`, `Pending`, bỏ `RefCell`), không đổi hành vi |
| `dg-ir` | Kiểm cấu trúc và kiểu | Thêm `owncheck` và trình thông dịch tham chiếu; đặc tả IR là văn bản chuẩn |
| `dg-opt` | Bỏ phép kiểm theo suy luận nội bộ | Mỗi phép kiểm bị bỏ để lại một bản ghi (điều kiện, lý do) để công cụ khác kiểm lại |
| Backend | Bốn | Giữ bốn. C là nền cho sanitizer và đường lùi, không bỏ |
| `dg-link` | ELF, PE | Giữ. Mach-O vẫn qua zig (quyết định 26/12/2026) |
| `dg-verify` | Chứng minh theo hàm | Dùng chung đặc tả IR với trình thông dịch |
| Runtime | `dg_rt.h` một file | Tách theo nhóm: bộ nhớ, chuỗi và list, thread, vòng lặp, mạng, file, tiến trình |

## 2. Runtime

Lõi C cuối cùng chỉ nên giữ năm nhóm: cấp phát, thread và khoá, vòng lặp sự kiện, lời gọi hệ điều hành, và chuyển ngữ cảnh khi panic. **[F]** Giao thức đã nằm trong Dungeon thuần (HTTP, HTTP/2, WebSocket, SCTP, ICE, SRTP), và đây là hướng đúng: mã thuần Dungeon thừa hưởng T1 và T2.

Nguyên tắc cho mọi hàm C mới:
1. Tài nguyên trả về là số hiệu có thế hệ, không phải con trỏ.
2. Có chứng minh CBMC hoặc lý do ghi rõ vì sao không.
3. Qua ASan, UBSan, LSan, TSan trên Linux.

## 3. Tài nguyên hệ điều hành

**[F]** `struct Stream: fd: int` là giá trị chép được, nên "tự đóng khi hết phạm vi" không áp dụng trực tiếp: bản sao nào đóng?

| Phương án | Được | Mất |
|---|---|---|
| A. `defer` | Dễ làm, quen thuộc | Vẫn quên được; không giúp khi task bị huỷ |
| B. Struct không chép được, có hàm dọn | Bảo đảm tĩnh, dùng được cho mã người dùng | Tính năng ngôn ngữ mới, chạm hầu hết các pha; `close` bất đồng bộ là bài toán khó |
| C. Số hiệu đếm tham chiếu trong `std`, bản cuối mất thì đóng | Không đổi cú pháp hay API; đúng cả khi `?`, panic, huỷ task | Tốn một ô cấp phát mỗi tài nguyên; chỉ `std` dùng được |

**[R]** Làm C trước, vì nó đóng khoảng cách G-05 mà không phá mã hiện có. Quyết định B sau khi có ít nhất ba thư viện bên ngoài cần, và chỉ cùng một phân tích S1 trong `DESIGN.md`.

## 4. Các quyết định cần chốt sớm

| Mã | Câu hỏi | Khuyến nghị | Chặn việc nào |
|---|---|---|---|
| D-1 | Dọn tài nguyên bằng cách nào | Phương án C, xét B sau | T1.8 |
| D-2 | Cái gì là chuẩn cho ngữ nghĩa IR | Văn bản có số hiệu cộng trình thông dịch; khi lệch nhau thì sửa cho khớp trong cùng PR | T2.1 |
| D-3 | Kết quả chứng minh có được dùng để bỏ phép kiểm không | Không, trừ khi có bằng chứng kiểm lại được bằng bộ kiểm nhỏ và độc lập | T3.7 |
| D-4 | Ai ký gì trong registry | Ký chỉ mục trước, ký từng gói sau | T6.2 |
| D-5 | Dispatch động (trait object) | Chưa làm; ghi lại nhu cầu từ ứng dụng tham chiếu | Không |
| D-6 | Edition và cam kết ổn định | Chốt văn bản trước bản 0.5, có hiệu lực từ 1.0 | T6.8 |
| D-7 | Bản macOS có phát hành không | Bạn đã nói chưa cần mở rộng; giữ test trong CI, không phát hành | T7.2 |

## 5. Phần phải tin (trusted computing base)

Đây là danh sách phải đúng thì V1 mới đúng.

| Phần | Kích thước | Đang được kiểm bằng | Sau G2 |
|---|---|---|---|
| Luật sở hữu và cài đặt trong `dg-front` | 15.100 dòng | Test, 330 chương trình bị từ chối | Ra khỏi TCB một phần: `owncheck` bắt lại |
| Hạ IR và hạ `async` | `lower.rs` 3.067, `asynclower.rs` 851 | Test, so chéo | Ra khỏi TCB một phần |
| `dg-opt` | 4.000 | Test, so trước/sau | Ra khỏi TCB cho phần bỏ kiểm tra |
| Sinh mã (`dg-cgen`, `dg-clif`, `dg-llvm`) | 9.900 | So chéo ba backend | Vẫn trong TCB, thêm một bên so sánh |
| Runtime C | 9.300 | CBMC có giới hạn, sanitizer | Vẫn trong TCB, nhỏ dần |
| Cranelift, LLVM, clang trong zig | Bên ngoài | Ghim phiên bản và mã băm | Vẫn phải tin |
| `dg-link` | 3.800 | So hành vi với lld | Vẫn trong TCB |
| Bộ giải Bitwuzla | Bên ngoài | Ghim mã băm, chạy tiến trình riêng | **Không** thuộc TCB của an toàn bộ nhớ, chỉ thuộc TCB của câu "proven" |
| libc, hệ điều hành, CPU | Bên ngoài | Không | Vẫn phải tin |
| Mã trong `unsafe:` và thư viện C, Rust, Python | Của người dùng | Không | Ngoài phạm vi bảo đảm |

## 6. Ranh giới kiểm chứng

| Câu hỏi | Trong ranh giới | Ngoài ranh giới |
|---|---|---|
| `dg verify` nói "proven" | Thân hàm trên IR thoả hợp đồng với mọi đầu vào thoả `requires` | Có kết thúc, hết bộ nhớ, hết ngăn xếp, mã máy sinh ra |
| CBMC nói "proven" | Hàm runtime đúng trong kích thước ghi ở `DESIGN.md` | Kích thước lớn hơn, xen kẽ thread |
| `owncheck` (mục tiêu) đạt | IR này không đọc sau khi chuyển, không giải phóng hai lần | Backend, runtime |
| Kiểm từng lần dịch (mục tiêu) đạt | Các phép kiểm bị bỏ trong chương trình này là thừa | Các phép tối ưu khác, LLVM |

**[R]** Mỗi báo cáo của công cụ phải in cột "ngoài ranh giới" của chính nó. `dg verify` đã làm việc này (`not_checked`) **[F]**.

## 7. Self-hosting: phân tích đánh đổi

**[F]** Hiện 0% trình biên dịch viết bằng Dungeon. Cranelift là thư viện Rust, nên trình biên dịch tự dịch sẽ mất backend debug hoặc phải gọi nó qua ranh giới C.

| Được | Mất |
|---|---|
| Phép thử lớn nhất cho ngôn ngữ | Viết lại khoảng 62.000 dòng đang chạy đúng |
| Bỏ phụ thuộc rustc để build | Mất an toàn của Rust ở đúng chỗ thuộc TCB, trước khi Dungeon chứng tỏ được điều tương đương |
| Uy tín | Mọi thay đổi ngôn ngữ phải làm hai lần trong lúc chuyển |

**[R]** Không đặt self-hosting trên đường găng. Lộ trình theo mức, dừng được ở bất kỳ mức nào:

1. `dg fmt` viết bằng Dungeon, chạy song song và so từng byte với bản Rust.
2. Lexer và parser, so AST trên toàn bộ kho `.dg`.
3. Frontend, so IR từng byte.
4. Đóng vòng: bản 1 do trình biên dịch Rust dịch, bản 2 do bản 1 dịch, bản 3 do bản 2 dịch; bản 2 và bản 3 phải trùng từng byte.

Điều kiện mở: cổng G3 đạt, có workspace, và mức trước không chậm hơn 1,5 lần bản Rust.
