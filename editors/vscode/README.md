# Dungeon for Visual Studio Code

This extension provides `.dng` language recognition, indentation rules, syntax
highlighting, and language-server support for Dungeon.

## Language server

The extension requires the `dng` language server binary. Build it from the
repository with:

```sh
cargo build --release -p dng
```

Put the resulting binary on your `PATH`, or set the VS Code setting
`dungeon.serverPath` to its path. Relative paths containing a slash are resolved
from the first workspace folder.

The language server provides diagnostics while typing, outline/document symbols,
go to definition within the same file, and keyword/method completion. Hover and
type information are not available yet.

## Install locally

Copy or symlink this folder into your VS Code extensions directory:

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

The server also formats the whole document (`dng fmt` rules; format on save is on by default for
`.dng`) and offers quick fixes: numeric conversion (`.to_i32()` ...), `@safe` / `unsafe:` and a
missing `import std.x`.
