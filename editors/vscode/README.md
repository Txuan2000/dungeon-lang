# Dungeon Language for Visual Studio Code

Language support for [Dungeon](https://github.com/Txuan2000/dungeon-lang), a fast, memory-safe compiled language with
indentation syntax and ownership without lifetimes.

- Syntax highlighting and indentation for `.dg` files (`.dng` files open too).
- Errors while you type, hover, inlay hints and completion.
- Go to definition, find references and rename across files, including definitions in `std`.
- Formatting with the rules of `dg fmt`, on save by default.
- Quick fixes: number conversions (`.to_i32()` ...), `@safe` / `unsafe:`, and a missing `import std.x`.

## Install the compiler

The extension runs `dg`, the Dungeon compiler. Install it on Windows x64 or Linux x64 with:

```sh
npm install -g @dungeon2k/dng
```

On another platform, build it from the repository with `cargo build --release -p dg`.

If `dg` is not on your `PATH`, set `dungeon.serverPath` to its location. A relative path containing a slash starts
from the first workspace folder. After installing or updating `dg`, run **Dungeon: Restart Language Server**.

## Build the extension yourself

In `editors/vscode` of the repository:

```sh
npm ci
npx @vscode/vsce package
code --install-extension dungeon-language-0.2.1.vsix
```

If you installed an older copy whose publisher was `local`, remove it first, or two language servers run side by side:
`code --uninstall-extension local.dungeon-lang`.
