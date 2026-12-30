# Luật sở hữu của Dungeon

Văn bản chuẩn cho phần kiểm sở hữu của `dg`. Chương trình không có `unsafe:` mà qua được mọi luật dưới đây thì không dùng
bộ nhớ đã giải phóng, không giải phóng hai lần, không có hai thread cùng sửa một biến. Các điều phải tin (runtime, mã do
compiler sinh, thư viện C) nằm ở `docs/roadmap/ARCHITECTURE_TARGET.md` mục 5.

`python scripts/check_ownership_rules.py target/debug/dg` đối chiếu file này với mã và test: mỗi luật có ít nhất một chương
trình bị từ chối với đúng thông báo đã ghi, ít nhất một chương trình được nhận, và hàm cài đặt còn tồn tại trong `dg-front`.
Đổi một luật thì sửa mã, test và file này trong cùng một PR.

## Nguyên tắc nền

- **Giá trị, không phải tham chiếu.** `let b = a`, đưa vào list, field, closure hay kênh đều cho một bản sao độc lập về ngữ nghĩa
  (`tests/run/ms_value_copies.dg`). Không có tham chiếu nào lưu được ngoài các trường hợp ở phần "Tham chiếu và view".
- **Kiểu Copy** (số, `bool`, `char`, `ptr`, tuple và struct chỉ gồm chúng) không bao giờ bị move.
- **Gốc** của một biểu thức là biến mà nó bắt đầu từ đó: gốc của `p.items[0]` và của `first(p.items)` đều là `p`.
- **Thay đổi** một biến là gán, truyền vào `inout`, gọi method `inout self`, hoặc move nó.
- Lỗi báo ở mỗi luật là phần chữ cố định của thông báo; `...` là tên biến hoặc kiểu.

## Move

### O-01. Không dùng biến đã move
Truyền một biến cục bộ hay tham số `owned` vào vị trí `owned` là trao quyền sở hữu. Từ đó tới khi được gán lại, biến không dùng được.
- **Lỗi:** `đã bị move`
- **Mã:** `use_var`, `do_move`, `arg_mode`
- **Từ chối:** `01_use_after_move`, `ms_move_owned_self`, `ms_move_after_send`, `rc_moves_value`, `a62_rc_replace_moves`
- **Nhận:** `19_owned_param`, `17_impl_owned_self`, `ms_moves_by_path`

### O-02. Move trên một nhánh là move
Sau `if`, `match` hay biểu thức `if`, biến coi như đã move nếu có ít nhất một nhánh đi tiếp được đã move nó. Nhánh kết thúc bằng `return`
hoặc panic không tính.
- **Lỗi:** `đã bị move`
- **Mã:** `merge`, `union`
- **Từ chối:** `ms_move_conditional`, `if_expr_move_in_branch`
- **Nhận:** `ms_moves_by_path`

### O-03. Không move trong vòng lặp biến khai báo ngoài vòng
Trừ khi biến được gán lại trước lần lặp sau, hoặc vòng lặp chắc chắn kết thúc sau khi move.
- **Lỗi:** `bị move trong vòng lặp, lần lặp sau sẽ dùng giá trị đã move`
- **Mã:** `loop_body`
- **Từ chối:** `ms_move_in_loop`
- **Nhận:** `ms_moves_by_path`

### O-04. Biến luôn có giá trị
Khai báo phải kèm giá trị và đứng trước lần dùng đầu tiên, nên không có bộ nhớ chưa khởi tạo.
- **Lỗi:** `biến phải được khởi tạo khi khai báo`, `chưa xác định`
- **Mã:** `let_stmt`, `unknown_name`
- **Từ chối:** `ms_uninitialised_let`, `ms_use_before_decl`
- **Nhận:** `ms_moves_by_path`

## Sửa và mượn

### O-05. Chỉ sửa được qua `var` hoặc `inout`
`let`, tham số mượn, `self` mượn, biến của `for` và `match`, giá trị tạm đều chỉ đọc.
- **Lỗi:** ``khai báo bằng `let` ``, `tham số mượn chỉ đọc`, ``không sửa được `self` trong method mượn đọc``, ``biến của `match`/`for` chỉ đọc``, ``đối số `inout` phải là biến khai báo bằng `var` ``
- **Mã:** `check_mut_place`
- **Từ chối:** `02_let_to_inout`, `14_reassign_let`, `ms_write_borrowed_param`, `03_field_assignment_non_inout_self`, `ms_write_loop_variable`, `ms_write_match_variable`, `ms_inout_of_temporary`
- **Nhận:** `18_inout_param`, `16_impl_inout_self`, `ms_borrow_and_change`

