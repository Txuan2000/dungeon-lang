"use strict";

const assert = require("assert");
const fs = require("fs");
const net = require("net");
const os = require("os");
const path = require("path");
const { spawn, spawnSync } = require("child_process");
const test = require("node:test");
const { createApi, setTomlKey } = require("./api");
const { createBridge, registryDirectory, MAX_CONNECTIONS, MAX_LINE } = require("./bridge");
const { declarations } = require("./declarations");
const { listEditors, connect } = require("./mcp");
const { serverCommand } = require("./server");
const { setupAiTools } = require("./aiTools");

class Position {
    constructor(line, character) {
        this.line = line;
        this.character = character;
    }
}

class Range {
    constructor(start, end, endLine, endCharacter) {
        if (typeof start === "number") {
            this.start = new Position(start, end);
            this.end = new Position(endLine, endCharacter);
        } else {
            this.start = start;
            this.end = end;
        }
    }
}

class WorkspaceEdit {
    constructor() {
        this.operations = [];
    }
    replace(uri, range, newText) {
        this.operations.push({ kind: "replace", uri, range, newText });
    }
    insert(uri, where, newText) {
        this.operations.push({ kind: "replace", uri, range: new Range(where, where), newText });
    }
    createFile(uri) {
        this.operations.push({ kind: "create", uri });
    }
    entries() {
        return this.operations.map((operation) => [operation.uri, operation]);
    }
}

function documentOf(file) {
    const text = () => fs.readFileSync(file, "utf8");
    const starts = () => {
        const result = [0];
        [...text()].forEach((character, index) => character === "\n" && result.push(index + 1));
        return result;
    };
    return {
        uri: { fsPath: file },
        getText: text,
        get lineCount() {
            return starts().length;
        },
        lineAt: (line) => ({ range: new Range(line, 0, line, 0) }),
        offsetAt(where) {
            const lines = starts();
            return Math.min(lines[Math.min(where.line, lines.length - 1)] + where.character, text().length);
        },
        positionAt(offset) {
            const lines = starts();
            let line = 0;
            while (line + 1 < lines.length && lines[line + 1] <= offset) {
                line++;
            }
            return new Position(line, offset - lines[line]);
        },
        save: async () => true
    };
}

