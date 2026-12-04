#!/usr/bin/env node
// postinstall of `@dungeon2k/dng`: make sure the native binary is there even when npm skipped the platform
// package (npm 6 lockfile written on another OS, --no-optional / --omit=optional). If
// @dungeon2k/dng-<platform>-<arch> did not install, install it into ./.platform with npm itself (same registry
// config, inherited via npm_config_* env). Same idea as esbuild's install.js. Node 14+, no deps.
'use strict';
const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');

const SUPPORTED = ['win32-x64', 'linux-x64'];
const plat = process.platform + '-' + process.arch;
const pkg = '@dungeon2k/dng-' + plat;
const exe = process.platform === 'win32' ? 'dng.exe' : 'dng';
const fallback = path.join(__dirname, '.platform');

/** The binary from the optional platform package, else from the postinstall fallback, else null. */
function binPath() {
  try {
    return require.resolve(pkg + '/' + exe);
  } catch (e) {}
  const p = path.join(fallback, 'node_modules', pkg, exe);
  return fs.existsSync(p) ? p : null;
}

/** Tarballs packed on Windows carry no exec bit, so set it here (no-op on Windows). */
function ensureExec(bin) {
  if (process.platform === 'win32') return;
  try {
    fs.accessSync(bin, fs.constants.X_OK);
  } catch (e) {
    fs.chmodSync(bin, 0o755);
  }
}

/** True if the binary starts and reports its version (`dng --version` prints `dng <ver> (zig ...)`). */
function works(bin) {
  ensureExec(bin);
  const r = spawnSync(bin, ['--version'], { encoding: 'utf8' });
  return !r.error && r.status === 0 && /^dng /.test(r.stdout || '');
}

function main() {
  if (SUPPORTED.indexOf(plat) < 0) {
    // warn, not fail: one unsupported dev machine should not break `npm install` of the whole app
    console.error('dng: no prebuilt binary for ' + plat + ' (supported: ' + SUPPORTED.join(', ') + ')');
    return;
  }
  const found = binPath();
  if (found && works(found)) return;

  const version = require('./package.json').version;
  const spec = pkg + '@' + version;
  // npm_execpath is npm-cli.js when run by npm: node + that path avoids npm.cmd quirks on Windows
  const viaNpm = /npm-cli\.js$/.test(process.env.npm_execpath || '');
  const cmd = viaNpm ? process.execPath : process.platform === 'win32' ? 'npm.cmd' : 'npm';
  const args = (viaNpm ? [process.env.npm_execpath] : []).concat([
    'install', '--no-save', '--no-package-lock', '--no-audit', '--no-fund', '--loglevel=error', '--prefix', fallback, spec,
  ]);
  const env = Object.assign({}, process.env);
  delete env.npm_config_global; // `npm i -g @dungeon2k/dng` must not turn this into a global install
  console.error('dng: ' + pkg + ' was not installed by npm (optional dependency skipped), installing ' + spec);
  fs.mkdirSync(fallback, { recursive: true });
  const r = spawnSync(cmd, args, { stdio: 'inherit', env: env });
  const bin = binPath();
  if (r.status === 0 && bin && works(bin)) {
    console.error('dng: installed ' + spec + ' into ' + fallback);
    return;
  }
  console.error(
    '\ndng: ERROR: could not install the dng binary for ' + plat + ' (' + spec + ').\n' +
      'Fix: run `npm install --no-save ' + spec + '` in your project (it needs access to your npm registry),\n' +
      'or reinstall without --no-optional / --omit=optional.\n'
  );
  process.exit(1);
}

if (require.main === module) main();
module.exports = { binPath: binPath, ensureExec: ensureExec, plat: plat, SUPPORTED: SUPPORTED };
