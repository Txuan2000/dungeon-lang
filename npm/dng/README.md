# dng — Dungeon

Compiler for the Dungeon programming language (`.dng`): indentation syntax, value semantics with
ownership but no lifetimes, `match`, generics/traits, C FFI (`import c "x.h"`), threads with
`thread.scope`, built-in `test`/`fmt`. Builds native executables for 8 targets through a pinned
Zig toolchain that `dng` downloads (SHA-256 checked) on first use.

```sh
npm i -g @dungeon2k/dng
dng new hello && cd hello && dng run
dng build --release --target linux-x64
dng test file.dng
dng fmt --check
```

Prebuilt binaries: Windows x64, Linux x64 (static musl). MIT licensed.
