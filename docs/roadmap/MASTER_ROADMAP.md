# Roadmap tổng thể

Nền: commit `a48fb8d`, 30/12/2026. Đọc kèm: `TECHNICAL_GAPS.md` (hiện trạng, mã G-xx), `ARCHITECTURE_TARGET.md` (kiến trúc, quyết định D-x), `ACCEPTANCE_CRITERIA.md` (cổng G0–G6), `COMPETITIVE_ANALYSIS.md`, `FINAL_VISION.md`.

Roadmap này là kế hoạch, chưa có việc nào dưới đây được làm, trừ chỗ ghi "đang có". Không có hạn ngày; thứ tự do phụ thuộc quyết định.

## 1. Trả lời ngắn năm câu hỏi

**1. Dungeon đang ở đâu?** Một ngôn ngữ biên dịch dùng được cho chương trình nhỏ và vừa: bốn backend, thư viện chuẩn rộng (HTTP/2, TLS, WebRTC, SQLite) không có `unsafe:`, kiểm thử dày. Phiên bản 0.1.6, 26 ngày sau commit đầu tiên. Chưa có bằng chứng dùng thật ở quy mô lớn.

**2. Thiếu gì để dùng thật?** Bằng chứng độc lập cho luật sở hữu (G-01, G-02), tài nguyên tự đóng (G-05), chẩn đoán ở bản release (G-09), huỷ task (G-10), chữ ký gói (G-11) và cam kết ổn định (G-12).

**3. Cần gì để an toàn và nhanh gần Rust?** Về tốc độ, các bài đo nhỏ đã trong ngưỡng N5 trên một máy Windows; còn thiếu bài đo kiểu ứng dụng và canh hồi quy. Về an toàn, thiếu nhất là **người gác thứ hai**: hôm nay chỉ có frontend đứng giữa một luật sai và lỗi bộ nhớ, và đã bảy lần nó để lọt một chương trình đọc bộ nhớ đã giải phóng hoặc sống quá phạm vi.

**4. Cần gì để kiểm chứng thật, không chỉ ghi chú SMT?** Ngữ nghĩa IR viết ra (T2.1), bộ mã hoá được đối chiếu với ngữ nghĩa đó (T4.5), chứng minh kết thúc và bất biến kiểu (T4.1, T4.2), và nối được từ IR xuống mã máy ít nhất cho phần bỏ kiểm tra (T2.5). Thiếu mắt xích cuối thì "proven" chỉ đúng tới IR.

**5. Đích cuối là gì?** Bốn tầng bảo đảm tách bạch, một IR có đặc tả và có người gác độc lập, runtime C nhỏ dần, bộ công cụ đủ dùng hằng ngày. Self-hosting không nằm trên đường găng.

## 2. Đồ thị phụ thuộc

```mermaid
flowchart TD
  P0[Phase 0: Nền tin được] --> G0{{G0}}
  G0 --> P1[Phase 1: An toàn bộ nhớ]
  G0 --> P2[Phase 2: Đúng đắn trình biên dịch]
  P1 --> G1{{G1}}
  P2 --> G2{{G2}}
  G1 --> P3[Phase 3: Hiệu năng]
  G2 --> P3
  G2 --> P4[Phase 4: Kiểm chứng]
  G1 --> P5[Phase 5: Runtime]
  G0 --> P6[Phase 6: Công cụ và gói]
  P3 --> G3{{G3}}
  P4 --> G4{{G4}}
  P5 --> G5{{G5}}
  P6 --> G6
  G0 --> P7[Phase 7: Nền tảng và phát hành]
  G3 --> P9[Phase 9: Dùng thật]
  G5 --> P9
  P7 --> P9
  P9 --> G6{{G6 = 1.0}}
  G4 -.-> G6
  G3 --> P8[Phase 8: Self-hosting]
  P6 --> P8
```

**Đường găng tới 1.0** gồm hai nhánh gặp nhau ở Phase 9:

- An toàn và vận hành: T1.1 → T1.3 → T1.10 → G1 → (T1.8 → T5.1) → G5 → T9.3 → G6.
- Đúng đắn và hiệu năng: T2.1 → T2.2 → T2.3, T2.5 → G2 → T3.5 → G3 → Phase 9 → G6.

**Đường găng của kiểm chứng:** T2.1 → T2.2 → T4.5 → T4.1 → T4.9 → G4.

**Làm song song được ngay:** Phase 1 và Phase 2 sau G0; Phase 6 gần như độc lập với cả hai; các việc tài liệu (T1.1, T2.1, T6.9).