### O-06. Phần tử `dict` là bản sao
`d[k]` cho một bản sao, nên sửa bên trong nó sẽ mất. Phải đọc ra biến, sửa rồi gán lại.
- **Lỗi:** `không sửa trực tiếp được bên trong phần tử dict`
- **Mã:** `check_mut_place`
- **Từ chối:** `ms_write_inside_dict_value`
- **Nhận:** `ms_borrow_and_change`

### O-07. Độc quyền trong một lời gọi
Biến bị thay đổi ở một đối số thì không được xuất hiện, dưới dạng mượn hay thay đổi, ở đối số khác của cùng lời gọi. Hai phần
khác nhau của cùng một biến vẫn tính là một biến. Kết quả `-> ref` tính là mượn gốc của nó.
- **Lỗi:** `hoặc bị move ở một đối số khác của cùng lời gọi`
- **Mã:** `exclusivity`, `nested_changes`
- **Từ chối:** `ms_two_inout_same`, `ms_inout_and_read_same`, `ms_swap_same_var`, `ms_swap_same_field`, `ms_extend_self`, `ms_borrow_arg_next_to_move`, `ms_ref_call_arg_inout_self`, `ms_ref_call_arg_next_to_inout`, `ms_ref_call_nested_arg_next_to_inout`, `ms_ref_method_arg_next_to_inout`
- **Nhận:** `ms_ref_call_arg_distinct_roots`, `18_inout_param`

### O-08. Độc quyền trong một biểu thức
Khi một phần của biểu thức còn giữ tham chiếu vào một biến, phần tính sau không được thay đổi biến đó.
- **Lỗi:** `trong khi biểu thức còn giữ tham chiếu vào nó`
- **Mã:** `ref_result_outlives`, `view_value`
- **Từ chối:** `ms_ref_closure_call_changes_owner`, `ms_ref_call_index_changes_owner`, `ms_ref_call_operand_next_to_inout`, `ms_ref_call_operand_next_to_move`, `ms_view_source_changed_while_built`, `ms_view_tuple_with_change`
- **Nhận:** `ms_ref_call_places`

### O-09. Biến đang được mượn thì đóng băng
Trong thân `for x in xs`, trong nhánh của `match xs`, và từ `let r = f(xs)` (với `f` trả `ref` hoặc view) tới lần dùng `r` cuối cùng,
gốc không được thay đổi. Biến nào nhận tham chiếu từ `r` cũng kéo dài thời gian này.
- **Lỗi:** `bị đóng băng`, `khi đang duyệt hoặc match nó`
- **Mã:** `check_mut_place`, `do_move`, `follow_loans`, `follow`
- **Từ chối:** `09_push_while_iterating`, `38_ref_result_freezes_argument`, `or_pattern_moves_scrutinee`, `ms_borrow_then_move`, `ms_borrow_match_inside`, `ms_borrow_through_second_ref`, `ms_borrow_through_view`, `ms_borrow_through_view_copy`, `ms_borrow_used_in_loop`, `ms_for_over_ref_call_then_mutate`, `ms_hold_ref_then_push`, `ms_iter_assign_element`, `ms_iter_clear`, `ms_iter_dict_remove`, `ms_iter_remove`, `ms_match_on_element_of_ref_call`, `ms_match_on_ref_call_then_mutate`, `ms_ref_call_let_nested_then_push`, `ms_ref_method_then_mutate_field`, `ms_ref_of_inout_param_then_push`, `ms_ref_then_reassign_owner`, `ms_view_advanced_then_push`, `ms_view_chain_then_clear`, `ms_view_of_field_then_assign`, `ms_view_rebuilt_then_clear`
- **Nhận:** `b80_borrow_ends_early`, `ms_ref_call_places`

## Tham chiếu và view

View là `ref struct` có field `ref`, trực tiếp hoặc qua `ref struct` khác.

