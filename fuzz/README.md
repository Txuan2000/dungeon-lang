# Dungeon parser fuzzing

This is a standalone cargo-fuzz project; it is intentionally excluded from the
root workspace. Install `cargo-fuzz` and use the nightly Rust toolchain.

Run the raw-input parser target on Linux or macOS:

```sh
cargo +nightly fuzz run parse -- -max_total_time=60
```

To exercise indentation-heavy input, run `cargo +nightly fuzz run parse_indent
-- -max_total_time=60`.

CI runs each target for 60 seconds on every pull request, and for three hours
once a week (`.github/workflows/fuzz-long.yml`).