**Việc chặn nhiều việc khác nhất:** T2.1 (chặn T2.2 và T2.5, qua đó cả T4.5), T1.1 (chặn T1.2, T1.3, T1.4), T1.8 (chặn T5.1 và T5.2), T0.6 (chặn T1.5 và T7.8).

**Quy tắc xếp hàng:** còn việc P0 hoặc P1 chặn cổng đang mở thì không nhận việc P2, P3 của phase sau, trừ sửa lỗi người dùng báo.

## 3. Các phase

Cột "Chặn bởi" trống nghĩa là làm ngay được. Mỗi việc là một PR, trừ chỗ ghi "nhiều PR". Mọi PR theo định nghĩa "xong" ở `ACCEPTANCE_CRITERIA.md` mục 1.

### Phase 0. Nền tin được

- **Mục tiêu:** kết quả "xanh" có nghĩa thật.
- **Hiện trạng:** CI rộng, chọn job theo file, có kiểm nhanh tại máy. **Đã xong T0.1, T0.3, T0.4:** so tái lập Linux và Windows là job bắt buộc; test tự bỏ qua ngoài danh sách `scripts/skips.sh` làm CI đỏ (`scripts/no_skips.sh`); job `c-compilers` so gcc với clang trên `tests/run` và `tests/panic`, ở Linux và Windows. Còn thiếu số đo độ phủ.
- **Khoảng cách:** G-03 (một phần).
- **Phụ thuộc:** không.

| Việc | Nội dung | P | File | Test | Chặn bởi |
|---|---|---|---|---|---|
| T0.1 | Cho `repro-compare` thành bắt buộc, sửa nguyên nhân lệch nếu có | P1 | `.github/workflows/ci.yml`, `scripts/check_reproducible.sh` | Hai file mã băm trùng | |
| T0.2 | Đo độ phủ hằng tuần bằng `cargo llvm-cov` cho crate và runtime | P2 | `.github/workflows/fuzz-long.yml` | Có báo cáo theo crate | |
| T0.3 | Đưa danh sách bỏ qua được phép của `verify_all.sh` lên CI: test tự bỏ qua ngoài danh sách thì đỏ | P1 | `scripts/ci_test.sh`, `tests/run_all.sh` | Gỡ `node` thì đỏ | |
| T0.4 | So kết quả mã `emit-c` giữa gcc và clang trên cả kho, ở cả Windows. gcc đang có trong job `sanitize`, chỉ trên Linux | P1 | `scripts/`, `ci.yml` | Lỗi thứ tự tính ở mục 6 phải bị bắt lại | |
| T0.5 | Bảng năng lực có liên kết bằng chứng, script kiểm liên kết còn sống | P2 | `docs/roadmap/TECHNICAL_GAPS.md`, script mới | Xoá một test thì script báo | |
| T0.6 | Tách `dg_rt.h` theo nhóm, ghép lại lúc build; mã C sinh ra không đổi một byte | P1 | `crates/dg-cgen/runtime/`, `crates/dg-cgen/build.rs` (mới) | So `emit-c` trước và sau trên cả kho | |
| T0.7 | Dọn `check.rs` theo ba bước ở `ARCHITECTURE-REVIEW.md` mục A: `ast_walk`, `Pending`, bỏ `RefCell` | P2 | `crates/dg-front/src/` | IR sinh ra không đổi | |

- **Bảo mật:** T0.3 đóng đường "test an toàn không chạy mà vẫn xanh".
- **Hiệu năng:** không đổi mã sinh ra. T0.2 và T0.4 tốn thêm phút CI, đặt lịch tuần nếu quá 10 phút.
- **Nghiệm thu và xong:** cổng G0.

### Phase 1. An toàn bộ nhớ và sở hữu

- **Mục tiêu:** một lỗi trong bộ kiểm sở hữu không còn đi thẳng tới lỗi bộ nhớ.
- **Hiện trạng:** luật chạy được, 330 chương trình bị từ chối đúng; 11 lỗ đã tìm và sửa, bảy trong đó lọt qua bộ kiểm; **Đã xong T1.1 tới T1.4:** 27 luật ở `docs/spec/OWNERSHIP.md`, script đối chiếu với mã và test, và người gác thứ hai trên IR (`dg_ir::owncheck`) chạy trong bản debug của `dg`, và bộ sinh chương trình `scripts/fuzz_ownership.py` (gỡ 23 trong 25 phép kiểm thì bị phát hiện trong một phút, hai phép còn lại là lớp thứ hai).
- **Khoảng cách:** G-01 tới G-05.
- **Phụ thuộc:** G0, riêng T1.1, T1.6 và T1.7 làm ngay được.