### O-10. Hàm `-> ref` mượn từ đúng một tham số
Hàm phải có đúng một tham số mượn không phải Copy, và giá trị trả về phải là một phần của tham số đó.
- **Lỗi:** ``trả `ref` phải có đúng một tham số mượn non-Copy``, ``giá trị trả về kiểu `ref` phải lấy từ tham số``
- **Mã:** `check_fn_in`, `ref_return`, `derived_from`, `ref_param`
- **Từ chối:** `ms_return_ref_to_local`, `ms_ref_result_not_from_param`
- **Nhận:** `57_lang_gaps_ref_unchecked`, `ms_ref_call_places`

### O-11. Tham chiếu không nằm trong giá trị lưu được
`ref struct` không làm phần tử `list`, đối số generic, field của `struct` thường hay ruột của `Rc`/`Arc`. Kết quả `-> ref` không vào được `Rc`/`Arc`.
Chép kết quả `-> ref` ra biến khác hay vào list thì được: đó là bản sao có chủ riêng.
- **Lỗi:** ``không làm phần tử `list` hay đối số generic được``, `không làm field của`, `không chứa được`
- **Mã:** `resolve_ty_in`, `check_no_ref`, `rc_new`, `has_ref_field`
- **Từ chối:** `08_ref_struct_in_list`, `ms_refstruct_in_struct`, `rc_ref_struct`, `rc_ref_result`
- **Nhận:** `ms_ref_copies_safe`

### O-12. View mượn từ một biến và có tên
View phải tạo từ một biến, không phải giá trị tạm, và chỉ đứng ở `let`, `return` hay phép gán cho biến giữ view. Field `ref` chỉ đọc.
- **Lỗi:** `view phải mượn từ một biến`, ``chỉ dùng được trong `let v = ...` ``, ``field `ref` chỉ đọc``
- **Mã:** `view_sites`, `check_mut_place`, `finalize`
- **Từ chối:** `ms_view_of_temporary`, `ms_view_used_without_let`, `ms_write_ref_field`
- **Nhận:** `b90_return_ref_struct`

### O-13. View trả về phải mượn từ tham số
Hàm trả view theo đúng điều kiện của O-10. Mọi nguồn của view trả về phải là tham số mượn đó, kể cả khi view đi qua `if`, `match`, tuple hay view khác.
- **Lỗi:** `view trả về phải mượn từ tham số`, ``không trả được `ref struct` có field `ref` ``
- **Mã:** `check_fn_in`, `view_return`, `value_origins`, `place_origins`
- **Từ chối:** `ms_view_two_sources`, `ms_view_nested_returned`, `ms_view_into_own_field`, `ms_view_returned_by_trait_method`, `ms_view_into_local_view`, `ms_view_owned_param_returned`, `ms_view_returned_from_if`, `ms_view_returned_from_match`, `ms_view_returned_in_tuple`
- **Nhận:** `b90_return_ref_struct`

### O-14. Biến giữ view không đổi nguồn
Biến giữ view chỉ nhận view có cùng nguồn với lúc khai báo, nên view không sống lâu hơn thứ nó mượn.
- **Lỗi:** `nó mượn từ một nguồn khác`
- **Mã:** `view_assign`
- **Từ chối:** `ms_view_field_assigned`, `ms_view_tuple_assigned_out_of_block`, `ms_view_assigned_out_of_block`, `ms_view_of_loop_element`, `ms_view_reassigned_other_source`
- **Nhận:** `b91_view_across_await`, `b90_return_ref_struct`

### O-15. View không đi qua chỗ mà nguồn không theo được
Không truyền view vào `inout` hay vào `async fn`, không trả nó từ lambda hay `async fn`, không dùng hàm trả view như một giá trị.
- **Lỗi:** ``không dùng `inout` được``, ``của `async fn` không được là `ref struct` có field `ref` ``, ``lambda không trả được `ref struct` ``, ``không trả được `ref struct` có field `ref` ``, ``hàm này trả về `ref struct` có field `ref` ``
- **Mã:** `check_fn_in`, `fn_value`, `finalize`
- **Từ chối:** `ms_view_nested_inout`, `ms_async_param_view`, `ms_view_returned_by_lambda`, `ms_view_returned_by_async`, `ms_view_fn_as_value`
- **Nhận:** `b91_view_across_await`

## Closure

### O-16. Closure chỉ đọc biến bắt từ ngoài
Closure không gán, không gọi method sửa và không truyền biến bắt vào `inout`. Truyền biến bắt vào vị trí `owned` là truyền bản sao, nên gọi nhiều lần vẫn đúng.
- **Lỗi:** `closure chỉ được đọc biến`
- **Mã:** `captured`, `check_mut_place`
- **Từ chối:** `29_closure_assign_capture`, `53_mutate_capture_stored`, `ms_closure_mutates_capture`, `ms_spawn_mutates_capture`, `ms_spawn_pushes_capture`, `rc_update_replaces_owner`, `rc_update_mutates_outer_value`
- **Nhận:** `ms_closure_owned_capture`, `49_lambda_capture`