function fakeVscode(root, overrides = {}) {
    const settings = {};
    const listeners = [];
    const commands = {};
    const vscode = {
        Position,
        Range,
        WorkspaceEdit,
        Uri: { file: (fsPath) => ({ fsPath }) },
        EventEmitter: class {
            event = () => ({ dispose() {} });
            fire() {}
            dispose() {}
        },
        SymbolKind: { 11: "Function" },
        CompletionItemKind: {},
        ConfigurationTarget: { Global: 1, Workspace: 2 },
        SourceBreakpoint: class {},
        Location: class {},
        extensions: { getExtension: () => undefined },
        window: { showErrorMessage: () => Promise.resolve(), showInformationMessage: () => Promise.resolve() },
        env: { clipboard: { written: "", writeText(value) { this.written = value; return Promise.resolve(); } } },
        debug: {
            breakpoints: [],
            registerDebugAdapterTrackerFactory: () => ({ dispose() {} }),
            onDidTerminateDebugSession: () => ({ dispose() {} })
        },
        languages: { getDiagnostics: () => [] },
        commands: {
            registerCommand(name, handler) {
                commands[name] = handler;
                return { dispose() {} };
            },
            executeCommand: async (name, uri) => {
                if (name === "vscode.executeDocumentSymbolProvider") {
                    return [{ name: path.basename(uri.fsPath), kind: 11, range: new Range(0, 0, 1, 0), selectionRange: new Range(0, 3, 0, 8), children: [] }];
                }
                return [];
            }
        },
        workspace: {
            isTrusted: true,
            workspaceFolders: [{ uri: { fsPath: root } }],
            getConfiguration: () => ({
                get: (name, fallback) => (name in settings ? settings[name] : fallback),
                update: async (name, value) => {
                    settings[name] = value;
                    listeners.forEach((listener) => listener({ affectsConfiguration: (key) => key === `dungeon.${name}` }));
                }
            }),
            onDidChangeConfiguration: (listener) => {
                listeners.push(listener);
                return { dispose() {} };
            },
            onDidChangeWorkspaceFolders: () => ({ dispose() {} }),
            onDidGrantWorkspaceTrust: () => ({ dispose() {} }),
            openTextDocument: async (uri) => documentOf(uri.fsPath),
            findFiles: async () => fs.readdirSync(root).filter((name) => /\.dg$/.test(name)).map((name) => ({ fsPath: path.join(root, name) })),
            applyEdit: async (edit) => {
                for (const operation of edit.operations.filter((item) => item.kind === "create")) {
                    fs.writeFileSync(operation.uri.fsPath, "", { flag: "wx" });
                }
                const replacements = edit.operations.filter((item) => item.kind === "replace");
                for (const file of new Set(replacements.map((item) => item.uri.fsPath))) {
                    const document = documentOf(file);
                    let content = document.getText();
                    const own = replacements
                        .filter((item) => item.uri.fsPath === file)
                        .map((item) => ({ start: document.offsetAt(item.range.start), end: document.offsetAt(item.range.end), text: item.newText }))
                        .sort((a, b) => b.start - a.start);
                    for (const item of own) {
                        content = content.slice(0, item.start) + item.text + content.slice(item.end);
                    }
                    fs.writeFileSync(file, content);
                }
                return true;
            }
        },
        ...overrides
    };
    vscode.runCommand = (name) => commands[name]();
    vscode.settings = settings;
    return vscode;
}

function scratch(t) {
    const base = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), "dungeon-ai-test-")));
    t.cleanups = [];
    t.after(async () => {
        for (const cleanup of t.cleanups.reverse()) { await cleanup(); }
        await fs.promises.rm(base, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
    });
    const root = path.join(base, "project");
    fs.mkdirSync(path.join(root, "src"), { recursive: true });
    fs.mkdirSync(path.join(base, "outside"));
    fs.writeFileSync(path.join(base, "outside", "secret.txt"), "secret");
    fs.writeFileSync(path.join(root, "dg.toml"), "[package]\r\nname = \"demo\"  # keep me\r\nversion = \"0.1.0\"\r\n\r\n[deps]\r\n");
    fs.writeFileSync(path.join(root, "src", "main.dg"), "fn main():\n    print(\"hi\")\n");
    fs.writeFileSync(path.join(root, "notes.txt"), "one\ntwo\ntwo\nthree\n");
    return { base, root, home: path.join(base, "home") };
}

function makeApi(t, extra) {
    const dirs = scratch(t);
    const vscode = fakeVscode(dirs.root, extra);
    const host = { serverCommand, getServerPath: () => "dg", languageServerState: () => "running" };
    const api = createApi(vscode, host);
    return { ...dirs, vscode, api, call: (name, params) => api.methods[name](params) };
}

async function startBridge(t, setup) {
    const bridge = createBridge({ vscode: setup.vscode, methods: setup.api.methods, home: setup.home });
    await bridge.start();
    t.after(() => bridge.stop());
    const directory = registryDirectory(setup.home);
    const [file] = fs.readdirSync(directory);
    return { bridge, entry: JSON.parse(fs.readFileSync(path.join(directory, file), "utf8")), directory, file };
}

function talk(entry, lines) {
    return new Promise((resolve) => {
        const socket = net.connect(entry.pipe);
        let received = "";
        socket.setEncoding("utf8");
        socket.on("connect", () => lines.forEach((line) => socket.write(line + "\n")));
        socket.on("data", (chunk) => (received += chunk));
        socket.on("error", () => {});
        socket.on("close", () => resolve(received));
        setTimeout(() => socket.destroy(), 1500).unref();
    });
}

