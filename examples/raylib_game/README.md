# Raylib game — Thoát hầm ngục

Chạy game:

```bash
cd examples/raylib_game
dng run
```

Lần build đầu tiên dng tải raylib 5.5 và biên dịch bằng zig; có thể mất khá lâu.
Các lần sau dùng cache build.

Điều khiển: dùng các phím mũi tên để di chuyển ô vuông. Hãy thu vàng và né quái.
Nhấn `R` để chơi lại sau khi thua.

Kiểm thử tự động (`crates/dng/tests/milestones.rs`): `raylib_game_builds_for_windows` build game
(bỏ qua nếu thiếu zig hoặc cache raylib), và `raylib_game_runs_headless_frames` (chỉ chạy khi
`DNG_TEST_GUI=1`) chạy game với `DNG_DEMO_FRAMES=120` — game tự thoát sau 120 khung hình và phải trả mã 0.
