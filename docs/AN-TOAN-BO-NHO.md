# An toàn bộ nhớ: Dungeon so với Rust

Báo cáo cho người đã biết Rust. Phạm vi: các lớp lỗi mà borrow checker và hệ kiểu của Rust chặn, Dungeon
chặn (hoặc làm cho không thể xảy ra) bằng cách nào, và chỗ nào còn hở. Mọi khẳng định bên dưới có một
chương trình trong `tests/`; các chỗ hở nằm trong `tests/msafety/known_holes/` (không chạy bởi `run_all.sh`).

Luật đầy đủ, có số hiệu và test của từng luật: [`spec/OWNERSHIP.md`](spec/OWNERSHIP.md).

## 1. Mô hình trong một trang

- **Giá trị, không phải tham chiếu (mutable value semantics, như Hylo/Swift).** Gán, đưa vào list/field, bắt
  vào closure, gửi qua channel, truyền cho `async fn` đều cho một **bản sao độc lập về ngữ nghĩa**. Không có
  `&T`/`&mut T` lưu được, không có lifetime trong cú pháp. Bản sao thật sự (clone sâu, refcount của `str`, COW
  nội bộ) là việc của runtime; người dùng chỉ thấy giá trị.
- **Mượn chỉ tồn tại ở biên hàm.** Tham số mặc định = mượn đọc; `inout` = mượn sửa (cần place gốc `var`);
  `owned` = nhận quyền sở hữu (biến cục bộ nguyên vẹn bị **move**, dùng lại là lỗi biên dịch). Mượn không
  lưu vào biến, field hay list được, ngoại trừ hai cửa hẹp: biến binding của `for`/`match` (mượn vào place
  được duyệt) và kết quả `-> ref T`.
- **Hai quy tắc kiểm tra tĩnh thay cho borrow checker** (`crates/dg-front/src/check.rs`):
  *độc quyền (S1)* trong một lời gọi, và *đóng băng* gốc R khi có binding mượn vào R còn sống (thân `for x in R`,
  nhánh `match R`, biến giữ kết quả `-> ref` của R). Đóng băng = không gán/`inout`/gọi method `inout self` lên R.
  Phân tích theo khối, không có lifetime suy diễn, nên **bảo thủ nhưng đơn giản**.
- **Move** theo luồng điều khiển: nhánh, vòng lặp, `owned self`, `tx.send(v)`. Không có biến chưa khởi tạo
  (`let x` bắt buộc có `= giá trị`). `ref struct` (view có refcount) không làm field/phần tử list/đối số generic.
- **Thread/async**: `thread.scope` (không có `spawn` tách rời), `Send`/`Sync` ngầm (không thỏa nếu chứa
  `ptr[T]`, `ref struct`, `thread.Scope`, `JoinHandle`, `fn` mượn), biến bắt chỉ đọc, `JoinHandle`/`Scope` không
  thoát khỏi scope, tham số `async fn` nhận theo giá trị; mỗi executor (`main`, hoặc thread của `task.on_threads`) chỉ chạy trên thread của nó: thread gửi vào kênh mà task `await rx.recv()` thì chỉ xếp vào danh sách đánh thức có mutex, socket dùng ở thread không sở hữu nó là panic, còn `async fn`/`task.sleep_ms` trong lambda bị từ chối (DESIGN.md "async/await", "Thread và async").
- **Ranh giới tin cậy**: `ptr[T]` chỉ đọc/ghi trong `unsafe:`; hàm C gọi qua `@safe` hoặc trong `unsafe:`;
  số học có kiểm tra tràn, mọi truy cập list/str có kiểm tra biên (panic, exit 101, có backtrace).

## 2. Bảng đối chiếu

Cột "Dungeon": **R** = bị từ chối khi biên dịch, **C** = bất khả thi do cấu trúc (thành bản sao), **P** =
panic lúc chạy, **H** = hở (xem mục 4). Tên file tính từ thư mục `tests/`.

