# Kiểm toán runtime C (`crates/dng-cgen/runtime/dng_rt.h`)

Phạm vi: `dng_rt.h` (2843 dòng) và các hàm C do `crates/dng-cgen/src/lib.rs` sinh ra (list, dict). Máy: Windows,
zig 0.17.1 ghim (`x86_64-windows-gnu`), WinLibs gcc 16.1. Ngày 2026-12-07.

## 1. Phương pháp

1. Đọc toàn bộ `dng_rt.h`, tập trung: kích thước cấp phát trước `malloc`, độ dài `memcpy`/`memmove`, chỉ số, UTF-8,
   tăng trưởng list/dict/channel, async/huỷ, `std.net`, `std.process`, đường dẫn Windows (wide char), ép kiểu số nguyên,
   `dng_alloc` khi hết bộ nhớ, biến toàn cục đa luồng.
2. Dò sanitizer khả dụng trên Windows (mục 2) và chạy `scripts/check_sanitize.sh` trên mọi chương trình
   `tests/run`, `tests/panic`, `tests/stdin`.
3. Mỗi lỗi thật có một test trong `tests/audit/` (không nằm trong `run_all.sh`; chạy bằng `dng run tests/audit/X.dng`
   và so với `X.out`). Chỉ sửa lỗi cục bộ, an toàn tuyệt đối.

## 2. Sanitizer trên Windows

| Công cụ | `-fsanitize=address` | `-fsanitize=undefined` |
|---|---|---|
| zig 0.17.1 `cc -target x86_64-windows-gnu` | KHÔNG: link lỗi `__asan_version_mismatch_check_v8`, `__asan_shadow_memory_dynamic_address` (zig không kèm runtime ASan cho target này) | CÓ, kèm chẩn đoán: `-fsanitize=undefined -fno-sanitize-trap=undefined` dùng ubsan runtime của zig (in `panic: signed integer overflow: ... cannot be represented in type 'int'` + stack, exit 3). Mặc định `dng build` dùng `-fno-sanitize=undefined`. |
| WinLibs gcc 16.1 (mingw-w64) | KHÔNG: `cannot find -lasan` | KHÔNG: `cannot find -lubsan` |
| clang | không có trên máy | - |

Kết luận: trên Windows chỉ có UBSan (zig). ASan/LSan/TSan không dùng được; rò rỉ và double free được phủ bởi
`DNG_ALLOC_CHECK` (bộ đếm cấp phát, exit 102 nếu còn sống lúc thoát), được bật cho mọi chương trình trong script.

`scripts/check_sanitize.sh <dng> [lọc]`: với mỗi chương trình, `dng emit-c` -> thêm `#define DNG_ALLOC_CHECK 1` ->
`zig cc -std=c11 -fno-strict-aliasing -g -O0 -fsanitize=undefined -fno-sanitize-trap=undefined` -> chạy; so stdout với
`.out` (run, stdin), hoặc mã 101 + thông điệp (panic). Chỉ xoá thư mục `mktemp` của chính nó (cùng cơ chế chặn như
`check_reproducible.sh`). Khác với job CI Linux: không `-fwrapv` (như CI), không ASan.

Kết quả (build `dng` debug từ 8616432, UBSan có chẩn đoán + `DNG_ALLOC_CHECK`): 141 chương trình
(110 `tests/run`, 31 `tests/panic` + `tests/stdin`) đạt 141/141; không có báo cáo UBSan, không rò rỉ/double free. Lần chạy
đầu có 2 FAIL (`std_process*`) do lỗi của script (zig không thêm `.exe` nên `os.exe_path()` không tự spawn được; đã sửa
đặt tên `prog.exe`), không phải lỗi runtime. Sau các sửa A1-A3, `tests/audit/*` (3 chương trình) cũng đạt. Độ phủ: UB số
học/dịch bit/con trỏ null/căn lề trong C sinh ra và runtime; KHÔNG phủ đọc/ghi tràn heap, use-after-free, rò rỉ ngoài
bộ đếm, race (cần ASan/TSan trên Linux). Thời gian: khoảng 25 phút nối tiếp (zig biên dịch ~5 s mỗi chương trình).

