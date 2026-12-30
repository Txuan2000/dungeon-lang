# Mốc 3 (FFI C): ma trận kiểm thử

Mỗi yêu cầu của giai đoạn 3 (F6, F7, S7, S8, mốc game raylib) và test chứng minh nó. Cập nhật 29/12/2026.
Chạy: `bash tests/run_all.sh target/debug/dg tests/ffi`, `... c3_`, `cargo test -p dg --test c_deps_cases --test milestones`
(`DG_TEST_GUI=1` để chạy game).

## F6 — `import c "x.h"`

| Trường hợp | Test |
|---|---|
| Hàm số nguyên/thực của libc (`abs`, `qsort`) | `tests/run/43_c_stdlib` |
| Độ rộng số: `u8`, `i16`, `u32` (tràn vòng), `i64`, `u64`, `f32`, `f64`, `bool`, `char` | `tests/ffi/04_cases` (`widths`) |
| Chuỗi vào (`const char*`) và ra (`to_str`) | `tests/run/44_c_string`, `04_cases` (`strings`) |
| Con trỏ: đọc/ghi/`offset`, `null_ptr`, `is_null` | `tests/run/45_c_pointer_list`, `46_c_null_pointer`, `04_cases` (`pointers`) |
| Tham số ra (`int*`), mảng vào/ra, hàm trả con trỏ hoặc `NULL` | `04_cases` (`pointers`) |
| Struct theo giá trị (vào, ra, lồng nhau), `inout` struct | `tests/ffi/02_vec_struct`, `04_cases` (`structs`) |
| Mảng cố định trong struct, union, hàm varargs | `tests/ffi/03_c_more` |
| Handle mờ: `new` / dùng / `free` | `04_cases` (`handle`) |
| Callback hàm thường; callback có `qsort` | `tests/run/55_c_qsort_callback`, `04_cases` (`callbacks`) |
| Con trỏ hàm C làm giá trị `cfn(..)`: field struct, kết quả hàm, `null_cfn()`, so sánh `==`, dựng từ tên hàm, gán lại field, đưa cho callback, gọi trong `unsafe:`; chạy giống nhau trên C, Cranelift, LLVM release | `04_cases` (`function_pointers`), `tests/run/97_cfn_values`, `a73_cfn_compare`, `dg-cbind::function_pointer_fields_and_results`, `dg-parse::cfn_types` |
| `cfn`: gọi ngoài `unsafe:`, gán lambda, sai chữ ký, `<`, `null_cfn()` sai kiểu hoặc không rõ kiểu đều bị từ chối | `tests/fail/c3_cfn_*`, `c3_null_cfn_*` |
| Hằng macro: số nguyên, âm, thực, chuỗi, ký tự | `04_cases` (`constants`) |
| Macro là biểu thức hằng (`\|`, `&`, `^`, `~`, `<<`, `>>`, `+ - * / %`, so sánh, `&&`, `\|\|`, `!`, `?:`, ngoặc, ép kiểu, macro khác) trên số nguyên và số thực, kiểu kết quả theo luật chuyển kiểu của C; tràn, ép làm đổi giá trị, chia cho 0 thì bỏ qua, không panic | `dg-cbind::macro_expressions`, `macros_with_floats_comparisons_and_choices`, `small_snapshot`, `04_cases` |
| Hàm `static inline` trong header (gọi vào bản inline của header) | `small_snapshot`, `04_cases` (`dep_settings`) |
| Enum `typedef` và có thẻ, giá trị tường minh (hằng là `i32`, tham số là `u32`: dùng `.to_u32()`) | `04_cases` (`enums`) |
| Header của project (không qua `[c-deps]`) | `tests/fail/34_union_read_outside_unsafe` (cextra.h), `crates/dg/tests/lsp_c.rs` |
| Header thiếu: lỗi nói rõ tên header | `c_deps_cases::a_missing_header_is_an_error` |

