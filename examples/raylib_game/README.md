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

Linux (X11): cần header và thư viện X11/GL của máy, build bằng `dng build --target linux-x64-gnu` ngay trên máy Linux
(không cross-compile được; WSL2 có WSLg chạy được).

Kiểm thử tự động (`crates/dng/tests/milestones.rs`): `raylib_game_builds_on_this_host` build game cho windows-x64 hoặc
linux-x64-gnu (bỏ qua nếu thiếu zig, cache raylib hoặc header X11), và `raylib_game_runs_headless_frames` (chỉ chạy khi
`DNG_TEST_GUI=1`, mở cửa sổ) chạy game: `DNG_DEMO_FRAMES=120` phải thoát mã 0; `DNG_DEMO_KEYS` là kịch bản phím mũi tên
(một chữ `L R U D .` mỗi khung hình, bước thời gian cố định 1/60 s) để kiểm tra di chuyển, va vào tường và ăn xu
mà không cần người bấm phím; game in `score=… hp=… px=… py=…` rồi thoát.