| Việc | Nội dung | P | File | Test | Chặn bởi |
|---|---|---|---|---|---|
| T1.1 | Viết luật sở hữu có số hiệu: move, mượn, `inout`, đóng băng, view, closure, `Send`, `await` | P0 | `docs/spec/OWNERSHIP.md` (mới) | Mỗi luật trỏ tới mã và test | |
| T1.2 | Script đối chiếu luật với test: đủ một nhận, một từ chối | P0 | `scripts/` | Bỏ một test thì đỏ | T1.1 |
| T1.3 | `owncheck` trên IR: đọc hoặc giải phóng thứ đã chuyển, giải phóng hai lần, bỏ sót giải phóng. Nhiều PR: đường thẳng, nhánh, vòng lặp, sau khi hạ `async` | P0 | `crates/dg-ir/src/owncheck.rs` (mới), `crates/dg/src/main.rs` | Đột biến lại bảy lỗ cũ lọt qua bộ kiểm | T1.1 |
| T1.4 | Fuzz sở hữu: sinh chương trình có view, closure, `inout`, rồi chạy ASan nếu được nhận; biến đổi cố ý sai thì phải bị từ chối | P0 | `scripts/fuzz_backends.py` hoặc bản tách | Gỡ một luật thì tìm ra trong một giờ | T1.1 |
| T1.5 | Kiểm mọi cách xen kẽ cho kênh, `Arc`, `park`: thử một công cụ model checking trên mã rút gọn, báo cáo rồi mới quyết | P0 | `tests/proofs/` | Bản hỏng cố ý phải bị bắt | T0.6 |
| T1.6 | ASan cho runtime trên Windows và macOS | P0 | `scripts/`, `platforms.yml` | Chương trình cố ý đọc ngoài biên bị báo | |
| T1.7 | Gom các thao tác chỉ dùng trong `unsafe:` về một bảng, mỗi dòng một test | P1 | `crates/dg-front/src/check.rs` | Script đối chiếu | |
| T1.8 | `std` tự đóng tài nguyên theo D-1 (phương án C). Nhiều PR: socket, tiến trình con, SQLite, DTLS | P1 | `std/net.dg`, `std/process.dg`, `std/sqlite.dg` | 10.000 lần thoát sớm không tăng handle | D-1 |
| T1.9 | Rà ranh giới FFI: C, C++, Rust, Python; so kích thước và vị trí trường với trình dịch C; fuzz bộ đọc header | P1 | `crates/dg-cbind/`, `crates/dg/src/rust_dep.rs` | Header lạ không làm `dg` sập hay sinh sai kiểu | |
| T1.10 | Người ngoài dự án rà luật và `owncheck` | P1 | Báo cáo trong `docs/audit/` | Mọi phát hiện có việc theo dõi | T1.3 |

- **Bảo mật:** toàn bộ phase là bảo mật. Lỗ tìm được phải báo theo `SECURITY.md`.
- **Hiệu năng:** `owncheck` chỉ chạy trong test và bản debug của `dg`, trừ khi đo được dưới 3% thời gian dịch. T1.8 tốn một ô cấp phát mỗi tài nguyên.
- **Nghiệm thu và xong:** cổng G1.

### Phase 2. Đúng đắn của trình biên dịch

- **Mục tiêu:** biết backend nào đúng khi chúng lệch nhau, và mọi phép kiểm bị bỏ đều kiểm lại được.
- **Hiện trạng:** so chéo bốn backend, bộ kiểm cấu trúc IR chạy cả ở bản phát hành.
- **Khoảng cách:** G-06, G-07, G-08.
- **Phụ thuộc:** G0; T2.1 làm ngay được.