test("every declared method is implemented and nothing else is", (t) => {
    const { api } = makeApi(t);
    assert.deepStrictEqual(Object.keys(api.methods).sort(), declarations.map((item) => item.name).sort());
});

test("a connection with a wrong token gets nothing and is closed", async (t) => {
    const setup = makeApi(t);
    const { entry } = await startBridge(t, setup);
    assert.strictEqual(await talk(entry, [JSON.stringify({ token: "wrong" }), JSON.stringify({ id: 1, method: "workspace.info" })]), "");
    assert.strictEqual(await talk(entry, [JSON.stringify({ id: 1, method: "workspace.info" })]), "");
});

test("the registry file names the pipe and the token, and stop removes it", async (t) => {
    const setup = makeApi(t);
    const { bridge, entry, directory, file } = await startBridge(t, setup);
    assert.match(entry.token, /^[0-9a-f]{64}$/);
    assert.strictEqual(entry.pid, process.pid);
    assert.deepStrictEqual(entry.folders, [setup.root]);
    if (process.platform === "win32") {
        assert.match(entry.pipe, /^\\\\\.\\pipe\\dungeon-[0-9a-f]+$/);
    } else {
        assert.strictEqual(fs.statSync(path.join(directory, file)).mode & 0o777, 0o600);
        assert.strictEqual(fs.statSync(directory).mode & 0o777, 0o700);
    }
    bridge.stop();
    assert.deepStrictEqual(fs.readdirSync(directory), []);
});

test("it does not start in an untrusted workspace", async (t) => {
    const setup = makeApi(t);
    setup.vscode.workspace.isTrusted = false;
    const bridge = createBridge({ vscode: setup.vscode, methods: setup.api.methods, home: setup.home });
    await assert.rejects(bridge.start(), /trusted/);
    assert.strictEqual(bridge.running, false);
});

test("malformed, unknown and oversized messages are answered or dropped", async (t) => {
    const setup = makeApi(t);
    const { entry } = await startBridge(t, setup);
    const auth = JSON.stringify({ token: entry.token });
    const unknown = await talk(entry, [auth, JSON.stringify({ id: 7, method: "constructor" }), JSON.stringify({ id: 8, method: "workspace.read", params: { file: 5 } })]);
    const replies = unknown.trim().split("\n").map((line) => JSON.parse(line));
    assert.strictEqual(replies[0].ok, true);
    assert.match(replies[1].error.message, /unknown method/);
    assert.strictEqual(replies[1].id, 7);
    assert.match(replies[2].error.message, /file must be a string/);
    assert.match(await talk(entry, [auth, "{not json"]), /invalid JSON/);
    const closed = await talk(entry, [auth, "x".repeat(MAX_LINE + 10)]);
    assert.strictEqual(closed.trim().split("\n").length, 1);
});

test("a partial line is completed by the next chunk", async (t) => {
    const setup = makeApi(t);
    const { entry } = await startBridge(t, setup);
    const text = await new Promise((resolve) => {
        const socket = net.connect(entry.pipe);
        let received = "";
        socket.setEncoding("utf8");
        socket.on("data", (chunk) => (received += chunk));
        socket.on("connect", () => {
            const line = JSON.stringify({ token: entry.token }) + "\n";
            socket.write(line.slice(0, 5));
            setTimeout(() => socket.write(line.slice(5)), 50);
        });
        setTimeout(() => { socket.destroy(); resolve(received); }, 600);
    });
    assert.strictEqual(JSON.parse(text).ok, true);
});

test("too many connections are refused", async (t) => {
    const setup = makeApi(t);
    const { entry } = await startBridge(t, setup);
    const sockets = [];
    for (let index = 0; index < MAX_CONNECTIONS; index++) {
        sockets.push(await new Promise((resolve) => {
            const socket = net.connect(entry.pipe, () => resolve(socket));
            socket.on("error", () => {});
        }));
    }
    t.after(() => sockets.forEach((socket) => socket.destroy()));
    const closed = await new Promise((resolve) => {
        const extra = net.connect(entry.pipe);
        extra.on("error", () => {});
        extra.on("close", () => resolve(true));
        setTimeout(() => resolve(false), 1500).unref();
    });
    assert.strictEqual(closed, true);
});

