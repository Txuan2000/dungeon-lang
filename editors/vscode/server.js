"use strict";

const fs = require("fs");
const path = require("path");

function onWindowsPath(name, searchPath) {
    const extensions = /\.(exe|cmd)$/i.test(name) ? [""] : [".exe", ".cmd"];
    for (const entry of searchPath.split(";")) {
        const directory = entry.replace(/^"|"$/g, "");
        if (!path.win32.isAbsolute(directory)) {
            continue;
        }
        for (const extension of extensions) {
            const file = path.win32.join(directory, name + extension);
            if (fs.existsSync(file)) {
                return file;
            }
        }
    }
    return undefined;
}

function serverCommand(configured, platform, searchPath) {
    if (platform !== "win32") {
        return { command: configured };
    }
    const file = /[\\/]/.test(configured)
        ? configured
        : onWindowsPath(configured, searchPath);
    if (!file) {
        throw new Error(`"${configured}" is not on the PATH`);
    }
    return /\.cmd$/i.test(file)
        ? { command: `"${file}"`, options: { shell: true } }
        : { command: file };
}

module.exports = { serverCommand };
