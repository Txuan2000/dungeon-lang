#!/usr/bin/env node
// Runs the native dg binary: from the platform package npm installed (optionalDependencies + os/cpu),
// else from the copy install.js fetched when npm skipped it.
'use strict';
const { spawnSync } = require('child_process');
const { binPath, ensureExec, plat, SUPPORTED } = require('../install.js');

const bin = binPath();
if (!bin) {
  console.error(SUPPORTED.indexOf(plat) < 0
    ? 'dg: no binary for ' + plat + ' (supported: ' + SUPPORTED.join(', ') + ')'
    : 'dg: the binary for ' + plat + ' is missing; reinstall @dungeon2k/dng without --no-optional / --omit=optional');
  process.exit(1);
}
ensureExec(bin);
const r = spawnSync(bin, process.argv.slice(2), { stdio: 'inherit' });
if (r.error) {
  console.error('dg: ' + r.error.message);
  process.exit(1);
}
process.exit(r.status === null ? 1 : r.status);