test("paths that leave the workspace are refused", async (t) => {
    const { call, base, root } = makeApi(t);
    await assert.rejects(call("workspace.read", { file: "../outside/secret.txt" }), /outside the open workspace/);
    await assert.rejects(call("workspace.read", { file: path.join(base, "outside", "secret.txt") }), /outside the open workspace/);
    await assert.rejects(call("code.create", { file: "../evil.txt", text: "x" }), /outside the open workspace/);
    await assert.rejects(call("workspace.files", { glob: "../**" }), /glob/);
    await assert.rejects(call("cli.check", { path: "../outside" }), /outside the open workspace/);
    await assert.rejects(call("cli.build", { path: "src/main.dg", out: path.join(base, "evil.exe") }), /outside the open workspace/);
    assert.strictEqual((await call("workspace.read", { file: path.join(root, "notes.txt") })).lines, 5);
});

test("a symlink or junction that points outside is refused, for files and for new files", async (t) => {
    const { call, base, root } = makeApi(t);
    fs.symlinkSync(path.join(base, "outside"), path.join(root, "link"), process.platform === "win32" ? "junction" : "dir");
    await assert.rejects(call("workspace.read", { file: "link/secret.txt" }), /outside the open workspace/);
    await assert.rejects(call("code.create", { file: "link/new.txt", text: "x" }), /outside the open workspace/);
    assert.strictEqual(fs.existsSync(path.join(base, "outside", "new.txt")), false);
    fs.symlinkSync(path.join(base, "nowhere"), path.join(root, "dangling"), process.platform === "win32" ? "junction" : "file");
    await assert.rejects(call("code.create", { file: "dangling", text: "x" }), /a link to a file that does not exist/);
});

test("dg flags outside the allow-list are refused before anything starts", async (t) => {
    const { call } = makeApi(t);
    await assert.rejects(call("cli.check", { flags: ["--json", "--exec=calc"] }), /not allowed/);
    await assert.rejects(call("cli.run", { flags: ["--release"] }), /not allowed/);
    await assert.rejects(call("cli.check", { target: "x --foo" }), /bad name/);
    await assert.rejects(call("cli.check", { args: ["a"] }), /only apply to dg run/);
    await assert.rejects(call("cli.test", { filter: "a;b", path: "src/main.dg" }), /plain test name/);
    await assert.rejects(call("cli.bindgen", {}), /needs path/);
});

test("dungeon.serverPath and dungeon.aiTools.enabled cannot be changed by a tool", async (t) => {
    const { call, vscode } = makeApi(t);
    await assert.rejects(call("config.setSetting", { name: "dungeon.serverPath", value: "calc.exe" }), /cannot be changed/);
    await assert.rejects(call("config.setSetting", { name: "dungeon.aiTools.enabled", value: true }), /cannot be changed/);
    await assert.rejects(call("config.setSetting", { name: "dungeon.trace.server", value: "loud" }), /schema/);
    await call("config.setSetting", { name: "dungeon.trace.server", value: "messages" });
    assert.strictEqual(vscode.settings["trace.server"], "messages");
    const names = (await call("config.settings")).map((item) => item.name);
    assert.deepStrictEqual(names, ["dungeon.trace.server"]);
});