| Việc | Nội dung | P | File | Test | Chặn bởi |
|---|---|---|---|---|---|
| T2.1 | Đặc tả IR: nghĩa của từng lệnh, thứ tự tính, điểm panic, sở hữu. Nhiều PR theo nhóm lệnh | P1 | `docs/spec/IR.md` (mới) | Script so với enum trong `dg-ir` | |
| T2.2 | Trình thông dịch tham chiếu cho IR, viết đơn giản, không tối ưu | P1 | `crates/dg-ir/` hoặc crate mới | Chạy đúng `tests/run` không cần hệ điều hành | T2.1 |
| T2.3 | Đưa trình thông dịch vào `fuzz_backends.py` làm bên so thứ năm | P1 | `scripts/fuzz_backends.py` | Backend bị sửa hỏng thì bị chỉ đích danh | T2.2 |
| T2.4 | Bộ sinh thêm `async`, kênh, `Rc`, closure cất lại, view | P1 | `scripts/fuzz_backends.py` | Thống kê số lần từng loại | |
| T2.5 | Kiểm từng lần dịch cho phép bỏ kiểm biên và tràn: bộ tối ưu ghi lý do; chế độ kiểm giữ lại phép kiểm và báo nếu nó đáng lẽ phải panic; sau đó kiểm lý do bằng SMT | P1 | `crates/dg-opt/src/facts.rs`, `crates/dg-verify/` | Suy luận sai cố ý bị bắt | T2.1 |
| T2.6 | Bộ bản hỏng cố ý cho `dg-opt`, `asynclower`, `move_last_uses` | P1 | `crates/dg-opt/tests/` | Mọi bản hỏng bị bắt | |
| T2.7 | Đối chiếu linker với lld: symbol, vị trí, quyền của từng vùng nhớ | P2 | `crates/dg-link/tests/` | Tráo một vị trí thì đỏ | |
| T2.8 | Bảng phần phải tin tự sinh (số dòng, cách kiểm) | P3 | `scripts/`, `ARCHITECTURE_TARGET.md` | Lệch thì script báo | |

- **Bảo mật:** T2.5 giảm nguy cơ mất kiểm biên, tức lỗi hậu quả P0.
- **Hiệu năng:** không đổi mã sinh ra ở chế độ thường.
- **Nghiệm thu và xong:** cổng G2.

### Phase 3. Hiệu năng

- **Mục tiêu:** giữ và chứng minh ngưỡng N5, rồi mới tối ưu theo số đo.
- **Hiện trạng:** đạt N5 trên một máy Windows. HTTP được đo trên bốn hệ máy trong CI, không có ngưỡng. Không canh hồi quy.
- **Khoảng cách:** G-13, G-17.
- **Phụ thuộc:** G1, G2 cho mọi phép tối ưu mới. T3.1 và T3.2 làm ngay được.

| Việc | Nội dung | P | File | Test | Chặn bởi |
|---|---|---|---|---|---|
| T3.1 | Canh hồi quy trong CI bằng số lệnh máy | P2 | `bench/`, `ci.yml` | Cài lùi cố ý 10% thì đỏ | |
| T3.2 | Thêm sáu bài kiểu ứng dụng; đo Linux x64 và ARM64 | P2 | `bench/` | Kết quả giống bản C và Rust | |
| T3.3 | Đếm bản sao và cấp phát theo dòng nguồn, dùng nội bộ | P2 | `crates/dg-opt/`, runtime | Số đếm khớp chương trình mẫu | |
| T3.4 | Đo bộ cấp phát thay thế so với của hệ thống. Chỉ đổi nếu nhanh hơn 10% trên bài ứng dụng | P2 | `crates/dg/src/toolchain.rs` | Sanitizer vẫn chạy được | T3.2 |
| T3.5 | Bỏ bản sao thừa, đưa giá trị không thoát lên ngăn xếp, theo kết quả T3.3 | P2 | `crates/dg-opt/` | T2.5, T2.6 và `owncheck` | T3.3, G2 |
| T3.6 | Đo PGO, LTO, SIMD trên từng bài; ghi lại cả kết quả không có lợi | P3 | `crates/dg-llvm/` | So trước, sau | T3.1 |
| T3.7 | Bỏ phép kiểm nhờ kết quả chứng minh. **Đóng băng** theo D-3 | P3 | | | D-3, G4 |
| T3.8 | Đo và giảm thời gian dịch, bộ nhớ của `dg` ở 10.000 và 100.000 dòng | P2 | `crates/dg-front/`, `crates/dg/` | Bài đo trong CI | |

- **Bảo mật:** không phép tối ưu nào được bỏ kiểm tra mà không qua T2.5.
- **Hiệu năng:** là chính phase này.
- **Nghiệm thu và xong:** cổng G3.

### Phase 4. Kiểm chứng

- **Mục tiêu:** chứng minh được cấu trúc dữ liệu và giao thức nhỏ, nối với ngữ nghĩa có viết ra.
- **Hiện trạng:** hợp đồng, bất biến vòng lặp, `@no_panic`, phản ví dụ chạy thật, theo từng hàm.
- **Khoảng cách:** G-14, và mắt xích giữa bộ mã hoá với IR.
- **Phụ thuộc:** T2.1, T2.2.

