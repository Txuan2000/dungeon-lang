title: std.net read_bytes/write_bytes for the JS target
allowed:
  crates/dng-jsgen/runtime/rt.js
  crates/dng-jsgen/src/lib.rs
context:
  crates/dng-jsgen/runtime/rt.js @ function x_dng_net_read(fd + 28
  crates/dng-jsgen/runtime/rt.js @ function x_dng_net_write(fd + 9
  crates/dng-jsgen/src/lib.rs @ "dng_net_read" + 3
checks:
  build
  run_all a5
---
t04 is merged: net.dng declares `@extern("dng_net_read_bytes")` and `@extern("dng_net_write_bytes")` and the C runtime
has them. Every test program also runs with `--target js`, so add the JS versions:
- `function x_dng_net_read_bytes(fd, max, out, msg)` right after `x_dng_net_read`: the same code, except no UTF-8
  whole-character trimming (take exactly `n = Math.min(m, all.length)` bytes) and the result is
  `out.o[out.k] = Array.from(all.subarray(0, n))`; at end of stream with nothing buffered set `out.o[out.k] = []` and
  return `0n`. Keep the buffer bookkeeping and the backpressure resume exactly like `x_dng_net_read`.
- `function x_dng_net_write_bytes(fd, data, off, n, msg)` right after `x_dng_net_write`: the same code, except the
  bytes are `Buffer.from(data.o[data.k]).subarray(Number(off))` (data is an inout list).
- Add `"dng_net_read_bytes"` and `"dng_net_write_bytes"` to `JS_EXTERNS` after `"dng_net_read"`/`"dng_net_write"`.
Conventions: inout params are `{o, k}`; Dungeon `int` = BigInt (`0n`, `10n`, `3n`); list[u8] = array of Numbers.
