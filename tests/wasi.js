const { WASI } = require("wasi");
const fs = require("fs");
const wasi = new WASI({ version: "preview1", args: [process.argv[2]], env: process.env, preopens: { "/": process.cwd() } });
WebAssembly.instantiate(fs.readFileSync(process.argv[2]), wasi.getImportObject()).then(({ instance }) => wasi.start(instance));
