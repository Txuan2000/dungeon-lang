"use strict";

const position = "file: string, line: number, column: number";

const declarations = [
    ["workspace.info", "info(): Promise<{folders: string[], dgVersion: string, languageServer: string}>", "Open folders, compiler version and language server state."],
    ["workspace.files", "files(p: {glob: string, max?: number}): Promise<string[]>", "Files matching a glob relative to the workspace (max 500)."],
    ["workspace.read", "read(p: {file: string, startLine?: number, endLine?: number}): Promise<{text: string, lines: number, truncated: boolean}>", "Read a file or a 1-based inclusive line range."],
    ["lsp.symbols", "symbols(p: {query: string, max?: number}): Promise<Symbol[]>", "Find symbols by name in the workspace files (built from outlines)."],
    ["lsp.outline", "outline(p: {file: string}): Promise<Symbol[]>", "Symbols of one file. Symbol = {name, kind, line, column, endLine, container}."],
    ["lsp.definition", `definition(p: {${position}}): Promise<Place[]>`, "Definition locations. Place = {file, line, column, endLine, endColumn}."],
    ["lsp.references", `references(p: {${position}}): Promise<Place[]>`, "All references of the symbol at a position."],
    ["lsp.hover", `hover(p: {${position}}): Promise<string>`, "Hover text (type and docs) at a position."],
    ["lsp.completions", `completions(p: {${position}, max?: number}): Promise<{label: string, kind: string, detail: string}[]>`, "Completion items at a position."],
    ["lsp.diagnostics", "diagnostics(p?: {file?: string}): Promise<{file: string, line: number, column: number, severity: string, message: string}[]>", "Errors and warnings of one file or of all files."],
    ["code.edit", "edit(p: {file: string, edits: ({startLine, startColumn, endLine, endColumn, text} | {oldText: string, newText: string})[]}): Promise<{edits: number}>", "Edit through the editor (undoable). oldText must occur exactly once; overlapping edits are refused."],
    ["code.create", "create(p: {file: string, text: string}): Promise<{file: string}>", "Create a new file; refuses to overwrite."],
    ["code.format", "format(p: {file: string}): Promise<{changed: boolean}>", "Format a file with the language server."],
    ["code.rename", `rename(p: {${position}, newName: string}): Promise<{files: number}>`, "Rename a symbol in every file."],
    ["code.fixes", "fixes(p: {file: string, line: number}): Promise<{id: number, title: string}[]>", "Quick fixes available on a line."],
    ["code.applyFix", "applyFix(p: {id: number}): Promise<{files: number}>", "Apply a fix returned by the last fixes call."],
    ["code.save", "save(p: {file: string}): Promise<{saved: boolean}>", "Save a file to disk."],
    ["cli.check", "check(p?: CliArgs): Promise<CliResult>", "dg check. CliArgs = {path?, flags?: string[], target?, out?, args?, filter?, timeoutMs?}; flags per command: check --deny-unsafe --json; build --release --deny-unsafe --verify --incremental -g --python; run --deny-unsafe; verify --json; fmt --check; bindgen none. CliResult = {exitCode, stdout, stderr, timedOut}."],
    ["cli.build", "build(p?: CliArgs): Promise<CliResult>", "dg build. out is the output file (inside the workspace)."],
    ["cli.run", "run(p?: CliArgs): Promise<CliResult>", "dg run; args are passed to the program after --."],
    ["cli.test", "test(p?: CliArgs): Promise<CliResult>", "dg test; filter selects test names."],
    ["cli.verify", "verify(p?: CliArgs): Promise<CliResult>", "dg verify: prove contracts."],
    ["cli.fmt", "fmt(p?: CliArgs): Promise<CliResult>", "dg fmt on a file or folder."],
    ["cli.bindgen", "bindgen(p: CliArgs): Promise<CliResult>", "dg bindgen header.h: print Dungeon bindings for a C header."],
    ["config.manifest", "manifest(p?: {folder?: string}): Promise<{file: string, text: string}>", "Read dg.toml."],
    ["config.setManifest", "setManifest(p: {table: string, key: string, value: string | number | boolean | string[], folder?: string}): Promise<{changed: boolean}>", "Set one key of dg.toml, keeping every other line."],
    ["config.settings", "settings(): Promise<{name: string, value: any}[]>", "Readable dungeon.* settings that tools may change."],
    ["config.setSetting", "setSetting(p: {name: string, value: any}): Promise<{name: string}>", "Change a workspace setting (never dungeon.serverPath or dungeon.aiTools.enabled)."],
    ["debug.breakpoints", "breakpoints(): Promise<{file: string, line: number}[]>", "List line breakpoints."],
    ["debug.addBreakpoint", "addBreakpoint(p: {file: string, line: number}): Promise<{file: string, line: number}>", "Add a line breakpoint."],
    ["debug.removeBreakpoint", "removeBreakpoint(p: {file: string, line: number}): Promise<{removed: number}>", "Remove breakpoints of a line."],
    ["debug.start", "start(p: {program: string, args?: string[]}): Promise<{type: string}>", "Start debugging a program built with cli.build({flags:['-g']}). Needs cpptools (cppvsdbg/cppdbg) or CodeLLDB."],
    ["debug.stop", "stop(): Promise<{stopped: boolean}>", "Stop the debug session."],
    ["debug.waitForStop", "waitForStop(p?: {timeoutMs?: number}): Promise<{state: 'stopped' | 'running' | 'ended', reason?: string}>", "Wait until the program stops at a breakpoint or ends."],
    ["debug.continue", "continue(): Promise<{}>", "Resume the program."],
    ["debug.stepOver", "stepOver(): Promise<{}>", "Step over."],
    ["debug.stepInto", "stepInto(): Promise<{}>", "Step into."],
    ["debug.stepOut", "stepOut(): Promise<{}>", "Step out."],
    ["debug.stack", "stack(): Promise<{id: number, name: string, file?: string, line: number}[]>", "Call stack of the stopped thread."],
    ["debug.variables", "variables(p?: {frameId?: number}): Promise<{scope: string, name: string, value: string, type?: string}[]>", "Variables of a stack frame (default top)."],
    ["debug.evaluate", "evaluate(p: {expression: string, frameId?: number}): Promise<{result: string, type?: string}>", "Evaluate an expression in the debugger."]
].map(([name, signature, description]) => ({ name, signature, description }));

function describe(query) {
    const needle = (query || "").toLowerCase();
    return declarations
        .filter((item) => !needle || `${item.name} ${item.description}`.toLowerCase().includes(needle))
        .map((item) => `dg.${item.name.split(".")[0]}.${item.signature}\n    // ${item.description}`)
        .join("\n");
}

module.exports = { declarations, describe };
