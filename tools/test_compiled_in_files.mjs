// docs/development.md lists the files the solver crate compiles in from other folders. A checkout without one of
// them does not build, so the list has to be whole.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';

const repo = resolve(import.meta.dirname, '..');
const crate = join(repo, 'crates/solver');
const compiledIn = new Set();
for (const name of readdirSync(join(crate, 'src'), { recursive: true })) {
  if (!name.endsWith('.rs') || /tests?\.rs$/.test(name)) continue;
  const file = join(crate, 'src', name);
  const [code] = readFileSync(file, 'utf8').split(/^#\[cfg\(test\)\]\r?\nmod \w+ \{/m); // its tests come last
  for (const [, path] of code.matchAll(/include_(?:str|bytes)!\(\s*"([^"]+)"/g)) {
    const full = resolve(dirname(file), path);
    if (relative(crate, full).startsWith('..')) compiledIn.add(relative(repo, full).replaceAll('\\', '/'));
  }
}
const page = readFileSync(join(repo, 'docs/development.md'), 'utf8');
const [, part] = /### Using the solver crate on its own([\s\S]*?)\n#/.exec(page);
assert.deepEqual([...part.matchAll(/^- `([^`]+)`/gm)].map(m => m[1]).sort(), [...compiledIn].sort());
console.log('compiled-in files test passed');
