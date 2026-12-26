const { WASI } = require("wasi");
const fs = require("fs");
const path = require("path");

const IS_A_DIRECTORY = 31;
const NOT_IMPLEMENTED = 52;
const NOT_PERMITTED = 63;
const FIRST_PREOPEN = 3;
const ENTRY_HEAD = 24;
const DIRECTORY = 3;
const REGULAR_FILE = 4;

const wasi = new WASI({ version: "preview1", args: [process.argv[2]], env: process.env, preopens: { "/": process.cwd() } });
const imports = wasi.getImportObject();
const host = imports.wasi_snapshot_preview1;
const opened = new Map([[FIRST_PREOPEN, process.cwd()]]);
let memory;

const named = (dir, at, len) => path.join(opened.get(dir), Buffer.from(memory.buffer, at, len).toString());
const { path_open, path_unlink_file, fd_readdir } = host;
host.path_open = (dir, flags, at, len, ...rest) => {
    const errno = path_open(dir, flags, at, len, ...rest);
    if (errno === 0 && opened.has(dir)) {
        const fd = new DataView(memory.buffer).getUint32(rest[rest.length - 1], true);
        opened.set(fd, named(dir, at, len));
    }
    return errno;
};
host.path_unlink_file = (dir, at, len) => {
    const errno = path_unlink_file(dir, at, len);
    const refused = errno === NOT_PERMITTED && opened.has(dir);
    return refused && fs.statSync(named(dir, at, len)).isDirectory() ? IS_A_DIRECTORY : errno;
};
host.fd_readdir = (fd, at, size, cookie, used) => {
    const errno = fd_readdir(fd, at, size, cookie, used);
    if (errno !== NOT_IMPLEMENTED || !opened.has(fd)) return errno;
    const entries = fs.readdirSync(opened.get(fd), { withFileTypes: true });
    const all = Buffer.concat(entries.slice(Number(cookie)).map((e, i) => {
        const name = Buffer.from(e.name);
        const head = Buffer.alloc(ENTRY_HEAD);
        head.writeBigUInt64LE(cookie + BigInt(i + 1), 0);
        head.writeUInt32LE(name.length, 16);
        head.writeUInt8(e.isDirectory() ? DIRECTORY : REGULAR_FILE, 20);
        return Buffer.concat([head, name]);
    }));
    const given = all.copy(Buffer.from(memory.buffer, at, size));
    new DataView(memory.buffer).setUint32(used, given, true);
    return 0;
};

WebAssembly.instantiate(fs.readFileSync(process.argv[2]), imports).then(({ instance }) => {
    memory = instance.exports.memory;
    wasi.start(instance);
});
