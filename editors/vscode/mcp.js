"use strict";

const fs = require("fs");
const net = require("net");
const path = require("path");
const { spawn } = require("child_process");
const { declarations, describe } = require("./declarations");
const { registryDirectory } = require("./bridge");

const PROTOCOL_VERSIONS = ["2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_INPUT = 4 * 1024 * 1024;
const DEFAULT_TIMEOUT_MS = 30000;
const MAX_TIMEOUT_MS = 600000;
const SANDBOX = path.join(__dirname, "sandbox.js");

const TOOLS = [
    {
        name: "dungeon_api",
        description: "Lists the TypeScript-style declarations of the Dungeon editor API that dungeon_run scripts can call through the global dg (dg.workspace, dg.lsp, dg.code, dg.cli, dg.config, dg.debug). Pass query to filter by name or description. Call it before writing a script.",
        inputSchema: { type: "object", properties: { query: { type: "string" } }, additionalProperties: false }
    },
    {
        name: "dungeon_run",
        description: "Runs the body of an async JavaScript function in the connected VS Code editor session. The global dg exposes the Dungeon API (see dungeon_api); use await and return a JSON value. console.log output and the returned value are sent back, both size-capped.",
        inputSchema: {
            type: "object",
            properties: {
                code: { type: "string" },
                timeoutMs: { type: "integer", minimum: 1000, maximum: MAX_TIMEOUT_MS }
            },
            required: ["code"],
            additionalProperties: false
        }
    }
];

function isAlive(pid) {
    try {
        process.kill(pid, 0);
        return true;
    } catch (error) {
        return error.code === "EPERM";
    }
}

function containsFolder(entry, directory) {
    return entry.folders.some((folder) => {
        const relative = path.relative(folder, directory);
        return relative === "" || (relative !== ".." && !relative.startsWith(".." + path.sep) && !path.isAbsolute(relative));
    });
}

function listEditors(directory, workingDirectory) {
    let names;
    try {
        names = fs.readdirSync(directory).filter((name) => name.endsWith(".json"));
    } catch (error) {
        return [];
    }
    const entries = [];
    for (const name of names) {
        try {
            const entry = JSON.parse(fs.readFileSync(path.join(directory, name), "utf8"));
            if (typeof entry.pipe === "string" && typeof entry.token === "string" && Number.isInteger(entry.pid) && Array.isArray(entry.folders) && isAlive(entry.pid)) {
                entries.push(entry);
            }
        } catch (error) {
            continue;
        }
    }
    return entries.sort((a, b) => Number(containsFolder(b, workingDirectory)) - Number(containsFolder(a, workingDirectory)));
}

function connect(entry) {
    return new Promise((resolve, reject) => {
        const socket = net.connect(entry.pipe);
        const pending = new Map();
        let nextId = 1;
        let buffer = "";
        let authenticated = false;
        socket.setEncoding("utf8");
        const failAll = (error) => {
            pending.forEach((waiting) => waiting.reject(error));
            pending.clear();
        };
        socket.on("connect", () => socket.write(JSON.stringify({ token: entry.token }) + "\n"));
        socket.on("error", (error) => {
            reject(error);
            failAll(error);
        });
        socket.on("close", () => {
            reject(new Error("the editor closed the connection"));
            failAll(new Error("the editor closed the connection"));
        });
        socket.on("data", (chunk) => {
            buffer += chunk;
            let newline;
            while ((newline = buffer.indexOf("\n")) >= 0) {
                const line = buffer.slice(0, newline);
                buffer = buffer.slice(newline + 1);
                const message = JSON.parse(line);
                if (!authenticated) {
                    authenticated = true;
                    resolve({
                        request(method, params) {
                            return new Promise((done, failed) => {
                                const id = nextId++;
                                pending.set(id, { resolve: done, reject: failed });
                                socket.write(JSON.stringify({ id, method, params }) + "\n");
                            });
                        },
                        close: () => socket.destroy()
                    });
                    continue;
                }
                const waiting = pending.get(message.id);
                pending.delete(message.id);
                if (waiting) {
                    message.error ? waiting.reject(new Error(message.error.message)) : waiting.resolve(message.result);
                }
            }
        });
    });
}

async function connectToEditor(home, workingDirectory) {
    const candidates = listEditors(registryDirectory(home), workingDirectory);
    let lastError;
    for (const entry of candidates) {
        try {
            return await connect(entry);
        } catch (error) {
            lastError = error;
        }
    }
    throw new Error(
        'No Dungeon editor is available. In VS Code run "Dungeon: Enable AI Tools" in a trusted workspace'
        + (lastError ? ` (last connection error: ${lastError.message})` : "")
    );
}

function permissionFlags() {
    const known = process.allowedNodeEnvironmentFlags;
    const flag = ["--permission", "--experimental-permission"].find((candidate) => known.has(candidate));
    return flag ? [flag, `--allow-fs-read=${SANDBOX}`] : [];
}

async function runCode(connection, code, timeoutMs) {
    return new Promise((resolve) => {
        const child = spawn(process.execPath, [...permissionFlags(), SANDBOX], {
            stdio: ["ignore", "ignore", "ignore", "ipc"],
            env: { SystemRoot: process.env.SystemRoot },
            windowsHide: true
        });
        let finished = false;
        const finish = (outcome) => {
            if (!finished) {
                finished = true;
                clearTimeout(timer);
                child.kill("SIGKILL");
                resolve(outcome);
            }
        };
        const timer = setTimeout(() => finish({ error: `the script ran longer than ${timeoutMs} ms and was stopped`, logs: "" }), timeoutMs);
        child.on("error", (error) => finish({ error: `could not start the script process: ${error.message}`, logs: "" }));
        child.on("exit", () => finish({ error: "the script process ended without a result", logs: "" }));
        child.on("message", (message) => {
            if (message.type === "done") {
                finish(message);
            } else if (message.type === "call" && !finished) {
                connection.request(message.method, message.params).then(
                    (result) => child.connected && child.send({ type: "reply", id: message.id, result }),
                    (error) => child.connected && child.send({ type: "reply", id: message.id, error: error.message })
                );
            }
        });
        child.send({ type: "run", code, names: declarations.map((item) => item.name), timeoutMs });
    });
}

function createMcpServer({ home, workingDirectory }) {
    async function callTool(name, args) {
        if (name === "dungeon_api") {
            if (args.query !== undefined && typeof args.query !== "string") {
                throw new Error("query must be a string");
            }
            return describe(args.query) || "no declaration matches the query";
        }
        if (typeof args.code !== "string" || args.code === "") {
            throw new Error("code must be a non-empty string");
        }
        if (args.timeoutMs !== undefined && (!Number.isInteger(args.timeoutMs) || args.timeoutMs < 1000 || args.timeoutMs > MAX_TIMEOUT_MS)) {
            throw new Error(`timeoutMs must be an integer from 1000 to ${MAX_TIMEOUT_MS}`);
        }
        const connection = await connectToEditor(home, workingDirectory);
        try {
            const outcome = await runCode(connection, args.code, args.timeoutMs || DEFAULT_TIMEOUT_MS);
            const logs = outcome.logs ? `console:\n${outcome.logs}` : "";
            if (outcome.error !== undefined) {
                throw new Error(`${outcome.error}\n${logs}`.trim());
            }
            return `${logs}result: ${outcome.result}`;
        } finally {
            connection.close();
        }
    }

    return async function handle(message) {
        const isRequest = message && typeof message === "object" && !Array.isArray(message) && message.id !== undefined;
        if (!message || typeof message !== "object" || Array.isArray(message) || typeof message.method !== "string") {
            return { jsonrpc: "2.0", id: isRequest ? message.id : null, error: { code: -32600, message: "invalid request" } };
        }
        if (!isRequest) {
            return undefined;
        }
        const reply = (result) => ({ jsonrpc: "2.0", id: message.id, result });
        const error = (code, text) => ({ jsonrpc: "2.0", id: message.id, error: { code, message: text } });
        const p = message.params && typeof message.params === "object" ? message.params : {};
        switch (message.method) {
            case "initialize":
                return reply({
                    protocolVersion: PROTOCOL_VERSIONS.includes(p.protocolVersion) ? p.protocolVersion : PROTOCOL_VERSIONS[0],
                    capabilities: { tools: {} },
                    serverInfo: { name: "dungeon", version: require("./package.json").version }
                });
            case "ping":
                return reply({});
            case "tools/list":
                return reply({ tools: TOOLS });
            case "tools/call": {
                if (!TOOLS.some((tool) => tool.name === p.name)) {
                    return error(-32602, `unknown tool ${JSON.stringify(p.name)}`);
                }
                try {
                    const args = p.arguments && typeof p.arguments === "object" ? p.arguments : {};
                    return reply({ content: [{ type: "text", text: await callTool(p.name, args) }] });
                } catch (failure) {
                    return reply({ content: [{ type: "text", text: failure.message }], isError: true });
                }
            }
            default:
                return error(-32601, `method not found: ${message.method}`);
        }
    };
}

function serve(input, output, options) {
    const handle = createMcpServer(options);
    let buffer = "";
    const send = (message) => output.write(JSON.stringify(message) + "\n");
    input.setEncoding("utf8");
    input.on("data", (chunk) => {
        buffer += chunk;
        if (buffer.length > MAX_INPUT && !buffer.includes("\n")) {
            process.exit(1);
        }
        let newline;
        while ((newline = buffer.indexOf("\n")) >= 0) {
            const line = buffer.slice(0, newline).trim();
            buffer = buffer.slice(newline + 1);
            if (line === "") {
                continue;
            }
            let message;
            try {
                message = JSON.parse(line);
            } catch (failure) {
                send({ jsonrpc: "2.0", id: null, error: { code: -32700, message: "parse error" } });
                continue;
            }
            handle(message).then((response) => response && send(response));
        }
    });
}

if (require.main === module) {
    serve(process.stdin, process.stdout, { home: require("os").homedir(), workingDirectory: process.cwd() });
}

module.exports = { listEditors, connect };