test("edit refuses non-unique text, overlaps and bad positions, and applies good edits", async (t) => {
    const { call, root } = makeApi(t);
    const file = path.join(root, "notes.txt");
    await assert.rejects(call("code.edit", { file: "notes.txt", edits: [{ oldText: "two", newText: "2" }] }), /not unique/);
    await assert.rejects(call("code.edit", { file: "notes.txt", edits: [{ oldText: "zzz", newText: "2" }] }), /not found/);
    await assert.rejects(call("code.edit", { file: "notes.txt", edits: [{ oldText: "one\ntwo", newText: "1" }, { oldText: "two\ntwo", newText: "2" }] }), /not unique|overlap/);
    await assert.rejects(call("code.edit", { file: "notes.txt", edits: [{ startLine: 1, startColumn: 1, endLine: 1, endColumn: 3, text: "A" }, { startLine: 1, startColumn: 2, endLine: 1, endColumn: 4, text: "B" }] }), /overlap/);
    await assert.rejects(call("code.edit", { file: "notes.txt", edits: [{ startLine: 99, startColumn: 1, endLine: 99, endColumn: 1, text: "" }] }), /outside the file/);
    assert.strictEqual(fs.readFileSync(file, "utf8"), "one\ntwo\ntwo\nthree\n");
    await call("code.edit", { file: "notes.txt", edits: [{ oldText: "three", newText: "3" }, { startLine: 1, startColumn: 1, endLine: 1, endColumn: 4, text: "1" }] });
    assert.strictEqual(fs.readFileSync(file, "utf8"), "1\ntwo\ntwo\n3\n");
});

test("create refuses to overwrite and writes a new file", async (t) => {
    const { call, root } = makeApi(t);
    await assert.rejects(call("code.create", { file: "notes.txt", text: "x" }), /already exists/);
    await call("code.create", { file: "src/new.dg", text: "fn f():\n    pass\n" });
    assert.strictEqual(fs.readFileSync(path.join(root, "src", "new.dg"), "utf8"), "fn f():\n    pass\n");
});

test("the manifest edit keeps every other line", () => {
    const source = "[package]\r\nname = \"demo\"  # keep me\r\nversion = \"0.1.0\"\r\n\r\n[deps]\r\njson = \"1.2\"\r\n";
    assert.strictEqual(
        setTomlKey(source, "package", "version", '"0.2.0"'),
        source.replace('"0.1.0"', '"0.2.0"')
    );
    assert.strictEqual(setTomlKey(source, "package", "name", '"x"'), source.replace('"demo"', '"x"'));
    assert.strictEqual(setTomlKey(source, "package", "edition", '"2026"'), source.replace('version = "0.1.0"\r\n', 'version = "0.1.0"\r\nedition = "2026"\r\n'));
    assert.strictEqual(setTomlKey(source, "deps", "http", '"2"'), source.replace('json = "1.2"\r\n', 'json = "1.2"\r\nhttp = "2"\r\n'));
    assert.strictEqual(setTomlKey(source, "c-deps.raylib", "url", '"u"'), `${source}\r\n[c-deps.raylib]\r\nurl = "u"\r\n`);
    assert.throws(() => setTomlKey(source, "package", "a b", "1"), /may only contain/);
});

