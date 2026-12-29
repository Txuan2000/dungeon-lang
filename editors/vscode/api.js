"use strict";

const fs = require("fs");
const path = require("path");
const { spawn, spawnSync } = require("child_process");
const packageJson = require("./package.json");

const BLOCKED_SETTINGS = new Set(["dungeon.serverPath", "dungeon.aiTools.enabled"]);
const OUTPUT_LIMIT = 200000;
const READ_LIMIT = 100000;
const CLI_FLAGS = {
    check: ["--deny-unsafe", "--json"],
    build: ["--release", "--deny-unsafe", "--verify", "--incremental", "-g", "--python"],
    run: ["--deny-unsafe"],
    test: [],
    verify: ["--json"],
    fmt: ["--check"],
    bindgen: []
};
const TARGET_COMMANDS = new Set(["check", "build", "run", "bindgen"]);

function fail(message) {
    throw new Error(message);
}

function params(value) {
    if (value === undefined) {
        return {};
    }
    if (typeof value !== "object" || value === null || Array.isArray(value)) {
        fail("parameters must be an object");
    }
    return value;
}

function text(p, name, optional) {
    const value = p[name];
    if (value === undefined && optional) {
        return undefined;
    }
    if (typeof value !== "string" || value.includes("\0")) {
        fail(`${name} must be a string`);
    }
    return value;
}

function integer(p, name, minimum, maximum, optional) {
    const value = p[name];
    if (value === undefined && optional) {
        return undefined;
    }
    if (!Number.isInteger(value) || value < minimum || value > maximum) {
        fail(`${name} must be an integer from ${minimum} to ${maximum}`);
    }
    return value;
}

function list(p, name, maximum) {
    const value = p[name];
    if (value === undefined) {
        return [];
    }
    if (!Array.isArray(value) || value.length > maximum) {
        fail(`${name} must be an array of at most ${maximum} items`);
    }
    return value;
}

function isInside(root, target) {
    const relative = path.relative(root, target);
    return relative === "" || (relative !== ".." && !relative.startsWith(".." + path.sep) && !path.isAbsolute(relative));
}

