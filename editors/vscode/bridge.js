"use strict";

const crypto = require("crypto");
const fs = require("fs");
const net = require("net");
const os = require("os");
const path = require("path");

const MAX_LINE = 1024 * 1024;
const MAX_CONNECTIONS = 8;
const AUTH_TIMEOUT_MS = 5000;

function registryDirectory(home) {
    return path.join(home, ".dg", "editor");
}

function tokenMatches(given, expected) {
    const digest = (value) => crypto.createHash("sha256").update(String(value)).digest();
    return crypto.timingSafeEqual(digest(given), digest(expected));
}

function createBridge({ vscode, methods, home = os.homedir() }) {
    let server;
    let registryFile;
    let socketDirectory;
    let token;
    const connections = new Set();

    function writeRegistry(address) {
        const entry = {
            pipe: address,
            token,
            pid: process.pid,
            folders: (vscode.workspace.workspaceFolders || []).map((folder) => folder.uri.fsPath)
        };
        fs.writeFileSync(registryFile, JSON.stringify(entry), { mode: 0o600 });
    }

    async function answer(socket, line) {
        let message;
        try {
            message = JSON.parse(line);
        } catch (error) {
            socket.end(JSON.stringify({ error: { message: "invalid JSON" } }) + "\n");
            return;
        }
        if (!socket.authenticated) {
            if (typeof message !== "object" || message === null || typeof message.token !== "string" || !tokenMatches(message.token, token)) {
                socket.destroy();
                return;
            }
            socket.authenticated = true;
            clearTimeout(socket.authTimer);
            socket.write(JSON.stringify({ ok: true }) + "\n");
            return;
        }
        const id = message && message.id;
        const reply = (body) => socket.writable && socket.write(JSON.stringify({ id, ...body }) + "\n");
        if (typeof message !== "object" || message === null || typeof message.method !== "string" || !Object.hasOwn(methods, message.method)) {
            reply({ error: { message: `unknown method ${JSON.stringify(message && message.method)}` } });
            return;
        }
        try {
            reply({ result: await methods[message.method](message.params) });
        } catch (error) {
            reply({ error: { message: error && error.message ? error.message : String(error) } });
        }
    }

    function accept(socket) {
        if (connections.size >= MAX_CONNECTIONS) {
            socket.destroy();
            return;
        }
        connections.add(socket);
        socket.authenticated = false;
        socket.authTimer = setTimeout(() => socket.destroy(), AUTH_TIMEOUT_MS);
        let buffer = "";
        socket.setEncoding("utf8");
        socket.on("data", (chunk) => {
            buffer += chunk;
            let newline;
            while ((newline = buffer.indexOf("\n")) >= 0) {
                if (newline > MAX_LINE) {
                    socket.destroy();
                    return;
                }
                const line = buffer.slice(0, newline);
                buffer = buffer.slice(newline + 1);
                if (line.trim() !== "") {
                    answer(socket, line);
                }
            }
            if (buffer.length > MAX_LINE) {
                socket.destroy();
            }
        });
        socket.on("error", () => socket.destroy());
        socket.on("close", () => {
            clearTimeout(socket.authTimer);
            connections.delete(socket);
        });
    }

    return {
        get running() {
            return server !== undefined;
        },
        async start() {
            if (server) {
                return;
            }
            if (!vscode.workspace.isTrusted) {
                throw new Error("AI tools only start in a trusted workspace");
            }
            token = crypto.randomBytes(32).toString("hex");
            const name = crypto.randomBytes(8).toString("hex");
            let address;
            if (process.platform === "win32") {
                address = `\\\\.\\pipe\\dungeon-${name}`;
            } else {
                socketDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "dungeon-"));
                fs.chmodSync(socketDirectory, 0o700);
                address = path.join(socketDirectory, "editor.sock");
            }
            const directory = registryDirectory(home);
            fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
            fs.chmodSync(directory, 0o700);
            registryFile = path.join(directory, `${name}.json`);
            const created = net.createServer(accept);
            await new Promise((resolve, reject) => {
                created.once("error", reject);
                created.listen(address, resolve);
            });
            server = created;
            writeRegistry(address);
        },
        refresh() {
            if (server) {
                writeRegistry(server.address());
            }
        },
        stop() {
            if (!server) {
                return;
            }
            const closing = server;
            server = undefined;
            connections.forEach((socket) => socket.destroy());
            closing.close();
            fs.rmSync(registryFile, { force: true });
            if (socketDirectory) {
                fs.rmSync(socketDirectory, { recursive: true, force: true });
                socketDirectory = undefined;
            }
        }
    };
}

module.exports = { createBridge, registryDirectory, MAX_LINE, MAX_CONNECTIONS };
