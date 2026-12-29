# Dungeon Language for Visual Studio Code

Language support for [Dungeon](https://github.com/Txuan2000/dungeon-lang), a fast, memory-safe compiled language with
indentation syntax and ownership without lifetimes.

- Syntax highlighting and indentation for `.dg` files (`.dng` files open too).
- Errors while you type, hover and inlay hints.
- Completion of names in scope, members, modules, attributes and keywords, also in unfinished code.
- Snippets: type `fn`, `struct`, `match`, `for`, `test`... and press Tab.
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

## AI tools (code mode)

AI clients (Claude Code, Copilot agent mode, Cursor, any MCP client) can drive the running editor: search through the
language server, edit with undo, run `dg`, change `dg.toml`, debug. Instead of dozens of tools there are two:
`dungeon_api` (lists the typed API) and `dungeon_run` (runs a short async JavaScript body against the global `dg`:
`dg.workspace`, `dg.lsp`, `dg.code`, `dg.cli`, `dg.config`, `dg.debug`).

Turn it on (it is off by default, and only works in a trusted workspace):

1. Run **Dungeon: Enable AI Tools** (or set `dungeon.aiTools.enabled`, a user-level setting that a workspace cannot set).
2. Connect a client. Node.js 18 or newer must be on the `PATH`.
   - Claude Code: `claude mcp add dungeon -- node <extension folder>/mcp.js` (run **Dungeon: Copy MCP Configuration** to get the exact path).
   - Other clients: paste the JSON that **Dungeon: Copy MCP Configuration** copies into their MCP settings.
   - VS Code with `vscode.lm` MCP support (1.101+): agent mode finds the server by itself while AI tools are on.

Example scripts for `dungeon_run`:

```js
const symbols = await dg.lsp.symbols({ query: "parse" });
const where = await dg.lsp.definition({ file: symbols[0].file, line: symbols[0].line, column: symbols[0].column });
return { symbols, where };
```

```js
await dg.code.edit({ file: "src/main.dg", edits: [{ oldText: "print(\"hi\")", newText: "print(\"hello\")" }] });
const check = await dg.cli.check({ path: "src/main.dg" });
return { exitCode: check.exitCode, errors: await dg.lsp.diagnostics({ file: "src/main.dg" }) };
```

Debugging needs `dg build -g` output and a debugger extension (C/C++ `ms-vscode.cpptools` or CodeLLDB `vadimcn.vscode-lldb`);
without one `dg.debug.start` returns an error that names what to install.

`dg run`, `dg test` and the debugger run programs of your workspace with your own rights, and a tool can write those
programs. Turning this on therefore lets the connected tool run code on your machine, like giving it a terminal.

The methods themselves do not start anything except `dg` and the debugger (fixed commands and flags, no shell), touch files outside the open
workspace folders (symlinks and junctions are resolved), or change `dungeon.serverPath` / `dungeon.aiTools.enabled`.
The bridge uses a Windows named pipe or a Unix socket in a private folder, never TCP, so a client must run on the
machine of the extension host (not through Remote-SSH or WSL unless `mcp.js` runs there too).

Security notes:

- The editor listens on a local pipe. A random 32-byte token is written for each start to `~/.dg/editor/<id>.json`
  (owner-only permissions on Linux/macOS; on Windows the user profile ACL) and removed when AI tools stop. Whoever can read
  that file can drive the editor with the methods above, so enable it only on a machine and account you trust.
- The extension never evaluates code it receives: it only answers a fixed list of methods and validates every argument.
- The JavaScript of `dungeon_run` runs in a separate Node process of `mcp.js`, so it runs with the rights of the AI client
  that started `mcp.js`. Inside it a `node:vm` context has only `dg`, `console` and standard built-ins and the process is
  killed on timeout. `node:vm` is not a security boundary: code can climb out through the host functions. Where Node
  supports the permission model (`--permission`, Node 20+) the process is started with it, so file access is denied even
  after such an escape, but network, environment and other limits depend on your Node version. Treat model-written
  scripts like any other code the AI client could run itself.

## Build the extension yourself

In `editors/vscode` of the repository:

```sh
npm ci
npx @vscode/vsce package
code --install-extension dungeon-language-0.3.0.vsix
```

Tests: `node --test server.test.js ai.test.js` needs only Node.js. `host.test.js` runs inside a real VS Code with `dg` and the
C/C++ extension, on a folder holding `dg.toml` and the `src/main.dg` it expects (`twice(x)` called from line 5 of `main`):
`code <folder> --extensionDevelopmentPath=<this folder> --extensionTestsPath=<this folder>/host.test.js --user-data-dir=<empty folder>`.

If you installed an older copy whose publisher was `local`, remove it first, or two language servers run side by side:
`code --uninstall-extension local.dungeon-lang`.
