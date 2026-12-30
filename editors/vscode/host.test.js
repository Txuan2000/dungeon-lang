"use strict";

const assert = require("assert");
const fs = require("fs");
const path = require("path");
const { spawn } = require("child_process");
const vscode = require("vscode");

function client(workingDirectory) {
    const child = spawn("node", [path.join(__dirname, "mcp.js")], { cwd: workingDirectory, stdio: ["pipe", "pipe", "inherit"], windowsHide: true });
    const waiting = new Map();
    let buffer = "";
    let nextId = 1;
    child.stdout.on("data", (chunk) => {
        buffer += chunk;
        const lines = buffer.split("\n");
        buffer = lines.pop();
        lines.filter(Boolean).map((line) => JSON.parse(line)).forEach((message) => waiting.get(message.id)(message.result));
    });
    return {
        async run(code) {
            const id = nextId++;
            const result = await new Promise((resolve) => {
                waiting.set(id, resolve);
                child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method: "tools/call", params: { name: "dungeon_run", arguments: { code, timeoutMs: 180000 } } }) + "\n");
            });
            const text = result.content[0].text;
            assert.ok(!result.isError, text);
            return JSON.parse(text.slice(text.indexOf("result: ") + "result: ".length));
        },
        close: () => child.kill()
    };
}

async function until(check) {
    for (let attempt = 0; attempt < 100; attempt++) {
        const value = await check();
        if (value) {
            return value;
        }
        await new Promise((resolve) => setTimeout(resolve, 200));
    }
    throw new Error(`timed out waiting for: ${check}`);
}

async function run() {
    const root = vscode.workspace.workspaceFolders[0].uri.fsPath;
    const report = [];
    const step = async (name, body) => {
        try {
            await body();
            report.push(`ok ${name}`);
        } catch (error) {
            report.push(`FAIL ${name}: ${error.message}`);
        }
    };
    await vscode.workspace.openTextDocument(path.join(root, "src", "main.dg"));
    await vscode.extensions.getExtension("dungeon2k.dungeon-language").activate();
    await vscode.commands.executeCommand("dungeon.enableAiTools");
    const tool = client(root);
    const at = 'file: "src/main.dg", line: 5, column: 17';
    try {
        await step("the editor answers and its language server runs", () => until(async () => {
            const info = await tool.run("return dg.workspace.info()");
            return info.languageServer === "running" && /^dg /.test(info.dgVersion);
        }));
        await step("search", async () => {
            const found = await tool.run('return dg.lsp.symbols({ query: "twice" })');
            assert.deepStrictEqual(found.map((item) => [item.name, item.line]), [["twice", 1]]);
            const definition = await tool.run(`return dg.lsp.definition({ ${at} })`);
            assert.strictEqual(definition[0].line, 1);
            assert.ok((await tool.run(`return dg.lsp.references({ ${at} })`)).length >= 2);
            assert.match(await tool.run(`return dg.lsp.hover({ ${at} })`), /twice/);
            assert.ok((await tool.run('return dg.lsp.completions({ file: "src/main.dg", line: 5, column: 17 })')).length > 0);
        });
        await step("an edit shows up as an error and undo takes it back", async () => {
            await tool.run('return dg.code.edit({ file: "src/main.dg", edits: [{ oldText: "x * 2", newText: "missing * 2" }] })');
            await until(async () => (await tool.run('return dg.lsp.diagnostics({ file: "src/main.dg" })')).some((item) => item.severity === "Error"));
            await vscode.window.showTextDocument(vscode.Uri.file(path.join(root, "src", "main.dg")));
            await vscode.commands.executeCommand("undo");
            await until(async () => (await tool.run('return dg.lsp.diagnostics({ file: "src/main.dg" })')).length === 0);
        });
        await step("rename and save", async () => {
            await tool.run(`await dg.code.rename({ ${at}, newName: "double" }); return dg.code.save({ file: "src/main.dg" })`);
            assert.strictEqual(fs.readFileSync(path.join(root, "src", "main.dg"), "utf8").match(/double/g).length, 2);
        });
        await step("create, format, manifest and settings", async () => {
            await tool.run('return dg.code.create({ file: "src/extra.dg", text: "fn  one( ) -> int:\\n    return 1\\n" })');
            assert.deepStrictEqual(await tool.run('return dg.code.format({ file: "src/extra.dg" })'), { changed: true });
            await tool.run('await dg.code.save({ file: "src/extra.dg" }); return dg.config.setManifest({ table: "build", key: "verify", value: true })');
            assert.match(fs.readFileSync(path.join(root, "dg.toml"), "utf8"), /\[build\]\r?\nverify = true/);
            await tool.run('return dg.config.setSetting({ name: "dungeon.trace.server", value: "off" })');
        });
        await step("build, stop at a breakpoint, read a variable, step, finish", async () => {
            const built = await tool.run('return dg.cli.build({ path: "src/main.dg", flags: ["-g"], out: "app.exe" })');
            assert.strictEqual(built.exitCode, 0, built.stderr);
            const seen = await tool.run(`
                await dg.debug.addBreakpoint({ file: "src/main.dg", line: 2 });
                const started = await dg.debug.start({ program: "app.exe" });
                const stop = await dg.debug.waitForStop({ timeoutMs: 60000 });
                const stack = await dg.debug.stack();
                const variables = await dg.debug.variables();
                const evaluated = await dg.debug.evaluate({ expression: "1+2" });
                await dg.debug.stepOut();
                const stepped = await dg.debug.waitForStop({ timeoutMs: 30000 });
                await dg.debug.removeBreakpoint({ file: "src/main.dg", line: 2 });
                await dg.debug.continue();
                const end = await dg.debug.waitForStop({ timeoutMs: 30000 });
                return { started, stop, top: stack[0], variables, evaluated, stepped, end };
            `);
            assert.strictEqual(seen.stop.state, "stopped");
            assert.strictEqual(seen.top.line, 2);
            assert.ok(seen.variables.some((item) => /_x$/.test(item.name) && item.value === "21"));
            assert.strictEqual(seen.evaluated.result, "3");
            assert.strictEqual(seen.end.state, "ended");
        });
        await step("turning the tools off closes the connection", async () => {
            await vscode.commands.executeCommand("dungeon.disableAiTools");
            await until(() => tool.run("return dg.workspace.info()").then(() => false, () => true));
        });
    } finally {
        tool.close();
        fs.writeFileSync(path.join(root, "report.txt"), report.join("\n"));
    }
    assert.ok(!report.some((line) => line.startsWith("FAIL")), report.join("\n"));
}

module.exports = { run };