test("config.setManifest edits dg.toml through the editor", async (t) => {
    const { call, root } = makeApi(t);
    const before = fs.readFileSync(path.join(root, "dg.toml"), "utf8");
    assert.deepStrictEqual(await call("config.setManifest", { table: "package", key: "version", value: "0.9.0" }), { changed: true });
    assert.strictEqual(fs.readFileSync(path.join(root, "dg.toml"), "utf8"), before.replace('"0.1.0"', '"0.9.0"'));
    assert.match((await call("config.manifest")).text, /name = "demo"  # keep me/);
    await assert.rejects(call("config.setManifest", { table: "package", key: "x", value: { a: 1 } }), /value must be/);
});

test("symbols are built from outlines and filtered", async (t) => {
    const { call, root } = makeApi(t);
    fs.writeFileSync(path.join(root, "alpha.dg"), "fn alpha():\n    pass\n");
    fs.writeFileSync(path.join(root, "beta.dg"), "fn beta():\n    pass\n");
    const found = await call("lsp.symbols", { query: "ALP" });
    assert.deepStrictEqual(found.map((item) => [item.name, item.file, item.line, item.column, item.kind]), [["alpha.dg", "alpha.dg", 1, 4, "Function"]]);
});

test("a real dg check runs through the API", async (t) => {
    const { call, root } = makeApi(t);
    const result = await call("cli.check", { path: "src/main.dg" });
    assert.strictEqual(result.exitCode, 0, result.stdout + result.stderr);
    fs.writeFileSync(path.join(root, "src", "bad.dg"), "fn main():\n    let x: i32 = \"s\"\n");
    const broken = await call("cli.check", { path: "src/bad.dg", flags: ["--json"] });
    assert.notStrictEqual(broken.exitCode, 0);
    assert.strictEqual(broken.timedOut, false);
    assert.match((await call("workspace.info")).dgVersion, /^dg /);
});

function client(t, setup, entryHome) {
    const child = spawn(process.execPath, [path.join(__dirname, "mcp.js")], {
        cwd: setup.root,
        env: { ...process.env, USERPROFILE: entryHome, HOME: entryHome },
        stdio: ["pipe", "pipe", "ignore"]
    });
    const waiting = new Map();
    let buffer = "";
    let nextId = 1;
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
        buffer += chunk;
        let newline;
        while ((newline = buffer.indexOf("\n")) >= 0) {
            const message = JSON.parse(buffer.slice(0, newline));
            buffer = buffer.slice(newline + 1);
            (waiting.get(message.id) || (() => {}))(message);
        }
    });
    const gone = new Promise((resolve) => child.once("exit", resolve));
    t.cleanups.push(() => { child.kill(); return gone; });
    return {
        child,
        send: (message) => child.stdin.write(JSON.stringify(message) + "\n"),
        request(method, params) {
            const id = nextId++;
            return new Promise((resolve) => {
                waiting.set(id, resolve);
                child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
            });
        }
    };
}