### O-17. Closure lưu lại không bắt thứ mượn
Closure không phải đối số trực tiếp của một tham số `fn` thì có thể sống lâu hơn hàm tạo ra nó. Nó không được bắt view, kết quả `-> ref`, tham số `fn` mượn,
hay handle của `thread.scope`/`task.group`.
- **Lỗi:** ``closure được lưu lại không bắt được tham chiếu``, ``closure được lưu lại không bắt được tham số kiểu `fn` ``, `handle này chỉ sống trong thân`
- **Mã:** `ref_in_closure`, `lambda`, `finalize`
- **Từ chối:** `ms_closure_captures_view`, `ms_closure_captures_ref_result`, `ms_borrow_in_kept_lambda`, `ms_closure_in_option`, `ms_closure_nested_captures_view`, `ms_closure_view_in_async`, `ms_closure_view_in_list`, `ms_closure_view_param_stored`, `ms_thread_stored_closure_view`, `b84_async_lambda_ref_capture`, `b84_async_lambda_ref_param`, `54_stored_closure_captures_fn_param`, `b84_async_lambda_borrowed_fn`, `ms_closure_captures_borrowed_fn`, `ms_closure_captures_join_handle`, `ms_closure_captures_join_handle_inferred`
- **Nhận:** `ms_closure_view_nonescaping`, `70_closure_escape`

### O-18. Hàm có `inout` không làm giá trị được
Kiểu `fn(..)` không ghi được cách truyền `inout`, nên một hàm như vậy chỉ gọi trực tiếp.
- **Lỗi:** ``hàm này có tham số `inout` ``
- **Mã:** `fn_value`
- **Từ chối:** `fn_value_inout`
- **Nhận:** `a68_fn_values`

### O-19. `update` sửa ô chia sẻ qua `inout`
Lambda của `Rc.update` và `Arc.update` nhận giá trị trong ô bằng tham số `inout`; ngoài lời gọi đó chỉ đọc được bản sao.
- **Lỗi:** ``lambda của `update` cần tham số `inout` ``
- **Mã:** `lambda`
- **Từ chối:** `rc_update_needs_inout`
- **Nhận:** `a62_rc_replace`, `98_arc_threads`

## Thread

### O-20. Chỉ giá trị `Send` sang thread khác
Không `Send`: `ptr`, `Rc`, `Weak` của `Rc`, `ref struct`, `thread.Scope`, `JoinHandle`, `task.Task` của kiểu không `Send`, closure không ghi `+ Send`, và mọi kiểu chứa chúng.
Kiểm ở biến bắt của `spawn`, ở `task.blocking`, `pool`, `task.on_threads`, ở kênh và ở giá trị trả về từ thread.
- **Lỗi:** ``không thỏa `Send` ``, `+ Send`
- **Mã:** `send_var`, `not_send`, `finalize`
- **Từ chối:** `31_send_ptr`, `50_spawn_nonsend_closure`, `array_of_ptr_not_send`, `arc_of_rc_in_thread`, `a55_spawn_non_send`, `a59_async_closure_to_thread`, `a61_blocking_ptr`, `a61_blocking_rc`, `b86_pool_captures_rc`, `b86_pool_returns_connection`, `http_threads_rc`, `l2b_send_lambda_captures_nonsend`, `l2b_send_list_element_plain`, `l2b_send_plain_to_send_return`, `l2b_send_struct_field_plain`, `ms_channel_of_ref_struct`, `ms_channel_of_scope`, `ms_thread_spawn_view`, `on_threads_ptr`, `on_threads_rc`, `on_threads_result_not_send`, `rc_captured_by_thread`, `rc_through_channel`, `task_of_rc_not_send`, `weak_of_rc_not_send`
- **Nhận:** `l2b_send_closure_types`, `98_arc_threads`, `71_closure_thread`, `ms_threads_shared_read`