function escapeRegExp(value) {
    return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function tomlLiteral(value) {
    if (typeof value === "string") {
        return JSON.stringify(value);
    }
    if (typeof value === "boolean" || (typeof value === "number" && Number.isFinite(value))) {
        return String(value);
    }
    if (Array.isArray(value) && value.every((item) => typeof item === "string" || typeof item === "number")) {
        return `[${value.map(tomlLiteral).join(", ")}]`;
    }
    return fail("value must be a string, number, boolean or an array of strings and numbers");
}

function setTomlKey(source, table, key, literal) {
    if (!/^[A-Za-z0-9_.-]+$/.test(table) || !/^[A-Za-z0-9_-]+$/.test(key)) {
        fail("table and key may only contain letters, digits, _, - and . (table)");
    }
    const eol = source.includes("\r\n") ? "\r\n" : "\n";
    const lines = source.split(/\r?\n/);
    let start = -1;
    let end = lines.length;
    for (let index = 0; index < lines.length; index++) {
        if (!/^\s*\[/.test(lines[index])) {
            continue;
        }
        if (start >= 0) {
            end = index;
            break;
        }
        const header = /^\s*\[([^[\]]+)\]\s*(#.*)?$/.exec(lines[index]);
        if (header && header[1].trim() === table) {
            start = index;
        }
    }
    if (start < 0) {
        const body = source.replace(/(\r?\n)*$/, "");
        const lead = body === "" ? "" : body + eol + eol;
        return `${lead}[${table}]${eol}${key} = ${literal}${eol}`;
    }
    const keyLine = new RegExp(`^(\\s*${escapeRegExp(key)}\\s*=\\s*)(.*)$`);
    for (let index = start + 1; index < end; index++) {
        const match = keyLine.exec(lines[index]);
        if (!match) {
            continue;
        }
        if (/^\[[^\]]*$/.test(match[2].trim())) {
            fail(`${key} has a multi-line value; edit dg.toml by hand`);
        }
        const comment = /(\s+#[^"']*)$/.exec(match[2]);
        lines[index] = match[1] + literal + (comment ? comment[1] : "");
        return lines.join(eol);
    }
    let last = end - 1;
    while (last > start && lines[last].trim() === "") {
        last--;
    }
    lines.splice(last + 1, 0, `${key} = ${literal}`);
    return lines.join(eol);
}

function killTree(child) {
    if (process.platform === "win32") {
        spawnSync("taskkill", ["/pid", String(child.pid), "/T", "/F"], { windowsHide: true });
    } else {
        try {
            process.kill(-child.pid, "SIGKILL");
        } catch (error) {
            child.kill("SIGKILL");
        }
    }
}

function createApi(vscode, host) {
    const methods = Object.create(null);
    const fixes = new Map();
    let debugState = { state: "none" };
    let debugWaiters = [];
    let versionPromise;

    function roots() {
        return (vscode.workspace.workspaceFolders || []).map((folder) => fs.realpathSync.native(folder.uri.fsPath));
    }

    function resolvePath(input) {
        if (typeof input !== "string" || input === "" || input.includes("\0")) {
            fail("path must be a non-empty string");
        }
        const allowed = roots();
        if (allowed.length === 0) {
            fail("no workspace folder is open");
        }
        const full = path.resolve(allowed[0], input);
        let real;
        if (fs.lstatSync(full, { throwIfNoEntry: false })) {
            try {
                real = fs.realpathSync.native(full);
            } catch (error) {
                fail(`${input} is a link to a file that does not exist`);
            }
        } else {
            let parent;
            try {
                parent = fs.realpathSync.native(path.dirname(full));
            } catch (parentError) {
                fail(`the folder of ${input} does not exist`);
            }
            real = path.join(parent, path.basename(full));
        }
        if (!allowed.some((root) => isInside(root, real))) {
            fail(`${input} is outside the open workspace folders`);
        }
        return real;
    }

    function display(fsPath) {
        const root = roots().find((candidate) => isInside(candidate, fsPath));
        return (root ? path.relative(root, fsPath) : fsPath).split(path.sep).join("/");
    }

    function position(p) {
        return new vscode.Position(integer(p, "line", 1, 1e9) - 1, integer(p, "column", 1, 1e9) - 1);
    }

    function place(location) {
        const uri = location.targetUri || location.uri;
        const range = location.targetSelectionRange || location.targetRange || location.range;
        return {
            file: display(uri.fsPath),
            line: range.start.line + 1,
            column: range.start.character + 1,
            endLine: range.end.line + 1,
            endColumn: range.end.character + 1
        };
    }

    function openDocument(file) {
        return vscode.workspace.openTextDocument(vscode.Uri.file(file));
    }

    async function apply(edit) {
        for (const [uri] of edit.entries()) {
            resolvePath(uri.fsPath);
        }
        if (!(await vscode.workspace.applyEdit(edit))) {
            fail("the editor refused the edit");
        }
    }

    function flatten(items, container, out) {
        for (const item of items) {
            const range = item.selectionRange || item.location.range;
            out.push({
                name: item.name,
                kind: vscode.SymbolKind[item.kind],
                line: range.start.line + 1,
                column: range.start.character + 1,
                endLine: (item.range || item.location.range).end.line + 1,
                container: container || item.containerName || ""
            });
            if (item.children) {
                flatten(item.children, item.name, out);
            }
        }
        return out;
    }

    async function outlineOf(file) {
        const items = await vscode.commands.executeCommand("vscode.executeDocumentSymbolProvider", vscode.Uri.file(file));
        return flatten(items || [], "", []);
    }

    function dgVersion() {
        if (!versionPromise) {
            versionPromise = execute(["--version"], roots()[0], 20000).then((result) => result.stdout.trim(), () => "unknown");
        }
        return versionPromise;
    }

    function execute(args, cwd, timeoutMs) {
        const { command, options } = host.serverCommand(host.getServerPath(), process.platform, process.env.PATH || "");
        const shell = Boolean(options && options.shell);
        const argv = shell
            ? args.map((argument) => (/["%^&|<>!\r\n]/.test(argument) ? fail(`argument not allowed here: ${argument}`) : `"${argument}"`))
            : args;
        return new Promise((resolve, reject) => {
            const child = spawn(command, argv, {
                cwd,
                shell,
                windowsHide: true,
                detached: process.platform !== "win32",
                stdio: ["ignore", "pipe", "pipe"]
            });
            const output = { stdout: "", stderr: "" };
            let timedOut = false;
            const collect = (name) => (chunk) => {
                if (output[name].length < OUTPUT_LIMIT) {
                    output[name] += chunk.toString("utf8");
                    if (output[name].length >= OUTPUT_LIMIT) {
                        output[name] = output[name].slice(0, OUTPUT_LIMIT) + "\n[output truncated]";
                    }
                }
            };
            child.stdout.on("data", collect("stdout"));
            child.stderr.on("data", collect("stderr"));
            const timer = setTimeout(() => {
                timedOut = true;
                killTree(child);
            }, timeoutMs);
            child.on("error", (error) => {
                clearTimeout(timer);
                reject(error);
            });
            child.on("close", (exitCode) => {
                clearTimeout(timer);
                resolve({ exitCode, stdout: output.stdout, stderr: output.stderr, timedOut });
            });
        });
    }

    function cliMethod(command) {
        return async (raw) => {
            const p = params(raw);
            const argv = [command];
            for (const flag of list(p, "flags", 10)) {
                if (!CLI_FLAGS[command].includes(flag)) {
                    fail(`flag ${JSON.stringify(flag)} is not allowed for dg ${command}; allowed: ${CLI_FLAGS[command].join(" ") || "none"}`);
                }
                argv.push(flag);
            }
            const target = text(p, "target", true);
            if (target !== undefined) {
                if (!TARGET_COMMANDS.has(command) || !/^[A-Za-z0-9][A-Za-z0-9_.-]*$/.test(target)) {
                    fail(`target is not allowed for dg ${command} or has a bad name`);
                }
                argv.push("--target", target);
            }
            const out = text(p, "out", true);
            if (out !== undefined) {
                if (command !== "build") {
                    fail("out only applies to dg build");
                }
                argv.push("-o", resolvePath(out));
            }
            let cwd = roots()[0];
            const given = text(p, "path", true);
            if (given !== undefined) {
                const real = resolvePath(given);
                const isFolder = fs.existsSync(real) && fs.statSync(real).isDirectory();
                cwd = isFolder ? real : path.dirname(real);
                if (!isFolder || command === "fmt") {
                    argv.push(real);
                }
            } else if (command === "bindgen") {
                fail("bindgen needs path to a header");
            }
            const filter = text(p, "filter", true);
            if (filter !== undefined) {
                if (command !== "test" || given === undefined || !/^[\w:.]+$/.test(filter)) {
                    fail("filter needs dg test with a path and a plain test name");
                }
                argv.push(filter);
            }
            const args = list(p, "args", 50);
            if (args.length > 0) {
                if (command !== "run") {
                    fail("args only apply to dg run");
                }
                argv.push("--");
                for (const argument of args) {
                    if (typeof argument !== "string" || argument.length > 1000 || argument.includes("\0")) {
                        fail("args must be strings");
                    }
                    argv.push(argument);
                }
            }
            const timeoutMs = integer(p, "timeoutMs", 1000, 600000, true) || 120000;
            return execute(argv, cwd, timeoutMs);
        };
    }

    function spanOf(document, source, edit) {
        if (typeof edit !== "object" || edit === null) {
            fail("every edit must be an object");
        }
        if (edit.oldText !== undefined) {
            const oldText = text(edit, "oldText");
            const newText = text(edit, "newText");
            const index = source.indexOf(oldText);
            if (oldText === "" || index < 0) {
                fail(`oldText was not found: ${JSON.stringify(oldText.slice(0, 80))}`);
            }
            if (source.indexOf(oldText, index + 1) >= 0) {
                fail(`oldText is not unique: ${JSON.stringify(oldText.slice(0, 80))}`);
            }
            return { start: index, end: index + oldText.length, text: newText };
        }
        const bounds = [["startLine", "startColumn"], ["endLine", "endColumn"]].map(([lineName, columnName]) => {
            const where = new vscode.Position(integer(edit, lineName, 1, 1e9) - 1, integer(edit, columnName, 1, 1e9) - 1);
            const offset = document.offsetAt(where);
            const back = document.positionAt(offset);
            if (back.line !== where.line || back.character !== where.character) {
                fail(`${lineName}/${columnName} is outside the file`);
            }
            return offset;
        });
        if (bounds[1] < bounds[0]) {
            fail("an edit ends before it starts");
        }
        return { start: bounds[0], end: bounds[1], text: text(edit, "text") };
    }

    function diffEdit(document, next) {
        const previous = document.getText();
        let head = 0;
        while (head < previous.length && head < next.length && previous[head] === next[head]) {
            head++;
        }
        let tail = 0;
        while (tail < previous.length - head && tail < next.length - head && previous[previous.length - 1 - tail] === next[next.length - 1 - tail]) {
            tail++;
        }
        const edit = new vscode.WorkspaceEdit();
        edit.replace(
            document.uri,
            new vscode.Range(document.positionAt(head), document.positionAt(previous.length - tail)),
            next.slice(head, next.length - tail)
        );
        return edit;
    }

    function manifestFile(p) {
        const folder = text(p, "folder", true);
        const directory = folder === undefined ? roots()[0] : resolvePath(folder);
        if (!directory) {
            fail("no workspace folder is open");
        }
        return resolvePath(path.join(directory, "dg.toml"));
    }

    function writableSettings() {
        return Object.keys(packageJson.contributes.configuration.properties).filter((name) => !BLOCKED_SETTINGS.has(name));
    }

    function debuggerType() {
        const has = (id) => vscode.extensions.getExtension(id) !== undefined;
        if (has("ms-vscode.cpptools")) {
            return process.platform === "win32" ? "cppvsdbg" : "cppdbg";
        }
        if (has("vadimcn.vscode-lldb")) {
            return "lldb";
        }
        return fail("Debugging needs an installed debugger extension: C/C++ (ms-vscode.cpptools) or CodeLLDB (vadimcn.vscode-lldb)");
    }

    function setDebugState(next) {
        debugState = next;
        const waiting = debugWaiters;
        debugWaiters = [];
        waiting.forEach((resolve) => resolve());
    }

    function activeSession() {
        return vscode.debug.activeDebugSession || fail("there is no active debug session; use dg.debug.start");
    }

    async function threadId(session) {
        if (debugState.threadId !== undefined) {
            return debugState.threadId;
        }
        const { threads } = await session.customRequest("threads");
        return threads && threads.length > 0 ? threads[0].id : fail("the program has no threads yet");
    }

    async function frames(session) {
        const { stackFrames } = await session.customRequest("stackTrace", { threadId: await threadId(session), levels: 30 });
        return stackFrames || [];
    }

    function stepMethod(request) {
        return async () => {
            const session = activeSession();
            const id = await threadId(session);
            setDebugState({ state: "running", threadId: id });
            await session.customRequest(request, { threadId: id });
            return {};
        };
    }

    const subscriptions = [
        vscode.debug.registerDebugAdapterTrackerFactory("*", {
            createDebugAdapterTracker() {
                return {
                    onDidSendMessage(message) {
                        if (message.type !== "event") {
                            return;
                        }
                        if (message.event === "stopped") {
                            setDebugState({ state: "stopped", reason: message.body.reason, threadId: message.body.threadId });
                        } else if (message.event === "continued") {
                            setDebugState({ state: "running", threadId: message.body.threadId });
                        } else if (message.event === "terminated" || message.event === "exited") {
                            setDebugState({ state: "ended" });
                        }
                    }
                };
            }
        }),
        vscode.debug.onDidTerminateDebugSession(() => setDebugState({ state: "ended" }))
    ];

    Object.assign(methods, {
        "workspace.info": async () => ({
            folders: roots(),
            dgVersion: await dgVersion(),
            languageServer: host.languageServerState()
        }),
        "workspace.files": async (raw) => {
            const p = params(raw);
            const glob = text(p, "glob");
            if (glob.length > 200 || /(^|[\\/])\.\.([\\/]|$)/.test(glob) || /^([\\/]|[A-Za-z]:)/.test(glob)) {
                fail("glob must be relative to the workspace and contain no ..");
            }
            const max = integer(p, "max", 1, 500, true) || 200;
            const found = await vscode.workspace.findFiles(glob, "**/{node_modules,.git,target}/**", max);
            return found.map((uri) => display(uri.fsPath));
        },
        "workspace.read": async (raw) => {
            const p = params(raw);
            const document = await openDocument(resolvePath(text(p, "file")));
            const all = document.getText().split(/\r?\n/);
            const first = integer(p, "startLine", 1, 1e9, true) || 1;
            const last = integer(p, "endLine", first, 1e9, true) || all.length;
            const body = all.slice(first - 1, last).join("\n");
            return { text: body.slice(0, READ_LIMIT), lines: all.length, truncated: body.length > READ_LIMIT };
        },
        "lsp.outline": async (raw) => outlineOf(resolvePath(text(params(raw), "file"))),
        "lsp.symbols": async (raw) => {
            const p = params(raw);
            const query = text(p, "query").toLowerCase();
            const max = integer(p, "max", 1, 500, true) || 100;
            const files = await vscode.workspace.findFiles("**/*.{dg,dng}", "**/{node_modules,.git,target}/**", 300);
            const found = [];
            for (const uri of files) {
                for (const symbol of await outlineOf(resolvePath(uri.fsPath))) {
                    if (symbol.name.toLowerCase().includes(query)) {
                        found.push({ ...symbol, file: display(uri.fsPath) });
                    }
                }
                if (found.length >= max) {
                    break;
                }
            }
            return found.slice(0, max);
        },
        "lsp.definition": async (raw) => {
            const p = params(raw);
            const result = await vscode.commands.executeCommand("vscode.executeDefinitionProvider", vscode.Uri.file(resolvePath(text(p, "file"))), position(p));
            return (result || []).map(place);
        },
        "lsp.references": async (raw) => {
            const p = params(raw);
            const result = await vscode.commands.executeCommand("vscode.executeReferenceProvider", vscode.Uri.file(resolvePath(text(p, "file"))), position(p));
            return (result || []).slice(0, 500).map(place);
        },
        "lsp.hover": async (raw) => {
            const p = params(raw);
            const result = await vscode.commands.executeCommand("vscode.executeHoverProvider", vscode.Uri.file(resolvePath(text(p, "file"))), position(p));
            return (result || [])
                .flatMap((hover) => hover.contents)
                .map((part) => (typeof part === "string" ? part : part.value))
                .join("\n\n");
        },
        "lsp.completions": async (raw) => {
            const p = params(raw);
            const max = integer(p, "max", 1, 200, true) || 50;
            const result = await vscode.commands.executeCommand("vscode.executeCompletionItemProvider", vscode.Uri.file(resolvePath(text(p, "file"))), position(p));
            return ((result && result.items) || []).slice(0, max).map((item) => ({
                label: typeof item.label === "string" ? item.label : item.label.label,
                kind: vscode.CompletionItemKind[item.kind] || "",
                detail: item.detail || ""
            }));
        },
        "lsp.diagnostics": async (raw) => {
            const p = params(raw);
            const file = text(p, "file", true);
            let entries;
            if (file === undefined) {
                entries = vscode.languages.getDiagnostics();
            } else {
                const real = resolvePath(file);
                await openDocument(real);
                entries = [[vscode.Uri.file(real), vscode.languages.getDiagnostics(vscode.Uri.file(real))]];
            }
            const severity = ["Error", "Warning", "Information", "Hint"];
            return entries
                .flatMap(([uri, diagnostics]) => diagnostics.map((item) => ({
                    file: display(uri.fsPath),
                    line: item.range.start.line + 1,
                    column: item.range.start.character + 1,
                    severity: severity[item.severity],
                    message: item.message
                })))
                .slice(0, 500);
        },
        "code.edit": async (raw) => {
            const p = params(raw);
            const document = await openDocument(resolvePath(text(p, "file")));
            const source = document.getText();
            const spans = list(p, "edits", 1000).map((edit) => spanOf(document, source, edit)).sort((a, b) => a.start - b.start);
            if (spans.length === 0) {
                fail("edits must not be empty");
            }
            for (let index = 1; index < spans.length; index++) {
                if (spans[index].start < spans[index - 1].end || spans[index].start === spans[index - 1].start) {
                    fail("edits overlap");
                }
            }
            const edit = new vscode.WorkspaceEdit();
            for (const span of spans) {
                edit.replace(document.uri, new vscode.Range(document.positionAt(span.start), document.positionAt(span.end)), span.text);
            }
            await apply(edit);
            return { edits: spans.length };
        },
        "code.create": async (raw) => {
            const p = params(raw);
            const real = resolvePath(text(p, "file"));
            if (fs.existsSync(real)) {
                fail(`${display(real)} already exists; use code.edit`);
            }
            const edit = new vscode.WorkspaceEdit();
            const uri = vscode.Uri.file(real);
            edit.createFile(uri, { ignoreIfExists: false });
            edit.insert(uri, new vscode.Position(0, 0), text(p, "text"));
            await apply(edit);
            return { file: display(real) };
        },
        "code.format": async (raw) => {
            const document = await openDocument(resolvePath(text(params(raw), "file")));
            const edits = await vscode.commands.executeCommand("vscode.executeFormatDocumentProvider", document.uri, { tabSize: 4, insertSpaces: true });
            if (!edits || edits.length === 0) {
                return { changed: false };
            }
            const edit = new vscode.WorkspaceEdit();
            for (const item of edits) {
                edit.replace(document.uri, item.range, item.newText);
            }
            await apply(edit);
            return { changed: true };
        },
        "code.rename": async (raw) => {
            const p = params(raw);
            const newName = text(p, "newName");
            if (!/^[\p{L}_][\p{L}\p{N}_]*$/u.test(newName)) {
                fail("newName must be an identifier");
            }
            const edit = await vscode.commands.executeCommand("vscode.executeDocumentRenameProvider", vscode.Uri.file(resolvePath(text(p, "file"))), position(p), newName);
            if (!edit) {
                fail("nothing can be renamed at this position");
            }
            await apply(edit);
            return { files: edit.entries().length };
        },
        "code.fixes": async (raw) => {
            const p = params(raw);
            const document = await openDocument(resolvePath(text(p, "file")));
            const line = integer(p, "line", 1, document.lineCount);
            const actions = await vscode.commands.executeCommand("vscode.executeCodeActionProvider", document.uri, document.lineAt(line - 1).range);
            fixes.clear();
            (actions || []).filter((action) => action.edit).forEach((action, id) => fixes.set(id, action));
            return [...fixes].map(([id, action]) => ({ id, title: action.title }));
        },
        "code.applyFix": async (raw) => {
            const action = fixes.get(integer(params(raw), "id", 0, 1e6));
            if (!action) {
                fail("unknown fix id; call code.fixes first");
            }
            await apply(action.edit);
            return { files: action.edit.entries().length };
        },
        "code.save": async (raw) => {
            const document = await openDocument(resolvePath(text(params(raw), "file")));
            return { saved: await document.save() };
        },
        "config.manifest": async (raw) => {
            const file = manifestFile(params(raw));
            return { file: display(file), text: fs.readFileSync(file, "utf8").slice(0, READ_LIMIT) };
        },
        "config.setManifest": async (raw) => {
            const p = params(raw);
            const document = await openDocument(manifestFile(p));
            const next = setTomlKey(document.getText(), text(p, "table"), text(p, "key"), tomlLiteral(p.value));
            if (next === document.getText()) {
                return { changed: false };
            }
            await apply(diffEdit(document, next));
            await document.save();
            return { changed: true };
        },
        "config.settings": async () => {
            const configuration = vscode.workspace.getConfiguration("dungeon");
            return writableSettings().map((name) => ({ name, value: configuration.get(name.slice("dungeon.".length)) }));
        },
        "config.setSetting": async (raw) => {
            const p = params(raw);
            const name = text(p, "name");
            if (!writableSettings().includes(name)) {
                fail(`${name} cannot be changed by tools; allowed: ${writableSettings().join(", ")}`);
            }
            const schema = packageJson.contributes.configuration.properties[name];
            if (typeof p.value !== schema.type || (schema.enum && !schema.enum.includes(p.value))) {
                fail(`value does not fit the schema of ${name}`);
            }
            await vscode.workspace
                .getConfiguration("dungeon")
                .update(name.slice("dungeon.".length), p.value, vscode.ConfigurationTarget.Workspace);
            return { name };
        },
        "debug.breakpoints": async () => vscode.debug.breakpoints
            .filter((item) => item instanceof vscode.SourceBreakpoint)
            .map((item) => ({ file: display(item.location.uri.fsPath), line: item.location.range.start.line + 1 })),
        "debug.addBreakpoint": async (raw) => {
            const p = params(raw);
            const real = resolvePath(text(p, "file"));
            const line = integer(p, "line", 1, 1e9);
            vscode.debug.addBreakpoints([
                new vscode.SourceBreakpoint(new vscode.Location(vscode.Uri.file(real), new vscode.Position(line - 1, 0)))
            ]);
            return { file: display(real), line };
        },
        "debug.removeBreakpoint": async (raw) => {
            const p = params(raw);
            const real = resolvePath(text(p, "file"));
            const line = integer(p, "line", 1, 1e9);
            const doomed = vscode.debug.breakpoints.filter((item) => item instanceof vscode.SourceBreakpoint
                && path.resolve(item.location.uri.fsPath) === real
                && item.location.range.start.line === line - 1);
            vscode.debug.removeBreakpoints(doomed);
            return { removed: doomed.length };
        },
        "debug.start": async (raw) => {
            const p = params(raw);
            const program = resolvePath(text(p, "program"));
            if (!fs.existsSync(program) || !fs.statSync(program).isFile()) {
                fail(`${display(program)} does not exist; build it first with dg.cli.build({flags: ["-g"], out})`);
            }
            const args = list(p, "args", 50).map((argument) => (typeof argument === "string" ? argument : fail("args must be strings")));
            const type = debuggerType();
            const configuration = { type, request: "launch", name: "Dungeon", program, args, cwd: path.dirname(program) };
            if (type === "cppdbg") {
                configuration.MIMode = process.platform === "darwin" ? "lldb" : "gdb";
            }
            setDebugState({ state: "running" });
            if (!(await vscode.debug.startDebugging(vscode.workspace.workspaceFolders[0], configuration))) {
                fail("the debugger did not start");
            }
            return { type };
        },
        "debug.stop": async () => {
            const session = vscode.debug.activeDebugSession;
            if (session) {
                await vscode.debug.stopDebugging(session);
            }
            return { stopped: Boolean(session) };
        },
        "debug.waitForStop": async (raw) => {
            const timeoutMs = integer(params(raw), "timeoutMs", 100, 60000, true) || 15000;
            if (debugState.state === "running") {
                await new Promise((resolve) => {
                    debugWaiters.push(resolve);
                    setTimeout(resolve, timeoutMs).unref();
                });
            }
            return { state: debugState.state, reason: debugState.reason };
        },
        "debug.continue": stepMethod("continue"),
        "debug.stepOver": stepMethod("next"),
        "debug.stepInto": stepMethod("stepIn"),
        "debug.stepOut": stepMethod("stepOut"),
        "debug.stack": async () => (await frames(activeSession())).map((frame) => ({
            id: frame.id,
            name: frame.name,
            file: frame.source && frame.source.path,
            line: frame.line
        })),
        "debug.variables": async (raw) => {
            const session = activeSession();
            const p = params(raw);
            const frameId = integer(p, "frameId", 0, 1e9, true) ?? (await frames(session))[0].id;
            const { scopes } = await session.customRequest("scopes", { frameId });
            const result = [];
            for (const scope of scopes.slice(0, 4)) {
                const { variables } = await session.customRequest("variables", { variablesReference: scope.variablesReference });
                for (const item of variables.slice(0, 100)) {
                    result.push({ scope: scope.name, name: item.name, value: item.value, type: item.type });
                }
            }
            return result;
        },
        "debug.evaluate": async (raw) => {
            const p = params(raw);
            const session = activeSession();
            const frameId = integer(p, "frameId", 0, 1e9, true) ?? (await frames(session))[0].id;
            const { result, type } = await session.customRequest("evaluate", { expression: text(p, "expression"), frameId, context: "repl" });
            return { result, type };
        }
    });

    for (const command of Object.keys(CLI_FLAGS)) {
        methods[`cli.${command}`] = cliMethod(command);
    }

    return { methods, dispose: () => subscriptions.forEach((item) => item.dispose()) };
}

module.exports = { createApi, setTomlKey, isInside };