test("mcp.js: handshake, both tools, loop kill, sandbox, API calls, real dg check", async (t) => {
    const setup = makeApi(t);
    await startBridge(t, setup);
    const mcp = client(t, setup, setup.home);

    const hello = await mcp.request("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "t", version: "1" } });
    assert.strictEqual(hello.result.protocolVersion, "2025-06-18");
    assert.deepStrictEqual(hello.result.capabilities, { tools: {} });
    mcp.send({ jsonrpc: "2.0", method: "notifications/initialized" });
    assert.deepStrictEqual((await mcp.request("ping")).result, {});
    const listed = await mcp.request("tools/list");
    assert.deepStrictEqual(listed.result.tools.map((tool) => tool.name), ["dungeon_api", "dungeon_run"]);
    assert.strictEqual((await mcp.request("nope")).error.code, -32601);
    assert.strictEqual((await mcp.request("tools/call", { name: "nope", arguments: {} })).error.code, -32602);

    const api = await mcp.request("tools/call", { name: "dungeon_api", arguments: { query: "breakpoint" } });
    assert.match(api.result.content[0].text, /dg\.debug\.addBreakpoint/);
    assert.doesNotMatch(api.result.content[0].text, /dg\.lsp/);

    const run = (code, timeoutMs) => mcp.request("tools/call", { name: "dungeon_run", arguments: { code, timeoutMs } });
    const ok = await run('console.log("hello", 1); const i = await dg.workspace.info(); return {folders: i.folders.length, ls: i.languageServer};');
    assert.strictEqual(ok.result.isError, undefined);
    assert.match(ok.result.content[0].text, /hello 1/);
    assert.match(ok.result.content[0].text, /result: \{"folders":1,"ls":"running"\}/);

    const check = await run('const r = await dg.cli.check({path: "src/main.dg"}); return r.exitCode;');
    assert.match(check.result.content[0].text, /result: 0$/);

    const denied = await run('await dg.code.edit({file: "../outside/secret.txt", edits: [{oldText: "s", newText: "x"}]})');
    assert.strictEqual(denied.result.isError, true);
    assert.match(denied.result.content[0].text, /outside the open workspace/);

    const bare = await run("return [typeof require, typeof process, typeof fetch, typeof module]");
    assert.match(bare.result.content[0].text, /\["undefined","undefined","undefined","undefined"\]/);

    const started = Date.now();
    const loop = await run("while (true) {}", 1500);
    assert.strictEqual(loop.result.isError, true);
    assert.match(loop.result.content[0].text, /ran longer|Script execution timed out/);
    assert.ok(Date.now() - started < 8000);

    const asyncLoop = await run("await new Promise(() => {})", 1000);
    assert.match(asyncLoop.result.content[0].text, /ran longer/);

    const huge = await run('return "x".repeat(500000)');
    assert.ok(huge.result.content[0].text.length < 101000);

    const badTimeout = await run("return 1", 5);
    assert.strictEqual(badTimeout.result.isError, true);
});

test("mcp.js: with the permission model the worker cannot read files even after escaping the vm", { skip: !["--permission", "--experimental-permission"].some((flag) => process.allowedNodeEnvironmentFlags.has(flag)) }, async (t) => {
    const setup = makeApi(t);
    await startBridge(t, setup);
    const mcp = client(t, setup, setup.home);
    const secret = JSON.stringify(path.join(setup.base, "outside", "secret.txt"));
    const code = `const outer = dg.workspace.info.constructor.constructor("return process")(); return outer.getBuiltinModule("fs").readFileSync(${secret}, "utf8");`;
    const escaped = await mcp.request("tools/call", { name: "dungeon_run", arguments: { code } });
    assert.strictEqual(escaped.result.isError, true);
    assert.doesNotMatch(escaped.result.content[0].text, /secret$/);
    assert.match(escaped.result.content[0].text, /Permission|ERR_ACCESS_DENIED|not a function|denied/i);
});

test("mcp.js: without an editor the error says how to enable it", async (t) => {
    const setup = makeApi(t);
    fs.mkdirSync(setup.home, { recursive: true });
    const mcp = client(t, setup, setup.home);
    const reply = await mcp.request("tools/call", { name: "dungeon_run", arguments: { code: "return 1" } });
    assert.strictEqual(reply.result.isError, true);
    assert.match(reply.result.content[0].text, /Dungeon: Enable AI Tools/);
});

test("mcp.js: malformed input gets a parse error", async (t) => {
    const setup = makeApi(t);
    const mcp = client(t, setup, setup.home);
    const answer = new Promise((resolve) => mcp.child.stdout.once("data", (chunk) => resolve(JSON.parse(chunk))));
    mcp.child.stdin.write("{oops\n");
    assert.strictEqual((await answer).error.code, -32700);
});

test("editors are found by workspace and dead ones are dropped", (t) => {
    const { base, root } = scratch(t);
    const directory = path.join(base, "registry");
    fs.mkdirSync(directory);
    const write = (name, folders, pid) => fs.writeFileSync(path.join(directory, name), JSON.stringify({ pipe: "p", token: "t", pid, folders }));
    write("a.json", [path.join(base, "other")], process.pid);
    write("b.json", [root], process.pid);
    write("c.json", [root], 2 ** 22 + 12345);
    fs.writeFileSync(path.join(directory, "d.json"), "not json");
    const found = listEditors(directory, path.join(root, "src"));
    assert.deepStrictEqual(found.map((entry) => entry.folders[0]), [root, path.join(base, "other")]);
});

test("enabling and disabling through the setting starts and stops the bridge", async (t) => {
    const dirs = scratch(t);
    const vscode = fakeVscode(dirs.root);
    const context = { subscriptions: [] };
    const host = { serverCommand, getServerPath: () => "dg", languageServerState: () => "running" };
    await setupAiTools(vscode, context, host, dirs.home);
    t.after(() => context.subscriptions.forEach((item) => item.dispose()));
    const files = () => (fs.existsSync(registryDirectory(dirs.home)) ? fs.readdirSync(registryDirectory(dirs.home)) : []);
    assert.deepStrictEqual(files(), []);
    await vscode.runCommand("dungeon.enableAiTools");
    await new Promise((resolve) => setTimeout(resolve, 200));
    assert.strictEqual(files().length, 1);
    await vscode.runCommand("dungeon.disableAiTools");
    await new Promise((resolve) => setTimeout(resolve, 200));
    assert.deepStrictEqual(files(), []);
    vscode.runCommand("dungeon.enableAiTools");
    vscode.runCommand("dungeon.disableAiTools");
    await new Promise((resolve) => setTimeout(resolve, 200));
    assert.deepStrictEqual(files(), []);
    await vscode.runCommand("dungeon.copyMcpConfiguration");
    const copied = JSON.parse(vscode.env.clipboard.written);
    assert.strictEqual(copied.mcpServers.dungeon.command, "node");
    assert.strictEqual(copied.mcpServers.dungeon.args[0], path.join(__dirname, "mcp.js"));
});

test("a client connects with the exported helper and calls a method", async (t) => {
    const setup = makeApi(t);
    const { entry } = await startBridge(t, setup);
    const connection = await connect(entry);
    t.after(() => connection.close());
    assert.deepStrictEqual((await connection.request("lsp.outline", { file: "src/main.dg" })).map((item) => item.name), ["main.dg"]);
    await assert.rejects(connection.request("workspace.read", { file: "../x" }), /outside/);
});

test("every snippet with its default text is valid Dungeon", (t) => {
    const { root } = scratch(t);
    const snippets = require("./snippets/dungeon.json");
    const topLevel = /^(fn |struct|enum|trait|impl|@test|import)/;
    const around = {
        Import: (body) => `${body}\n\nfn main():\n    print(1)\n`,
        "Import C": () => "fn main():\n    print(1)\n",
        "Import C++": () => "fn main():\n    print(1)\n",
        "Import Rust": () => "fn main():\n    print(1)\n",
        "Import Python": () => "fn main():\n    print(1)\n",
        Impl: (body) => `struct Type:\n    x: int\n\n${body}\n\nfn main():\n    print(1)\n`,
        "Impl trait": (body) => `struct Type:\n    x: int\n\ntrait Trait:\n    fn method(self) -> int\n\n${body}\n\nfn main():\n    print(1)\n`,
        "Main function": (body) => `${body}\n`,
        Test: (body) => `${body.replace("left, right", "1, 1")}\n\nfn main():\n    print(1)\n`,
        Lambda: (body) => `fn main():\n    let f = ${body}\n    print(f(1))\n`
    };
    const names = "    let value = Some(1)\n    let items = [1]\n    var condition = false\n";
    for (const [name, snippet] of Object.entries(snippets)) {
        const filled = snippet.body.join("\n")
            .replace(/\$\{\d+:([^}]*)\}/g, "$1")
            .replace(/^(\s*)\$0$/gm, name.startsWith("Function") || name.startsWith("Impl") ? "$1return 1" : "$1print(1)")
            .replace(/\$0/g, "");
        const inBody = `fn main():\n${names}    ${filled.split("\n").join("\n    ")}\n`;
        const program = around[name] ? around[name](filled) : topLevel.test(filled) ? `${filled}\n\nfn main():\n    print(1)\n` : inBody;
        const file = path.join(root, "src", "snippet.dg");
        fs.writeFileSync(file, program.replace("print(1)\n\nfn main", "\nfn main"));
        const { command, options } = serverCommand("dg", process.platform, process.env.PATH || "");
        const result = spawnSync(command, ["check", options && options.shell ? `"${file}"` : file], { ...options, encoding: "utf8" });
        assert.strictEqual(result.status, 0, `${name}:\n${program}\n${result.stderr}`);
    }
});