## 3. Phát hiện

| # | Mức | Vị trí | Mô tả | Trạng thái |
|---|---|---|---|---|
| A1 | Cao (đọc tràn heap) | `dng_ptr_to_str` | `ptr[u8].to_str()` sao chép byte C vào `str` không kiểm UTF-8. Chuỗi cụt `E2 82` làm `dng_utf8_decode` (adv=3) đọc `p[2]` ngoài `str`; `chars()`, `at`, `trim`, `fmt` đều dựa vào bất biến "mọi str hợp lệ". Test: `tests/audit/ptr_to_str_invalid_utf8.dng` | Đã sửa: dùng `dng_array_to_str` (byte hỏng -> U+FFFD) |
| A2 | Thấp (logic, tràn số) | `dng_task_sleep` | `dng_loop_now + ms` tràn int64: `task.sleep_ms(INT64_MAX)` trở thành mốc trong quá khứ và trả về ngay (UB nếu không `-fwrapv`). Test: `sleep_ms_overflow.dng` | Đã sửa: `dng_deadline` bão hoà ở INT64_MAX |
| A3 | Thấp (logic, tràn số) | `dng_proc_run` (Windows + POSIX) | `now + timeout_ms` tràn: `run_timeout(.., INT64_MAX)` báo TimedOut ngay. Windows: `(unsigned long)left` cắt 32 bit khiến timeout > 49,7 ngày hết hạn sớm. Test: `process_timeout_overflow.dng` | Đã sửa: `dng_deadline` + kẹp `0xFFFFFFFE` |
| A4 | Thấp (nội bộ) | `dng_net_write` | `off` không kiểm: `off < 0` đưa con trỏ trước bộ đệm cho `send`, `off > len` cho độ dài âm. Chỉ `std/net.dng` gọi và luôn truyền `0 <= off < len`, nhưng `net.write_raw` là `@extern` mà người dùng gọi được. Không có test phân biệt được nếu không có socket thật (chưa WSAStartup thì mọi lỗi đều là kind 5) | Đã sửa: (a) `net.write_raw` và mọi shim `*_raw` chỉ gọi được từ std (lỗi biên dịch, test `tests/fail/std_extern_*`); (b) `dng_net_write`, `dng_tls_write` và `x_dng_net_write` (JS) trả lỗi kind 5 khi `off < 0 || off > len`. Không có test chạy cho (b): không còn đường gọi từ Dungeon |
| A5 | Thấp (đúng đắn) | `dng_net_read` | Chuỗi UTF-8 bị cắt ngang giữa hai segment TCP: nếu dữ liệu đang có chỉ gồm phần cụt (1-3 byte) thì bị tiêu thụ và thành U+FFFD thay vì chờ phần còn lại ("all-incomplete data is consumed"). Không phải lỗi bộ nhớ | Mở (cần thiết kế: đệm phần dư trong socket wrapper) |
| A6 | Trung bình (thread-safety) | `dng_task_wake`, `dng_cur_task`, `dng_rq_*`, `dng_timers`, `dng_waiters` | Bộ thực thi async là biến toàn cục không bảo vệ; `dng_chan_send` gọi `dng_task_wake(waiter)` từ bất kỳ luồng nào, và một lambda chạy trên thread gọi được `async fn` (eager spawn, timer từ thread). Test: `run/a57_thread_await_*`, `fail/a57_thread_*`, `panic/a57_await_*`, `crates/dng/tests/async_threads.rs` | Đã sửa: chỉ thread của `main` đụng trạng thái executor. Thread gửi/hủy Sender của kênh có task đang đợi (`await rx.recv()`, mới) chỉ đẩy task vào danh sách đánh thức từ xa có mutex (`dng_wake`); executor chuyển nó vào hàng đợi sẵn sàng ở đầu `dng_run_ready` (trước mọi kiểm tra bế tắc). Lambda gọi `async fn`/`task.sleep_ms` bị từ chối lúc biên dịch (chỉ thân `async fn` và lambda `task.group`); đường vòng qua hàm thường (`return f(..)`) bị chặn lúc chạy bằng `dng_exec_only`. Còn lại: TSan trên Linux |
| A7 | Thấp (DoS) | `dng_dremove_*` (lib.rs) | Xoá khoá dựng lại toàn bộ chỉ mục: O(n) mỗi lần, O(n^2) khi xoá hàng loạt | Đã sửa 24/12/2026 (trung bình O(1)) |
| A8 | Thấp (DoS) | `dng_hash_str/int` | Hash seed cố định, HashDoS với khoá đối kháng | Đã sửa 24/12/2026 (khóa ngẫu nhiên theo tiến trình; `str` dùng SipHash-1-3) |
| A9 | Thông tin | `dng_proc_run` | `args` phải kết thúc mỗi tham số bằng NUL (`while (args.ptr[j]) j++` / `strlen`); hợp đồng nội bộ do `std/process.dng` đảm bảo, `run_raw` là `@extern` nên gọi tay với `args` thiếu NUL sẽ đọc tràn | Đã sửa: như A4; `dng_proc_run` (Windows + POSIX) và `x_dng_proc_run` trả lỗi kind 4 khi `args` không rỗng mà không kết thúc bằng NUL |
| A10 | Thông tin | `dng_grow`, `dng_sb_reserve`, `dng_str_concat` | `*cap * 2`, `sb->len + extra`, `a.len + b.len` có thể tràn int64 chỉ khi độ dài > 2^62; không với tới được (bộ nhớ). Có `-fwrapv` nên không UB trong build thật; dưới UBSan không `-fwrapv` sẽ báo | Không phải lỗi (không với tới) |
| A11 | Thông tin | `dng_panic_at`, `dng_bt_fmt`, `dng_bt_cat` | Cắt thông điệp 1 byte sau cùng khi `k == sizeof msg` đọc `msg[k]` (nằm trong `len`); `dng_bt_cat` giữ `n < cap`; `snprintf` tạm 64 byte đủ | Không phải lỗi |