| Việc | Nội dung | P | File | Test | Chặn bởi |
|---|---|---|---|---|---|
| T4.1 | Bất biến của kiểu (`struct` có `invariant`), kiểm ở ranh giới hàm `pub`; có kiểm lúc chạy | P2 | `dg-parse`, `dg-front`, `dg-verify` | Bất biến sai có phản ví dụ | T4.5 |
| T4.2 | Chứng minh kết thúc bằng `decreases` cho vòng lặp và đệ quy | P2 | như trên | Vòng lặp vô hạn bị từ chối | |
| T4.3 | Biến ma chỉ dùng trong hợp đồng, không có trong mã máy | P2 | như trên | Mã máy không đổi khi bỏ chúng | T4.1 |
| T4.4 | Mô hình nội dung `dict`, rồi `str`, rồi list lồng nhau. Ba PR | P2 | `crates/dg-verify/src/` | `fuzz_verify.py` có thêm loại đó | T4.5 |
| T4.5 | Đối chiếu bộ mã hoá SMT với trình thông dịch IR thay cho bản Python | P1 | `scripts/fuzz_verify.py` | Lỗi cài cố ý bị bắt | T2.2 |
| T4.6 | Xuất câu hỏi SMT kèm mã băm; chạy lại bằng bộ giải thứ hai | P2 | `crates/dg/src/verify.rs` | Hai bộ giải lệch nhau thì báo | |
| T4.7 | Thông báo lỗi: chỉ ra vế nào của hợp đồng chưa đủ, gợi ý bất biến còn thiếu | P2 | `crates/dg-verify/src/` | Mẫu so nội dung | |
| T4.8 | Nghiên cứu bất biến đồng thời cho `Arc.update` và kênh; báo cáo, chưa làm | P3 | `docs/` | | T4.1 |
| T4.9 | Chứng minh tám module ở cổng G4 | P2 | `std/`, `tests/verify/` | Chạy trong CI | T4.1, T4.2, T4.4 |

- **Bảo mật:** "proven" sai là lời hứa sai, nên T4.5 xếp P1 và đi trước mọi mở rộng.
- **Hiệu năng:** biến ma và `decreases` không vào mã máy; bất biến kiểu có giá lúc chạy, phải đo và công bố.
- **Dependent type:** không làm. Xem lại chỉ khi T4.9 có module không diễn tả được bằng SMT.
- **Nghiệm thu và xong:** cổng G4.

### Phase 5. Runtime và lập trình hệ thống

- **Mục tiêu:** một dịch vụ chạy nhiều ngày, hỏng thì biết vì sao.
- **Hiện trạng:** mạng, TLS, tiến trình con, dừng êm đã có; thiếu quan sát, huỷ, file lớn.
- **Khoảng cách:** G-09, G-10.
- **Phụ thuộc:** T1.8 trước T5.1 vì huỷ task phải đóng được tài nguyên.

| Việc | Nội dung | P | File | Test | Chặn bởi |
|---|---|---|---|---|---|
| T5.1 | Huỷ task theo yêu cầu và hạn giờ cho cả cây task | P1 | `std/task.dg`, runtime | Hết hạn thì socket con đóng, không rò | T1.8 |
| T5.2 | Đọc ghi file từng phần, `fsync`, quyền; bản `async` chạy qua `task.blocking` | P1 | `std/fs.dg`, runtime | File 4 GB dưới 64 MB bộ nhớ | T1.8 |
| T5.3 | `std.log`: mức, trường dữ liệu, ra JSON | P1 | `std/log.dg` (mới) | Không chặn vòng lặp | |
| T5.4 | Backtrace có tên hàm ở bản release | P1 | `dg-llvm`, `dg-link`, runtime | Windows và Linux | |
| T5.5 | Số đo runtime: task sống, socket, bộ nhớ, độ trễ vòng lặp | P2 | runtime, `std/` | Khớp chương trình mẫu | T5.3 |
| T5.6 | Quyết định về atomic và `RwLock` từ nhu cầu của sản phẩm tham chiếu (không thuộc G5) | P3 | `DESIGN.md` | | T9.4 |
| T5.7 | Unix socket | P2 | `std/net.dg`, runtime | Linux, macOS | |
| T5.8 | Tiêm lỗi: cấp phát, đĩa, mạng | P1 | runtime, `tests/` | Mọi điểm hỏng cho `Err` hoặc panic rõ | |
| T5.9 | OCSP stapling, sau khi đo nhu cầu | P3 | `std/net.dg` | Chứng chỉ thu hồi bị từ chối | |