| Lớp lỗi | Rust | Dungeon | Cơ chế | Test |
|---|---|---|---|---|
| Dùng sau move (cơ bản) | E0382 | R | luồng move | `fail/01_use_after_move` |
| Move có điều kiện | E0382 | R | move hợp nhất theo nhánh | `fail/ms_move_conditional` |
| Move trong vòng lặp | E0382 | R | biến ngoài vòng bị move | `fail/ms_move_in_loop` |
| `owned self` rồi dùng lại | E0382 | R | như trên | `fail/ms_move_owned_self` |
| Dùng sau khi gửi qua channel | E0382 | R | `send(owned)` | `fail/ms_move_after_send` |
| Trả tham chiếu tới biến cục bộ | E0106/E0515 | R | `-> ref` phải gắn với đúng một tham số mượn | `fail/ms_return_ref_to_local` |
| Tham chiếu sống lâu hơn chủ (giữ `-> ref` rồi sửa chủ) | E0502/E0505 | R | đóng băng gốc | `fail/38_ref_result_freezes_argument`, `fail/ms_hold_ref_then_push`, `fail/ms_ref_then_reassign_owner`, `fail/ms_ref_method_then_mutate_field`, `fail/ms_ref_of_inout_param_then_push` |
| Lưu ref vào struct sống lâu hơn | E0597 | R | `ref struct` không là field/phần tử/generic | `fail/08_ref_struct_in_list`, `fail/ms_refstruct_in_struct` |
| Mượn bị buộc phải sống lâu qua giá trị | lifetime | C | không có mượn lưu được; closure/struct/list nhận bản sao | `run/ms_value_copies` |
| Vô hiệu iterator: `push` khi duyệt | E0502 | R | đóng băng thân `for` | `fail/09_push_while_iterating` |
| Vô hiệu iterator: `remove`/`clear`/gán phần tử/dict | E0502 | R | như trên | `fail/ms_iter_remove`, `ms_iter_clear`, `ms_iter_assign_element`, `ms_iter_dict_remove` |
| Duyệt bản sao rồi sửa gốc; `d.keys()` rồi `remove` | (cần clone) | C | giá trị / `keys()` là list mới | `run/ms_value_copies` |
| Hai `inout` cùng giá trị | E0499 | R | S1 | `fail/ms_two_inout_same` |
| `inout` + đọc cùng giá trị | E0502 | R | S1 | `fail/ms_inout_and_read_same` |
| `swap(a, a)`, `swap(p.a, p.a)` | E0499 | R | S1 (gốc `p` trùng) | `fail/ms_swap_same_var`, `fail/ms_swap_same_field` |
| `xs.extend(xs)` | E0502 | R | S1 (receiver `inout` + đối số) | `fail/ms_extend_self` |
| `xs.push(xs[0])` | E0502 | C | đối số `owned` được sao chép trước khi gọi | `run/ms_value_copies` |
| `-> ref` làm đối số cạnh `inout` cùng gốc | E0502 | R | S1 coi kết quả `-> ref` (lồng nhau, dạng method) là mượn gốc của đối số nguồn; `let` cũng đóng băng gốc | `fail/ms_ref_call_arg_next_to_inout`, `ms_ref_call_arg_inout_self`, `ms_ref_call_nested_arg_next_to_inout`, `ms_ref_method_arg_next_to_inout`, `ms_ref_call_let_nested_then_push`; `run/ms_ref_call_arg_distinct_roots` |
| Double free | (không thể ở safe Rust) | C | sở hữu duy nhất + move; bản sao không chia sẻ cấu trúc nào quan sát được | `run/ms_value_copies`, `run/26_value_semantics` |
| Đọc biến chưa khởi tạo | E0381 | R | `let x` bắt buộc `=`; tên chưa khai báo là lỗi | `fail/ms_uninitialised_let`, `fail/ms_use_before_decl` |
| Chỉ số ngoài biên | panic | P | kiểm biên mọi list/str/slice | `panic/02_index_out_of_range`, `09_slice_oob`, `ms_remove_out_of_range`, `ms_insert_out_of_range`, `ms_negative_index`, `ms_store_out_of_range`, `ms_nested_store_out_of_range`, `ms_slice_reversed`, `ms_str_slice_inside_char` |
| Đọc con trỏ null | (unsafe) | P | `ptr.read()` trong `unsafe:` kiểm null | `panic/08_null_read` |
| Tràn số | panic (debug) | P | kiểm tràn luôn bật (trừ `@unchecked`, chỉ cho số học) | `panic/01_integer_overflow` |
| Race: chia sẻ kiểu không `Send` | E0277 | R | `Send`/`Sync` ngầm | `fail/31_send_ptr`, `fail/50_spawn_nonsend_closure`, `fail/l2b_send_*`, `fail/ms_channel_of_scope`, `fail/ms_channel_of_ref_struct` |
| Race: thread sửa biến bắt | E0596/E0373 | R | biến bắt chỉ đọc | `fail/53_mutate_capture_stored`, `fail/ms_spawn_mutates_capture`, `fail/ms_spawn_pushes_capture` |
| Thread vay biến khai báo bên trong scope | E0373 | R | biến phải khai báo ngoài `thread.scope` | `fail/30_spawn_inner_var` |
| `Scope`/`JoinHandle` thoát khỏi scope | E0597 | R | chỉ dùng làm receiver của `.spawn`; không trả ra | `fail/32_scope_escape`, `fail/ms_join_handle_escapes_scope` |
| Closure hoặc ô chia sẻ mang `JoinHandle` ra khỏi scope | E0597 | R | kiểm biến bắt của closure lưu lại và giá trị của `rc`/`arc` sau suy luận kiểu | `fail/ms_closure_captures_join_handle*`, `fail/rc_join_handle*` |
| Sửa ô `Rc`/`Arc` khi đang `update` nó | (RefCell/Mutex) | P | panic `Rc đang được cập nhật` | `panic/rc_*_in_update`, `panic/arc_get_in_update` |
| Dừng một task giữa chừng khi bắt panic | (catch_unwind) | C | khung task giữ mỗi giá trị ở đúng một chỗ; thread của `thread.scope` được chờ xong trước khi dọn | `run/c49_task_catch_panic`, `run/c50_http_catch_panics`, `run/c51_catch_panic_edges`, `run/c52_catch_panic_every_place`, `fail/c49_catch_next_is_internal`, `crates/dg/tests/catch_panic.rs` |
| Dùng giá trị qua `Weak` sau khi chủ cuối cùng bị hủy | (Weak) | C | chỉ có `upgrade`, trả `None` khi hết chủ mạnh | `run/98_weak*`, `fail/weak_*` |
| Các thread giữ `Arc` này chờ `Arc` kia theo vòng | (Mutex, treo) | P | dò vòng chờ, panic `bế tắc` | `panic/arc_deadlock_*` |
| Nhiều thread đọc chung + gửi bản sao qua channel | (Arc) | C | đọc chỉ đọc, gửi bản sao; refcount `str`/channel atomic | `run/ms_threads_shared_read`, `run/51_thread_scope`, `run/71_closure_thread` |
| Gửi/truyền `owned` biến bắt trong closure/thread | (move closure) | C | **đã sửa**: biến bắt truyền vào vị trí sở hữu luôn clone (checker không ghi nhận là move) | `run/ms_thread_send_capture`, `run/ms_closure_owned_capture` |
| Closure bắt ref thoát ra ngoài | E0373/E0597 | C/R | bắt **theo giá trị**; `fn` mượn không bắt vào closure thoát | `run/70_closure_escape`, `run/ms_value_copies`, `fail/54_stored_closure_captures_fn_param`, `fail/ms_closure_captures_borrowed_fn` |
| Closure sửa biến bắt | E0594/E0596 | R | bắt chỉ đọc | `fail/29_closure_assign_capture`, `fail/ms_closure_mutates_capture` |
| Ref qua `await` | (Send/Pin) | C/R | tham số async nhận theo giá trị, `inout` bị cấm | `run/ms_async_by_value`, `fail/a55_async_inout_param` |
| `Group` sống lâu hơn `task.group` | E0597 | R | `task.Group` như `thread.Scope`: chỉ dùng làm receiver của `.spawn`, không trả/lưu/bắt vào closure | `fail/ms_group_escapes_scope` |
| FFI: con trỏ thô / gọi C ngoài `unsafe:` | cần `unsafe` | R | `ptr` đọc/ghi, gọi C, đọc `union` cần `unsafe:` | `fail/23_c_call_outside_unsafe`, `24_ptr_read_outside_unsafe`, `25_unsafe_fn_without_safe`, `34_union_read_outside_unsafe` |
| Tràn stack do đệ quy vô hạn | abort có thông báo | C | **đã sửa**: `panic: tràn ngăn xếp (đệ quy quá sâu)`, exit 101 (Windows: vectored handler + SetThreadStackGuarantee; POSIX: sigaltstack, CI chạy trên Linux và macOS; JS: RangeError). `dg run` không còn trả 0 khi native crash | `panic/ms_stack_overflow`, `ms_stack_overflow_thread`, `ms_stack_overflow_async` |

