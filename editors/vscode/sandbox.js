"use strict";

const util = require("util");
const vm = require("vm");

const LOG_LIMIT = 20000;
const RESULT_LIMIT = 100000;
const pending = new Map();
let nextCall = 1;

function callEditor(method, params) {
    return new Promise((resolve, reject) => {
        const id = nextCall++;
        pending.set(id, { resolve, reject });
        process.send({ type: "call", id, method, params });
    });
}

function buildApi(names) {
    const api = {};
    for (const name of names) {
        const [group, method] = name.split(".");
        api[group] = api[group] || {};
        api[group][method] = (params) => callEditor(name, params);
    }
    return api;
}

async function run({ code, names, timeoutMs }) {
    let logs = "";
    const log = (...items) => {
        if (logs.length < LOG_LIMIT) {
            logs = (logs + util.format(...items) + "\n").slice(0, LOG_LIMIT);
        }
    };
    const context = vm.createContext({ dg: buildApi(names), console: { log, info: log, warn: log, error: log } });
    try {
        const value = await new vm.Script(`(async () => {\n${code}\n})()`).runInContext(context, { timeout: timeoutMs });
        const json = JSON.stringify(value);
        const result = json === undefined ? "undefined" : json.length > RESULT_LIMIT ? json.slice(0, RESULT_LIMIT) + "...[truncated]" : json;
        process.send({ type: "done", result, logs }, () => process.exit(0));
    } catch (error) {
        process.send({ type: "done", error: String((error && error.message) || error), logs }, () => process.exit(0));
    }
}

process.on("message", (message) => {
    if (message.type === "run") {
        run(message);
    } else if (message.type === "reply") {
        const waiting = pending.get(message.id);
        pending.delete(message.id);
        if (message.error === undefined) {
            waiting.resolve(message.result);
        } else {
            waiting.reject(new Error(message.error));
        }
    }
});
