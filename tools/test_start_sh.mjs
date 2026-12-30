// What start.sh builds, with stand-ins for every program it asks.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

if (process.platform === 'win32') {
  console.log('start.sh: not for Windows');
  process.exit(0);
}
const home = mkdtempSync(join(tmpdir(), 'gtopen start '));
const program = (path, text) => writeFileSync(join(home, path), `#!/bin/sh\n${text}\n`, { mode: 0o755 });

/** The words of a start on a computer with these programs and variables. */
function start(system, processor, programs = {}, variables = {}) {
  rmSync(join(home, 'bin'), { recursive: true, force: true });
  mkdirSync(join(home, 'bin'));
  for (const name of ['dirname', 'grep']) symlinkSync(execFileSync('/bin/sh', ['-c', `command -v ${name}`]).toString().trim(), join(home, 'bin', name));
  program('bin/uname', `[ "$1" = -s ] && echo ${system} || echo ${processor}`);
  program('bin/cargo', 'echo "cargo $*"');
  for (const [name, text] of Object.entries(programs)) program(`bin/${name}`, text);
  return execFileSync('/bin/bash', [join(home, 'start.sh'), 'an argument'], { env: { HOME: home, PATH: join(home, 'bin'), ...variables } }).toString();
}

try {
  copyFileSync(join(resolve(import.meta.dirname, '..'), 'start.sh'), join(home, 'start.sh'));
  mkdirSync(join(home, 'target/release'), { recursive: true });
  program('target/release/gto-server', 'echo "server: $1"');

  const plain = /CPU-only\ncargo build --release -p server\nserver: an argument\n$/;
  if (!existsSync('/usr/lib/wsl/lib/libcuda.so.1')) { // Windows lends its card to every WSL
    assert.match(start('Darwin', 'x86_64'), plain);
    assert.match(start('Linux', 'x86_64'), plain);
    assert.match(start('Linux', 'x86_64', { ldconfig: 'echo "libc.so.6 => /lib/libc.so.6"' }), plain);
  }

  // an Apple silicon Mac has a GPU of its own, an Intel one does not count
  assert.equal(start('Darwin', 'arm64'), 'cargo build --release -p server --features metal\nserver: an argument\n');

  const card = 'cargo build --release -p server --features gpu\nserver: an argument\n';
  const listed = 'echo "GPU 0: NVIDIA GeForce RTX 3090 (UUID: GPU-1)"', none = 'echo "No devices were found"; exit 6';
  assert.equal(start('Linux', 'x86_64', { 'nvidia-smi': listed }), card);
  assert.equal(start('Linux', 'x86_64', { 'nvidia-smi': none }), card);
  // a computer with a few thousand libraries: the list goes on long after the one that counts
  const list = 'k=0; echo "libcuda.so.1 => /lib/libcuda.so.1"; while [ $k -lt 9000 ]; do echo "libc.so.6 => /lib/libc.so.6"; k=$((k+1)); done';
  assert.equal(start('Linux', 'x86_64', { ldconfig: list }), card);
  // AMD's runtime counts where there is no NVIDIA card, whatever is left of its programs
  const amd = list.replaceAll('libcuda', 'libamdhip64'), both = `${list}; echo "libamdhip64.so.7 => /opt/rocm/lib/libamdhip64.so.7"`;
  assert.equal(start('Linux', 'x86_64', { ldconfig: amd }), card.replace('gpu', 'rocm'));
  assert.equal(start('Linux', 'x86_64', { ldconfig: both, 'nvidia-smi': none }), card.replace('gpu', 'rocm'));
  assert.equal(start('Linux', 'x86_64', { ldconfig: both, 'nvidia-smi': listed }), card);
  // a ROCm that only the user's own variables name
  const rocm = join(home, 'my rocm'), lib = join(rocm, 'lib');
  mkdirSync(lib, { recursive: true });
  writeFileSync(join(lib, 'libamdhip64.so.7'), '');
  for (const named of [{ HIP_PATH: rocm }, { ROCM_PATH: rocm }, { LD_LIBRARY_PATH: `/nowhere:${lib}` }]) {
    assert.equal(start('Linux', 'x86_64', {}, named), card.replace('gpu', 'rocm'), JSON.stringify(named));
    assert.equal(start('Linux', 'x86_64', { 'nvidia-smi': listed }, named), card);
  }
  // the libraries beside it are found only where the loader is told to look
  program('target/release/gto-server', 'echo "$LD_LIBRARY_PATH"');
  for (const named of [{ HIP_PATH: rocm }, { ROCM_PATH: rocm }, { LD_LIBRARY_PATH: lib }]) {
    const told = start('Linux', 'x86_64', {}, named).trim().split('\n').at(-1).split(':');
    assert.ok(told.includes(lib), JSON.stringify(named));
  }
  program('target/release/gto-server', 'echo "server: $1"');
  if (!existsSync('/usr/lib/wsl/lib/libcuda.so.1')) assert.match(start('Linux', 'x86_64', {}, { HIP_PATH: home, LD_LIBRARY_PATH: ':' }), plain);
  console.log('start.sh tests passed');
} finally {
  rmSync(home, { recursive: true, force: true });
}