Tổng kết các test thêm trong đợt này: **28** `fail/ms_*` (R), **3** `run/ms_*` (C, mỗi file nhiều tình huống),
**7** `panic/ms_*` (P), **6** chương trình hở. Các test `run` chạy qua C debug (đã có UBSan), Cranelift, `--release`
(so release==debug) và JS nếu không dùng thread; kết quả đều khớp.

## 3. Dungeon bảo đảm gì, và không bảo đảm gì

**Bảo đảm (với mã người dùng không có `unsafe:`/`@safe` FFI, và với điều kiện runtime + mã C sinh ra đúng):**
không dùng sau move, không double free, không đọc biến chưa khởi tạo, không vô hiệu iterator, không giữ
view cạnh sửa của chủ trong các dạng được kiểm tra ở bảng, không data race trên biến người dùng (biến bắt chỉ đọc,
chia sẻ chỉ qua giá trị/channel), mọi truy cập ngoài biên là panic có vị trí.

**Không bảo đảm:**
- **Runtime C (`dg_rt.h`) và mã C do compiler sinh được tin cậy.** CBMC chứng minh một phần
  runtime trong giới hạn kích thước (bảng ở `DESIGN.md`, job CI `proofs`); phần còn lại kiểm bằng test, ASan/UBSan/LSan/TSan trên CI, fuzz
  (`tests/fuzz`) và `docs/AUDIT-RUNTIME.md`.