### O-21. Thread chỉ mượn biến có trước `thread.scope`
Biến khai báo trong thân scope có thể bị hủy trước khi thread chạy xong.
- **Lỗi:** ``khai báo bên trong thân `thread.scope` ``
- **Mã:** `spawn_checks`
- **Từ chối:** `30_spawn_inner_var`, `ms_borrow_in_thread`
- **Nhận:** `51_thread_scope`, `ms_threads_shared_read`

### O-22. Handle không ra khỏi phạm vi của nó
`thread.Scope` và `task.Group` chỉ dùng để gọi `.spawn`. Chúng và `JoinHandle` không được trả ra, lưu vào struct hay đặt vào `Rc`/`Arc`.
- **Lỗi:** ``chỉ dùng để gọi `.spawn` ``, `không được trả ra khỏi thân`, ``giá trị này giữ `thread.Scope`/`thread.JoinHandle` ``
- **Mã:** `name_expr`, `finalize`
- **Từ chối:** `32_scope_escape`, `ms_join_handle_escapes_scope`, `ms_group_escapes_scope`, `ms_group_stored_in_struct`, `on_threads_group`, `rc_join_handle`, `rc_join_handle_generic`
- **Nhận:** `51_thread_scope`, `a55_async_nested_groups`

### O-23. Task thuộc về thread đã gọi nó
`async fn` không gọi được từ lambda có thể chạy trên thread khác, và `task.Task` không vào được thân của `task.on_threads`.
- **Lỗi:** `không chạy trên thread khác được`, `lambda có thể chạy trên thread khác`, `task chỉ`
- **Mã:** `async_off_thread`, `starts_task`, `fn_value`, `finalize`
- **Từ chối:** `b84_async_lambda_send`, `b84_async_lambda_thread`, `fn_value_async_send`, `b81_async_bound_call_in_thread`, `a57_thread_calls_async`, `a59_lambda_calls_async`, `on_threads_task`
- **Nhận:** `c34_on_threads`, `b84_async_lambda`

## Async

### O-24. `async fn` sở hữu mọi tham số
Task có thể sống lâu hơn lời gọi, nên tham số được chép vào khung của nó. `inout` bị cấm.
- **Lỗi:** ``tham số `inout` không dùng được trong `async fn` ``
- **Mã:** `add_fn`
- **Từ chối:** `a55_async_inout_param`
- **Nhận:** `ms_async_by_value`

### O-25. Task không bị bỏ quên
Kết quả của lời gọi `async fn` phải được dùng. `task.group` và `task.on_threads` phải được `await` ngay tại chỗ, vì chúng mượn biến của hàm gọi.
- **Lỗi:** ``của lời gọi `async fn` bị bỏ đi``, ``phải được `await` ngay tại chỗ gọi``
- **Mã:** `stmt`, `call`, `task`
- **Từ chối:** `a55_async_call_discarded`, `a56_net_read_not_awaited`, `a55_group_not_awaited`, `on_threads_not_awaited`
- **Nhận:** `a55_async_nested_groups`, `c34_on_threads`

## Ranh giới `unsafe:`

### O-26. Con trỏ và hàm C chỉ dùng trong `unsafe:`
Đọc, ghi, dời, đổi kiểu `ptr`, đọc field của `union` C, gọi hàm C, gọi `cfn` và lấy con trỏ của list phải nằm trong `unsafe:`. Hàm có `unsafe:` mà không ghi `@safe`
thì chỉ gọi được trong `unsafe:`.
- **Lỗi:** ``phải nằm trong khối `unsafe:` ``, ``nên chỉ gọi được trong `unsafe:` ``
- **Mã:** `need_unsafe`, `call_fn`
- **Từ chối:** `23_c_call_outside_unsafe`, `24_ptr_read_outside_unsafe`, `25_unsafe_fn_without_safe`, `34_union_read_outside_unsafe`, `c3_as_ptr_outside_unsafe`, `c3_bitfield_get_outside_unsafe`, `c3_bitfield_set_outside_unsafe`, `c3_c_str_read_outside_unsafe`, `c3_cfn_call_outside_unsafe`, `c3_cpp_call_outside_unsafe`, `c3_global_outside_unsafe`, `c3_global_read_outside_unsafe`, `c3_ptr_cast_outside_unsafe`, `c3_ptr_offset_outside_unsafe`, `c3_ptr_write_outside_unsafe`, `c3_volatile_get_outside_unsafe`
- **Nhận:** `43_c_stdlib`, `45_c_pointer_list`