| Biến toàn cục (`extern int x`, `const`, mảng một và nhiều chiều, mảng không ghi độ dài, chuỗi, struct, `_Thread_local`): hàm `x() -> ptr[T]`, đọc ghi trong `unsafe:` | `tests/ffi/09_c_gaps`, `tests/fail/c3_global_*`, `dg-cbind::a_global_is_bound_only_when_it_is_known_not_to_be_volatile` |
| Mảng nhiều chiều và con trỏ `volatile` làm tham số; hàm trả con trỏ tới mảng | `09_c_gaps`, `dg-cbind::arrays_and_volatile_in_parameters_become_plain_pointers` |
| Struct packed và struct có bitfield: giữ, truyền, trả cả struct | `tests/ffi/10_c_whole_structs` |
| Bitfield, field packed/`_Alignas`, thành viên của struct ẩn danh, field trùng từ khóa: `T_get_f(s)`, `T_set_f(s, v)`, `T_zero()`; `s` là giá trị hoặc `ptr[T]` | `tests/ffi/11_c_accessors`, `12_c_registers` (backend gốc), `dg-cbind::members_zig_hides_are_read_and_written_through_functions` |
| Biến và field `volatile`: `x_get()`, `x_set(v)`, mảng có chỉ số | `11_c_accessors`, `12_c_registers`, `tests/fail/c3_volatile_*` |
| Struct/union không tên của một field: tự đặt tên `Event_data`, đọc `e.data.key` | `11_c_accessors`, `dg-cbind::small_snapshot` |
| Struct có field `const` hoặc căn lề trên 16 byte: đọc ghi field qua `ptr[T]` | `11_c_accessors`, `tests/fail/c3_const_member_*`, `dg-cbind::a_struct_c_refuses_to_assign_or_over_aligned_is_read_through_a_pointer` |
| Ghi giá trị không vừa bitfield, chỉ số ngoài mảng: panic | `tests/panic/c3_bitfield_*`, `c3_packed_array_index`, `c3_volatile_array_index` |
| Hàm C nhận `T*` nhận cả `ptr[T]` | `12_c_registers`, `tests/fail/c3_pointer_to_another_struct` |
| Macro mà chỉ C tính được (`0u - 1u`, `sizeof`, dịch phải số âm, tràn không dấu): hỏi trình dịch C lấy đúng giá trị và kiểu | `09_c_gaps`, `dg-cbind::macro_values_that_only_c_can_compute_come_from_the_answers` |
| Hàm C có tên trùng từ khóa Dungeon: thêm `_` | `09_c_gaps`, `dg-cbind::small_snapshot` |
| Mỗi khai báo không dùng được: lỗi tại chỗ dùng nói nguyên nhân và cách làm | `tests/fail/c3_*` (38 ca), `dg-cbind::every_dropped_name_says_what_to_do_instead`, `lsp_c.rs` |
| `build`, `check`, `verify` ghi chú khi header của project có khai báo như vậy; thiếu mã C lúc link; file nằm ngoài `src/` của project | `c_deps_cases::unusable_c_names_are_announced_by_build_check_and_verify`, `a_function_without_c_code_names_the_function_and_the_fix`, `a_file_outside_src_does_not_read_the_project` |

**Không nhập từ header, có báo nguyên nhân và cách làm:**

| Khai báo C | Vì sao |
|---|---|
| `long double`, `__int128`, `_Complex`, vector SIMD | Dungeon không có kiểu cùng độ rộng; đổi ngầm sẽ mất chính xác |
| `va_list`, callback có `...` | Cấu tạo khác nhau theo nền tảng, chỉ C tạo và đọc được |
| Kết quả hàm và con trỏ `volatile`, mảng `volatile` không ghi độ dài; mọi `_Atomic` | `ptr` của Dungeon đọc ghi thường: mất nghĩa volatile, hoặc thành data race |
| Macro hàm, macro là câu lệnh | Tham số và kết quả không có kiểu |
| Biến `static` trong header, hàm `inline` không `static` | Mỗi file C một bản, hoặc không có ký hiệu để gọi |
| Mảng con trỏ hàm, mảng cuối struct không độ dài, mảng của struct không tên có bitfield | Không có kiểu phần tử tương ứng hoặc không kiểm biên được |
| Struct cần căn lề trên 16 byte hoặc có field `const`, theo giá trị | Bộ nhớ của Dungeon chỉ bảo đảm 16 byte; C không cho gán struct có field `const`. Dùng qua `ptr[...]` |
| Header C++ | Lớp, template, ngoại lệ không gọi được ổn định; bọc bằng `extern "C"` (`tests/ffi/05_cpp`) |

## F7 — `[c-deps]`