- **`unsafe:` và `@safe`**: `ptr[T]` (`as_ptr`, `offset`, `read`, `write`) và hàm C do người viết khẳng định
  an toàn. Dangling pointer sau khi list đổi chỗ bộ nhớ là việc của người viết khối `unsafe:`.
  Chỉ có kiểm null lúc chạy.
- **Các lỗ đã biết ở mục 4 đều đã sửa** (gồm tràn stack có chẩn đoán + exit 101, lỗ 1–2 `-> ref` cạnh `inout`, lỗ 6 `task.Group` thoát phạm vi, và lỗ 7 closure thoát bắt `ref struct`).
- Deadlock, rò rỉ (refcount vòng tròn không xảy ra vì không có chia sẻ quan sát được), và `rx.recv()`
  chờ vĩnh viễn không nằm trong phạm vi bảo đảm (Rust cũng không bảo đảm).

## 4. Các lỗ đã biết (đã sửa hết 11/11)

Mỗi lỗ đã được biến thành test `fail/` / `run/` / `panic/` tương ứng trong bộ test chính:

1. **[ĐÃ SỬA]** `ref_arg_then_inout.dg` (nay `fail/ms_ref_call_arg_next_to_inout`): `g(first(v), v)` với `g(a: str, xs: inout list[str])`. S1 trước đây chỉ nhìn place, không nhìn
   lời gọi `-> ref`; `xs.clear()` giải phóng chuỗi mà `a` còn trỏ tới (**use-after-free**). Nay S1 coi kết quả `-> ref` (kể cả lồng nhau và dạng method) là mượn gốc của đối số nguồn.
2. **[ĐÃ SỬA]** `ref_arg_inout_self.dg` (nay `fail/ms_ref_call_arg_inout_self`): cùng lớp, dạng method `b.reset(first(b.items))` với `inout self`.
3. **[ĐÃ SỬA]** `closure_owned_capture_stolen` (nay `run/ms_closure_owned_capture`): trong closure, truyền biến bắt vào tham số `owned` lẽ ra clone (DESIGN.md)
   nhưng thực tế move ra khỏi môi trường closure: lần gọi thứ hai thấy list rỗng. Sai ngữ nghĩa, không UB quan sát được.
4. **[ĐÃ SỬA]** `thread_send_capture_stolen` (nay `run/ms_thread_send_capture`): cùng nguyên nhân trong thread: `tx.send(words)` làm rỗng biến `words` (`let`)
   của hàm bao ngoài, từ thread khác. Là **data race tiềm tàng** trên biến mà mô hình nói chỉ đọc.