Đã rà và không thấy lỗi: `dng_utf8_valid` (biên `i + k >= n` đúng), `dng_proc_text` (U+FFFD theo "maximal subpart"),
`dng_str_parse_int` (kiểm tràn trước khi nhân), `dng_f2i_*` (NaN bị từ chối), phép dịch bit, `dng_dfind/dslot` (chỉ mục
dict 32 bit, chặn `len >= UINT32_MAX`), tăng trưởng ring buffer của channel (`dng_realloc_n` kiểm tràn), `dng_proc_quote`
(tối đa `2n+2`, đã dự phòng `need = 2n+4`), `dng_net_resolve` (host+port vừa `len+1`), `dng_os_args` (Windows, bộ đệm
`wcslen+1`), `dng_alloc` (hết bộ nhớ -> `dng_panic_oom`, mọi `realloc` thô của trạng thái toàn tiến trình đều kiểm NULL).

## 4. Còn lại cho Linux

- ASan + UBSan bằng gcc/clang (job CI `sanitize` đã có cho `tests/run`; mở rộng sang `tests/panic`, `tests/stdin` và
  `tests/audit`), LSan thật thay cho `DNG_ALLOC_CHECK`.
- TSan cho `std.thread` (channel, scope, `dng_chan_*`) và cho A6 (async + thread trộn lẫn: `run/a57_thread_await_*`, `async_threads.rs`).
- Fuzz: `dng_utf8_valid`, `dng_proc_text`, `dng_str_parse_int/float`, `dng_array_to_str`/`dng_ptr_to_str`, trình phân tích
  `dng_os_args` (Windows) và `dng_net_resolve` bằng libFuzzer (harness C nhỏ include `dng_rt.h`).
- Chạy cùng bộ test với `-fsanitize=undefined` mà KHÔNG có `-fwrapv` để lộ A10.