- **Bảo mật:** log không được in khoá hay token; số đo không mở cổng mạng mặc định.
- **Hiệu năng:** T5.4 không được làm chậm quá 1% khi không panic; T5.5 tắt được.
- **Nghiệm thu và xong:** cổng G5.

### Phase 6. Hệ sinh thái cho người lập trình

- **Mục tiêu:** làm việc hằng ngày không phải rời bộ công cụ.
- **Hiện trạng:** gói, khoá, registry, LSP, định dạng, tài liệu đã có.
- **Khoảng cách:** G-11, G-12.
- **Phụ thuộc:** G0.

| Việc | Nội dung | P | File | Test | Chặn bởi |
|---|---|---|---|---|---|
| T6.1 | Project nhiều gói (workspace) dùng chung `dg.lock` | P2 | `crates/dg/src/pkg.rs`, `cdeps.rs` | Hai gói phụ thuộc nhau | |
| T6.2 | Ký chỉ mục registry, `dg` kiểm trước khi đọc, chống phát lại bản cũ | P1 | `registry.rs`, repo registry | Sai chữ ký hoặc cũ hơn thì từ chối | D-4 |
| T6.3 | `dg yank` | P2 | `publish.rs` | Bản mới không chọn, bản đã khoá vẫn chạy | |
| T6.4 | Debug trong VS Code bằng bộ debug có sẵn, kèm hiển thị `str`, `list`, `Option` | P2 | `editors/vscode/` | Dừng, xem biến trên Windows và Linux | |
| T6.5 | Hướng dẫn và lệnh mở profiler của hệ điều hành với tên hàm Dungeon | P2 | `crates/dg/src/` | Tên hàm đúng trong báo cáo | T5.4 |
| T6.6 | `dg test`: chạy song song, chọn tên chính xác, độ phủ | P2 | `main.rs`, runtime | Kết quả giống chạy tuần tự | |
| T6.7 | LSP: gợi ý tham số, tìm symbol, phân tích lại từng phần | P2 | `crates/dg/src/lsp/` | Trả lời dưới 200 ms ở 10.000 dòng | T3.8 |
| T6.8 | Chính sách ổn định, edition, thời hạn vá | P1 | `docs/` | | D-6 |
| T6.9 | Tài liệu tham chiếu đầy đủ, mọi ví dụ được biên dịch | P1 | `docs/` | Script so với `docs/dungeon-ai-harness/spec/grammar.ebnf` | |
| T6.10 | Ký từng gói theo chủ sở hữu | P2 | `publish.rs`, `registry.rs` | Đổi khoá có cảnh báo | T6.2 |

- **Bảo mật:** T6.2 và T6.10 thu hẹp phần phải tin ở GitHub. Quyền của build script giữ mặc định từ chối.
- **Hiệu năng:** T6.7 dựa trên T3.8.
- **Nghiệm thu và xong:** phần gói, tài liệu, ổn định của G6.

### Phase 7. Nền tảng và phát hành

- **Mục tiêu:** ai cũng tự kiểm được file tải về đến từ mã nào.
- **Hiện trạng:** CI chạy test trên Windows, Linux, macOS, x64 và ARM64, thêm RISC-V qua QEMU. Chỉ phát hành windows-x64 và linux-x64. Bản Windows build và ký tại máy người bảo trì.
- **Khoảng cách:** G-15.
- **Phụ thuộc:** T0.1.

| Việc | Nội dung | P | File | Test | Chặn bởi |
|---|---|---|---|---|---|
| T7.1 | Build bản Windows trên CI, kèm provenance và SBOM; ký vẫn ngoại tuyến | P1 | `release-build.yml`, `npm/pack.sh` | Mã băm CI trùng bản ký | T7.4 |
| T7.2 | Bản macOS ARM64. Chờ người dùng quyết (D-7) | P3 | `npm/`, `release-build.yml` | Cài và chạy trên máy sạch | D-7 |
| T7.3 | Bản linux-arm64 | P2 | như trên | Như trên | |
| T7.4 | Build lại chính `dg` cho cùng mã băm | P1 | `release-build.yml` | Hai lượt trùng nhau | T0.1 |
| T7.5 | Kiểm nâng cấp, hạ cấp, mất mạng giữa chừng | P2 | `crates/dg/src/release.rs` | Hỏng giữa chừng vẫn còn bản cũ | |
| T7.6 | TLS trên wasm. Ưu tiên thấp nhất theo quyết định của người dùng | P3 | runtime | | |
| T7.8 | `dg run` không cần Zig trên windows-x64 và linux-x64: đóng kèm phần runtime đã dịch sẵn, chỉ tải Zig khi có `import c`, build chéo hoặc bản release | P2 | `crates/dg/src/toolchain.rs`, `crates/dg-cgen/` | Máy trống, không mạng: `dg run` chạy được | T0.6 |
| T7.7 | Ứng dụng wasm mẫu trong trình duyệt và tài liệu giới hạn | P2 | `examples/` | Ba trình duyệt | |