5. **[ĐÃ SỬA]** `stack_overflow` (nay `panic/ms_stack_overflow*`): đệ quy vô hạn chết bằng `STATUS_STACK_OVERFLOW` không thông báo, mất stdout chưa flush;
   `dg run` trả exit 0 do `code.clamp(0, 255)` ở `crates/dg/src/main.rs` biến mã âm thành 0.
6. **[ĐÃ SỬA]** `group_escapes_scope.dg` (nay `fail/ms_group_escapes_scope`): `task.Group` trước đây trả được ra khỏi `task.group(...)` rồi `spawn` tiếp, vi phạm "task con
   không sống lâu hơn nhóm". Nay `task.Group` bị chặn giống `thread.Scope`: chỉ dùng làm receiver của `.spawn` trong thân `task.group`.
7. **[ĐÃ SỬA]** F14/S1 `closure_captures_view` (nay `fail/ms_closure_captures_view` và các anh em `ms_closure_in_option`,
   `ms_closure_view_in_list`, `ms_closure_captures_ref_result`, `ms_closure_nested_captures_view`,
   `ms_closure_view_param_stored`, `ms_closure_view_in_async`): closure thoát bắt một `ref struct` (field `ref`) hoặc biến
   `let r = f(x)` với `f -> ref T`, rồi bị trả/lưu ra khỏi hàm: `dg check` chấp nhận, chạy đọc bộ nhớ đã giải phóng.
   Quy tắc: closure thoát (`Ty::Clo`, mọi lambda không phải đối số trực tiếp của tham số `fn`) không được bắt biến có kiểu
   chứa `ref struct` (kể cả trong tuple/Option/list/struct) hay biến là kết quả `-> ref`; lambda truyền thẳng làm đối số
   (mượn, không thoát) vẫn bắt được (`run/ms_closure_view_nonescaping`). Muốn giữ giá trị: copy ra trước (`v.item + ""`).
   Cùng họ, đã sửa: `ms_async_param_view` (tham số `async fn` là `ref struct` có field `ref` rồi trả `Task` ra khỏi hàm: task sống lâu hơn nguồn view mượn; nay là lỗi),
   `ms_thread_spawn_view`, `ms_thread_stored_closure_view` (thread: `ref struct` không `Send`, closure lưu lại bị chặn bởi quy tắc trên).
   An toàn, ghim bằng `run/ms_ref_copies_safe`: bản sao của kết quả `-> ref` (`let w = r`, `var`, field struct, kết quả hàm, payload Option, tham số `async fn` kiểu `str`, closure `spawn` trong `thread.scope`) là `str` có refcount nên sở hữu dữ liệu.
   `ref struct` có field `ref` không vào được Option/list/struct thường/generic; vào được tuple và `ref struct` khác (xem lỗ 11).
8. **[ĐÃ SỬA]** `for`/`match` trên kết quả `-> ref` (`match first(rows): r => rows.remove(0)`), và các biểu thức giữ kết quả `-> ref` trong lúc
   phần còn lại sửa gốc (`first(xs) + wipe(xs)`, `first(rows)[shrink(rows)]`, `fs_ref(fs)(drop_all(fs))`, `f(node(ts).name, wipe(ts))`):
   `dg check` chấp nhận, chạy đọc bộ nhớ đã giải phóng (**use-after-free**). Nguyên nhân: gốc của phép mượn chỉ được tìm qua place, không đi xuyên
   `f(x).field`/`f(x)[i]`, và phép hai ngôi, chỉ số, lời gọi closure không qua luật độc quyền. Nay một hàm (`ref_root`) tìm gốc cho mọi trường hợp.
   Test: `fail/ms_match_on_ref_call_then_mutate`, `ms_for_over_ref_call_then_mutate`, `ms_match_on_element_of_ref_call`,
   `ms_ref_call_operand_next_to_inout`, `ms_ref_call_index_changes_owner`, `ms_ref_closure_call_changes_owner`; dạng hợp lệ: `run/ms_ref_call_places`.
9. **[ĐÃ SỬA]** Move gốc cạnh một phép mượn vào nó: `pair(xs[0], eat(xs))` với `eat(xs: owned ..)`. Luật độc quyền chỉ tính `inout`, nên `eat` giải phóng
   chuỗi mà đối số đầu còn trỏ tới. Nay move cũng là thay đổi. Test: `fail/ms_borrow_arg_next_to_move`, `ms_ref_call_operand_next_to_move`.