### O-27. Hàm nội bộ của `std` không gọi được từ ngoài
Các hàm `*_raw` tin đối số của người gọi, nên chỉ `std` được dùng.
- **Lỗi:** `là hàm nội bộ của module std`, `đây là hàm nội bộ của std`
- **Mã:** `is_std_private`, `fn_value`, `call_fn`
- **Từ chối:** `c49_catch_next_is_internal`, `std_extern_child_start_raw`, `std_extern_dtls_raw`, `std_extern_fn_value`, `std_extern_fs_read_file_raw`, `std_extern_graphics_raw`, `std_extern_interrupt_raw`, `std_extern_net_write_raw`, `std_extern_sqlite_raw`, `std_extern_term_raw`
- **Nhận:** `c49_task_catch_panic`

## Người gác thứ hai trên IR

`dg_ir::owncheck` kiểm lại kết quả hạ mã mà không dùng gì của bộ kiểm ở front end: chỉ đọc IR, theo từng biến xem nó đang giữ giá trị, đã chuyển đi hay đã giải phóng,
và mỗi tham chiếu đang trỏ vào đâu. Nó báo: đọc hoặc mượn thứ đã chuyển đi, giải phóng hai lần, bỏ sót giải phóng, ghi đè khi chưa giải phóng, dùng tham chiếu sau khi gốc
bị sửa hay giải phóng, tham chiếu hay handle thoát ra khỏi hàm, sửa qua tham chiếu chỉ đọc, gửi `Rc` hay `ptr` sang thread khác. Có báo cáo nghĩa là **compiler có lỗi**, không phải chương trình.

Bản debug của `dg` (bộ test và CI dùng bản này) chạy nó sau khi hạ mã, sau `move_last_uses`, sau khi hạ `async` và sau `dg-opt`. Bản phát hành không chạy: nó thêm khoảng 6 ms mỗi lần, bằng 40% thời gian của `dg check`.
Test ở `crates/dg-front/tests/owncheck.rs`: mọi chương trình trong `tests/run` không có báo cáo ở cả ba bước; các chương trình `tests/fail/ms_*` được hạ mã bất chấp lỗi thì phải bị bắt lại, gồm các lỗ cũ 1, 2, 6, 7, 8, 9 và 11
trong `docs/AN-TOAN-BO-NHO.md`; và IR bị làm hỏng cố ý (bỏ lệnh xóa sau khi move, giải phóng hai lần, dùng chung thay vì sao chép) phải bị bắt 100%.

Ngoài tầm của nó: thứ tự trạng thái của một task đang treo (biến nằm trong khung task được coi là không biết), closure đã lưu có bắt `Rc` rồi gửi sang thread (kiểu của closure trong IR không ghi điều đó),
đường giải phóng khi panic (lỗ 10), và runtime C. Các phần này do ASan và TSan trên CI giữ.

## Chương trình sinh ngẫu nhiên

`scripts/fuzz_ownership.py` sinh hàm có view, closure, `inout`, vòng lặp, `match` theo dạng luật cho phép, rồi thêm một đoạn cố ý sai vào bản sao của từng hàm. Hàm được nhận phải chạy đúng, không có báo cáo từ
`owncheck` và (trên Linux) từ ASan; bản cố ý sai phải bị từ chối. Chạy ở kiểm nhanh (20 giây), job `backends` (3 phút) và `fuzz-long.yml` (30 phút).

Đo ngày 30/12/2026: gỡ từng phép kiểm trong 25 phép của compiler rồi chạy bộ sinh. 23 phép bị phát hiện mất, trong đó 22 phép sau 1 tới 2 giây và O-14 sau 35 giây. Hai phép không bị phát hiện là hai nhánh "giữ khoản mượn tới hết khối" trong
`Loan::follow` (closure nhắc tới khoản mượn, và gán khoản mượn cho biến khác): 18 chương trình viết tay để lách qua cũng không lọt, vì O-14 và O-17 đã chặn trước. Chúng được giữ làm lớp thứ hai.

## Phần do lúc chạy giữ

Các điều sau không kiểm được lúc biên dịch. Chúng dừng bằng panic có vị trí, không bao giờ thành lỗi bộ nhớ: chỉ số ngoài phạm vi, tràn số, đọc con trỏ null trong `unsafe:`,
dùng `Rc`/`Arc` khi đang `update` chính nó, các `Arc` chờ nhau theo vòng, socket dùng ở thread không giữ nó, tràn ngăn xếp. Test ở `tests/panic/`.