- **Kiến trúc phân phối:** `dg` là một file chạy độc lập. **[F]** `dg check` đã chạy được với thư mục home trống, không tải gì. `dg run` lần đầu vẫn tải Zig (57–100 MB) vì phần runtime C được dịch theo từng chương trình; T7.8 bỏ bước đó.
- **Bảo mật:** khoá ký không lên CI. T7.1 cho người ngoài so được bản ký với bản CI.
- **Hiệu năng:** không ảnh hưởng.
- **Nghiệm thu và xong:** phần phát hành của G6.

### Phase 8. Self-hosting

- **Mục tiêu:** dùng trình biên dịch làm phép thử lớn cho ngôn ngữ, theo mức, dừng được ở mức nào cũng có ích.
- **Hiện trạng:** 0%. Phân tích đánh đổi ở `ARCHITECTURE_TARGET.md` mục 7.
- **Khoảng cách:** G-18.
- **Phụ thuộc:** G3, T6.1.

| Việc | Nội dung | P | File | Test | Chặn bởi |
|---|---|---|---|---|---|
| T8.1 | `dg fmt` viết bằng Dungeon | P3 | repo hoặc thư mục riêng | Trùng từng byte với bản Rust | T6.1 |
| T8.2 | Lexer và parser | P3 | như trên | Cùng AST trên cả kho | T8.1 |
| T8.3 | Frontend | P3 | như trên | Cùng IR trên cả kho | T8.2, G2 |
| T8.4 | Vòng ba bước: bản 2 và bản 3 trùng từng byte, trên hai hệ điều hành | P3 | như trên | So mã băm | T8.3, T7.4 |

- **Bảo mật:** bản Rust vẫn là bản phát hành cho tới khi T8.4 xanh qua ít nhất ba bản. Giữ được đường dựng từ Rust để chống lỗi tự lây trong trình biên dịch.
- **Hiệu năng:** mỗi mức không chậm hơn 1,5 lần bản Rust, nếu không thì dừng và sửa ngôn ngữ trước.
- **Nghiệm thu và xong:** không thuộc G6.

### Phase 9. Dùng thật

- **Mục tiêu:** tám sản phẩm tham chiếu đạt tiêu chí vận hành.
- **Hiện trạng:** ba ví dụ dưới 700 dòng.
- **Khoảng cách:** G-16.
- **Phụ thuộc:** G3, G5, T7.1. Riêng T9.1 và T9.2 bắt đầu sau G1 để sớm lộ thiếu sót.

| Việc | Sản phẩm | P | Chặn bởi |
|---|---|---|---|
| T9.1 | Công cụ dòng lệnh | P2 | G1 |
| T9.2 | Tiện ích hệ thống | P2 | T5.2 |
| T9.3 | REST API | P1 | G5 |
| T9.4 | Máy chủ nhiều kết nối | P1 | G5 |
| T9.5 | Máy chủ game | P2 | G5 |
| T9.6 | Công cụ lập trình (trùng T8.1) | P3 | T8.1 |
| T9.7 | Ứng dụng native có cửa sổ | P2 | G1 |
| T9.8 | Ứng dụng WASM (trùng T7.7) | P2 | T7.7 |

- **File:** `examples/` hoặc repo riêng. **Test:** tiêu chí từng sản phẩm ở `ACCEPTANCE_CRITERIA.md` mục 3.
- **Bảo mật:** T9.3 và T9.4 qua rà soát bảo mật bên ngoài trước 1.0.
- **Hiệu năng:** số đo của chúng thành bài trong `bench/`.
- **Nghiệm thu và xong:** cổng G6.

## 4. Mốc phát hành

Số phiên bản gắn với cổng, không gắn với ngày.

