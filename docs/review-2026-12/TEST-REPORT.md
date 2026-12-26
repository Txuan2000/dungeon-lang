# Báo cáo kiểm thử

Chỉ ghi những gì đã chạy thật. Theo quy tắc của dự án, `cargo test --workspace`, Linux, macOS, sanitizer và fuzz chạy trên CI GitHub, không chạy tại máy.

## Tại máy (Windows x64)

`make verify`, tức `scripts/verify_all.sh`:

| Kiểm tra | Kết quả |
|---|---|
| `cargo fmt --all --check` | Đạt |
| `cargo clippy --workspace --all-targets -- -D warnings` | Đạt |
| `tests/run_all.sh` (debug, release, JavaScript, WebAssembly, FFI, panic, lỗi biên dịch, `dg verify`) | Đạt |
| Terminal, driver, build chéo, cảnh báo C, parser, linker, tài liệu std, ví dụ | Đạt |
| AI Harness `--self-test`: 11 lời giải mẫu đạt, 11 lời giải sai bị loại | Đạt |
| `cargo audit` | Đạt |
| CBMC trên runtime C | Đạt |

Chạy riêng, vì `make verify` không gồm: `cargo test -p dg --test net_tls round_trip`, `--test cli` (hai ca JSON), `--bin dg extract`, `cargo test -p dg-verify --lib`: đạt.

## Test hồi quy có bắt được lỗi cũ không

| Test | Trên mã cũ | Trên mã mới |
|---|---|---|
| `c18_busy_reader` | Trượt trên 0.1.2 (debug và release) | Đạt, cả C và JavaScript |
| `c20_short_reads` | Trượt trên 0.1.2 với `max` 1, 2, 3 | Đạt |
| `net_tls round_trip` với `read(1)` | Trượt khi trả runtime cũ về | Đạt |
| `c19_float_ties` và 119 995 số ngẫu nhiên | 898 số lệch | 0 số lệch |
| `nothing_to_check.json` | `verified: true`, exit 0 | `verified: false`, exit 1 |
| `module_proven` | Lỗi nội bộ trên 0.1.2 | Đạt |
| `c21_html`, 8 mẫu tấn công | Chưa có API | Đạt; đọc lại bằng `html.parser` của Python: đúng một thẻ, không thuộc tính lạ |
| Trang dựng bằng `std.html` với 7 đoạn mã và 7 địa chỉ độc, mở trong Chrome và Edge (chạy tay) | Trang đối chứng: mã độc chạy | 0 lần chạy, chữ nguyên vẹn |

## Lỗi do chính đợt này gây ra, đã bắt được

Bản sửa F-06 đầu tiên cho task nhường lượt **sau** khi ghi xong, làm đảo thứ tự in ở `b83_ws_client` trên JavaScript (1 lần trong 2 lượt kiểm nhanh). Đã đổi thành nhường **trước** khi ghi.
Thử với lượt nhường ngẫu nhiên, 60 lần mỗi cách: nhường sau sai 38 lần, nhường trước sai 0 lần.

## Trên CI GitHub

Chưa chạy cho nhánh này. Kết quả sẽ nằm ở PR; gộp chỉ khi CI xanh.

- `cargo test` trên Linux, Windows, macOS.
- ASan, UBSan, LSan, TSan với phần mới: mọi `tests/panic` và `tests/ffi/01` tới `05`.
- Fuzz, QEMU, build tái lập.

## Chưa kiểm

- Chưa đo model AI nào bằng bộ chấm mới, nên chưa có số pass@1 hay chi phí token.
- Trần 1 GiB khi tải và phép kiểm IR sau tối ưu chưa có test tự động. Cả hai đã được thử tay bằng một lỗi cài tạm và đều chặn đúng.
