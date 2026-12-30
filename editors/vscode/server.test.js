"use strict";

const assert = require("assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { spawnSync } = require("child_process");
const test = require("node:test");
const { serverCommand } = require("./server");

const windowsOnly = { skip: process.platform !== "win32" };

function folder(t, ...files) {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dungeon vscode & test-"));
    t.after(() => fs.rmSync(root, { recursive: true }));
    for (const file of files) {
        fs.writeFileSync(path.join(root, file), "@echo dg from %~nx0 %*\r\n");
    }
    return root;
}

test("other systems start the configured command unchanged", () => {
    assert.deepStrictEqual(serverCommand("dg", "linux", "/bin"), { command: "dg" });
});

test("a dg.exe is started directly and wins over dg.cmd beside it", windowsOnly, (t) => {
    const root = folder(t, "dg.exe", "dg.cmd");
    assert.deepStrictEqual(serverCommand("dg", "win32", root), { command: path.join(root, "dg.exe") });
});

test("the dg.cmd that npm installs starts and gets its arguments", windowsOnly, (t) => {
    const root = folder(t, "dg.cmd");
    const { command, options } = serverCommand("dg", "win32", `C:\\nothing here;${root}`);
    const { stdout } = spawnSync(command, ["lsp"], { ...options, encoding: "utf8" });
    assert.strictEqual(stdout.trim(), "dg from dg.cmd lsp");
});

test("a dg in the opened folder is never picked up", windowsOnly, (t) => {
    const root = folder(t, "dg.exe");
    const before = process.cwd();
    process.chdir(root);
    try {
        assert.throws(() => serverCommand("dg", "win32", ".;;relative"), /not on the PATH/);
    } finally {
        process.chdir(before);
    }
});
