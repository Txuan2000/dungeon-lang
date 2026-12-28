# Dungeon for Visual Studio Code

This extension provides `.dg` language recognition, indentation rules, syntax
highlighting, and language-server support for Dungeon.

## Language server

The extension requires the `dg` language server binary. Build it from the
repository with:

```sh
cargo build --release -p dg
```

Put the resulting binary on your `PATH`, or set the VS Code setting
`dungeon.serverPath` to its path. Relative paths containing a slash are resolved
from the first workspace folder.

The language server provides diagnostics while typing, outline/document symbols,
hover, inlay hints, completion, and go to definition, find references and rename
across files (definitions in `std` open too).

## Install locally

Run `npm install` in this folder first: the extension needs `vscode-languageclient`.
Then copy or symlink the folder into your VS Code extensions directory:

- Windows: `%USERPROFILE%\.vscode\extensions\dungeon-lang`
- macOS/Linux: `~/.vscode/extensions/dungeon-lang`

Alternatively, install a packaged extension from this directory:

```sh
npm install --global @vscode/vsce
vsce package
code --install-extension dungeon-lang-0.2.0.vsix
```

`vsce` may still warn that the LICENSE file is missing.

Reload VS Code after installing.

The server also formats the whole document (`dg fmt` rules; format on save is on by default for
`.dg`) and offers quick fixes: numeric conversion (`.to_i32()` ...), `@safe` / `unsafe:` and a
missing `import std.x`.