| Trường hợp | Test |
|---|---|
| `path`, nhiều file nguồn, `include`, `defines` | `tests/ffi/03_c_more`, `04_cases` (`dep_settings`) |
| Bảng theo hệ điều hành (`[c-deps.x.windows/linux/macos]`) | `c_deps_cases::per_os_tables_pick_the_host_values`, `cdeps.rs::manifest_os_merge` |
| Đổi mã C thì object được biên dịch lại; lần chạy sau dùng cache | `c_deps_cases::changing_the_c_source_rebuilds_the_object` |
| Lỗi biên dịch C được báo, không nuốt | `c_deps_cases::a_c_compile_error_is_reported_not_swallowed` |
| Thiếu file nguồn | `c_deps_cases::a_missing_source_file_is_an_error` |
| Cross-compile: ELF arm64 / riscv64 / x64, PE x64 đúng loại máy | `c_deps_cases::cross_targets_get_the_right_machine_code` |
| `url` + `sha256`: dùng cây đã niêm phong trong cache, ghi `dg.lock` | `c_deps_cases::url_dep_is_served_from_the_sealed_cache` |
| Băm lạ thì không dựng từ nguồn khác | `c_deps_cases::url_dep_with_an_unknown_hash_is_not_built_from_anything_else` |
| Băm của `path` phủ mọi file; `dg.lock` đọc/ghi; TOFU | `cdeps.rs::path_dep_hash_covers_every_file`, `lock_roundtrip_and_expected`, `lock_sections_coexist` |
| `git` (URL tag của GitHub/GitLab/Codeberg/sr.ht), bản kê sai | `cdeps.rs::git_hosts`, `git_source`, `manifest_rejects` |
| Script build, quyền, giới hạn | `crates/dg/tests/script.rs`, `script_run.rs`, `s11_limits.rs` |
| `[host-deps]` (X11/GL trên Linux) | `cdeps.rs::host_deps_*`, game raylib trên Linux |

| Đường tải thật: băm sai thì dừng trước khi giải nén và không để lại gì; băm đúng thì giải nén một lần, lần sau lấy từ cache không gọi mạng; `https_only` từ chối URL http | `toolchain.rs::fetch_archive_checks_the_hash_before_extracting` (máy chủ HTTP cục bộ, `https_only = false` chỉ trong test) |

**Chưa kiểm tự động:** TLS của lần tải (chứng chỉ máy chủ) và tải từ GitHub/sqlite.org thật; kiểm bằng tay với `dg add sqlite` và raylib.

## S7, S8 — an toàn

| Trường hợp | Test |
|---|---|
| Gọi hàm C ngoài `unsafe:` | `tests/fail/23_c_call_outside_unsafe` |
| `unsafe:` trong hàm không có `@safe` | `tests/fail/25_unsafe_fn_without_safe` |
| `read` / `write` / `offset` / `cast` / `as_ptr` / `to_str` ngoài `unsafe:` | `tests/fail/24_…`, `c3_ptr_write_…`, `c3_ptr_offset_…`, `c3_ptr_cast_…`, `c3_as_ptr_…`, `c3_c_str_read_…` |
| Đọc field union ngoài `unsafe:` | `tests/fail/34_union_read_outside_unsafe` |
| `ptr` không qua được `Send` | `tests/fail/31_send_ptr` |
| Hàm `@safe` bọc `unsafe:` gọi được từ code thường | mọi dự án `tests/ffi/*` và `tests/run/4*_c_*` |

## Mốc — game raylib (`examples/raylib_game`)

Build và chạy thật trên windows-x64 và linux-x64-gnu (`crates/dg/tests/milestones.rs`, chạy cần `DG_TEST_GUI=1`). Kịch bản phím
`DG_DEMO_KEYS` (L R U D `.` và `r`) kiểm 15 trường hợp (mô hình luật chơi để tính kết quả mong đợi: `tests/support/raylib_game_model.py`): bốn bức tường, đứng yên, ăn xu, bị quái đánh, thua (hp = 0), phím sau khi
thua bị bỏ qua, `R` chơi lại, thắng (đủ 4 xu), phím sau khi thắng bị bỏ qua, `R` sau khi thắng, `R` khi đang chơi không có tác dụng.
CI chạy kịch bản này trên Linux ở mỗi PR (màn hình ảo). macOS: CI build với SDK Cocoa, chưa chạy thật.