| Bản | Điều kiện | Được phép nói |
|---|---|---|
| 0.2 | G0 | "CI đáng tin" |
| 0.3 | G1 | "An toàn bộ nhớ, phần phải tin được liệt kê" |
| 0.4 | G2 | "Có ngữ nghĩa chuẩn, kiểm lại phép bỏ kiểm tra" |
| 0.5 | G3, quyết định D-6 | "Hiệu năng gần Rust trên các bài đã công bố" |
| 0.6 | G5 | "Vận hành được" |
| 0.7 | G4 | "Kiểm chứng được, trong phạm vi ghi rõ" |
| 1.0 | G6 | "Dùng thật được" |

Mọi bản đều cần một lượt CI đầy đủ xanh trên đúng commit, như quy tắc đang có.

## 5. Nên hoãn hoặc bỏ

| Tính năng | Quyết định đề xuất | Lý do |
|---|---|---|
| Dependent type kiểu Rattle | Bỏ | Đổi bản chất ngôn ngữ; SMT chưa dùng hết khả năng |
| Bỏ phép kiểm nhờ SMT | Hoãn | Đưa bộ giải vào phần phải tin của an toàn bộ nhớ |
| Lifetime trong cú pháp | Bỏ | Trái F5 |
| Trait object | Hoãn | Chưa có ứng dụng cho thấy `enum` không đủ |
| Bộ cấp phát riêng | Hoãn tới T3.4 | Chưa có số đo |
| Task chuyển thread (work stealing) | Hoãn | Buộc mọi giá trị qua `await` phải `Send`, và mở lại cả lớp lỗi vừa tránh được |
| HTTP/3 | Hoãn | Bề mặt tấn công lớn, chưa ai cần |
| Bộ giao diện trong `std` | Bỏ khỏi `std` | Gói riêng |
| TLS trên wasm | Cuối cùng | Người dùng đã quyết |
| REPL | Hoãn | `dg run` đã đủ nhanh |
| Linker Mach-O riêng | Bỏ | Đã quyết giữ zig |

## 6. Một ví dụ vì sao Phase 0 và 2 đứng trước

Trong lúc viết tài liệu này, CI của PR #72 đỏ ở job ASan. Chương trình `return xs[i - 2] + xs[i]` với hai chỉ số đều sai báo chỉ số bên trái trên mọi backend, nhưng báo chỉ số bên phải khi mã C đi qua gcc, vì C không quy định tham số nào được tính trước. Người dùng không gặp lỗi này vì `dg` luôn dùng clang, và không có lỗi bộ nhớ. Nhưng nó cho thấy ba điều:

1. Thứ tự tính chưa được viết ra ở đâu, nên không ai kiểm (T2.1).
2. Bốn backend giống nhau vì dùng chung clang, không phải vì mã sinh ra đúng (T0.4, T2.2).
3. Script chỉ in "FAIL output" mà không in chỗ khác nhau, nên lần sửa đầu tiên đoán sai nguyên nhân.

## 7. Cách làm tuần tự với Codex hoặc Claude

Mỗi việc giao cho một phiên với đúng bốn thứ: mã việc, file được sửa, test phải hỏng trước, và lệnh nghiệm thu. Mẫu:

```text
Việc: T1.7 (docs/roadmap/MASTER_ROADMAP.md).
Đọc trước: CLAUDE.md, DESIGN.md mục liên quan, crates/dg-front/src/check.rs.
Chỉ sửa: crates/dg-front/src/check.rs, tests/fail/, scripts/.
Test phải hỏng trước: script đối chiếu bảng thao tác với tests/fail.
Xong khi: make verify trả 0, CI xanh, và đạt dòng tương ứng ở ACCEPTANCE_CRITERIA.md.
Không làm: tính năng mới, đổi cú pháp, đổi thông báo lỗi không liên quan.
```

Mười việc nên giao đầu tiên, theo thứ tự: T0.3, T0.1, T0.4, T1.1, T1.7, T0.6, T1.2, T1.3, T2.1, T1.6.

## 8. Rủi ro của chính roadmap

- **[H]** `owncheck` có thể báo sai nhiều ở vòng lặp và `async`. Cách xử lý: làm theo bốn mức, mỗi mức chỉ bật khi cả kho sạch.
- **[H]** Trình thông dịch tham chiếu có thể mắc cùng lỗi hiểu với backend, nếu cùng một người hay cùng một mô hình viết. Cách xử lý: viết từ đặc tả, không đọc mã backend, và cho người ngoài xem.
- **[H]** Không tìm được người rà soát bên ngoài. Khi đó G1 và G6 không đạt, không hạ tiêu chí.
- **[F]** Phần lớn mã, test và tài liệu này do công cụ AI viết. Các bộ kiểm độc lập (ASan, CBMC, so chéo, đột biến) vì thế quan trọng hơn số lượng test.