10. **[ĐÃ SỬA]** Panic trong thân `thread.scope` khi có nơi bắt nó (export Python, callback C): đường panic giải phóng biến của hàm rồi nhảy qua
   bước đợi thread, trong khi thread con còn đọc các biến đó (**use-after-free**, sập ở cả debug lẫn release). `Arc.update` bị bỏ dở cũng không nhả khóa.
   Nay scope và `Arc` đang mở nằm trong chồng khung dọn: thread chạy xong rồi biến mới bị giải phóng, khóa được nhả và ô bị đánh dấu bỏ dở
   (dùng lại thì panic). Chương trình không có callback C hay export Python không bị ảnh hưởng: panic luôn kết thúc tiến trình, trừ bên trong `task.catch_panic`.
   Test: `panic/callback_scope_joins_threads`, `panic/callback_scope_unwinds` (ASan), `panic/callback_arc_update_abandoned`, `python/leak`.
11. **[ĐÃ SỬA]** View (`ref struct` có field `ref`) sống lâu hơn nguồn (**use-after-free**), tìm ra khi chuẩn bị cho phép hàm trả view. Tám đường:
   gán cho biến ở khối ngoài (trực tiếp hoặc trong tuple), trả từ hàm hay method khi view nằm trong `ref struct` khác, trả từ lambda, trả từ `async fn`,
   sửa view lồng qua `inout`, và sửa nguồn trong chính lời tạo view (`V(a=first(xs), n=wipe(xs))`). Nguyên nhân: kiểm tra chỉ nhìn field trực tiếp của kiểu,
   và phép gán không so nguồn. Nay mỗi biến giữ view có tập nguồn, kiểm khi trả về và khi gán (DESIGN.md, "Nguồn gốc của view"). Test: `fail/ms_view_*`.

Cũng quan sát (không phải lỗ): `fn make(s: str) -> View` (trả `ref struct` theo giá trị) biên dịch được và an toàn
vì `str` là view có refcount; `xs.pop()` trên list rỗng trả `None` thay vì panic.

## 5. Kiểm trên Linux

CI GitHub chạy ThreadSanitizer cho thread/async/channel, AddressSanitizer (bắt được use-after-free của lỗ 1–2, điều UBSan không làm được) và fuzz thư viện chuẩn
ở mỗi PR. `dg_rt.h` đã được audit (`docs/AUDIT-RUNTIME.md`). `scripts/fuzz_backends.py` sinh chương trình mới rồi so mọi backend: ba phút trong job `backends` khi sửa trình biên dịch, một giờ mỗi tuần (`fuzz-long.yml`).
Không có công cụ tương đương Miri. Test `ms_threads_shared_read` viết dạng stress để TSan và ASan dùng lại.

## 6. Chi phí so với Rust

- **Sao chép thay cho mượn.** `let b = a`, truyền vào closure, `xs.push(xs[0])`, gửi qua channel đều sao chép
  (nhiều trường hợp được tối ưu: move của biến cục bộ cuối cùng, `str` refcount, COW). Rust trả giá bằng
  annotation lifetime; Dungeon trả bằng bản sao và đôi khi bằng bộ nhớ/thời gian.
- **`-> ref` rất hẹp.** Phải có đúng một tham số mượn non-Copy; kết quả đóng băng gốc tới lần dùng cuối cùng; chỉ đọc;
  không trả ra khỏi hàm, không `inout`; `ref struct` chỉ chứa ref qua đường hẹp. Không biểu diễn được struct
  chứa tham chiếu tùy ý, iterator mượn, hay view lưu lâu như `&'a [T]` của Rust. Muốn sửa phần tử trong
  khi duyệt phải duyệt theo chỉ số.
- **Phân tích đóng băng theo khối nên bảo thủ**: nhiều chương trình đúng bị từ chối (vd. giữ view rồi sửa
  field không liên quan của cùng gốc), và cũng là nguồn của lỗ 1–2 vì chưa phủ mọi đường mượn.
- **Chia sẻ có kiểm soát** chỉ qua `Rc[T]`/`Arc[T]` (liên kết ngược dùng `Weak`; chu trình toàn tham chiếu mạnh vẫn rò), channel và kết quả `join`.
- **Đổi lại**: không có lifetime trong cú pháp, thông báo lỗi ngắn, và nhiều lớp lỗi trở thành "không thể xảy ra"
  thay vì "bị chặn".
