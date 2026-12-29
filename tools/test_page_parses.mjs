// Every script of the page parses. One that does not (a name declared twice after
// a merge, say) leaves the whole app dead, and the other page tests only read
// web/js/app.js as text.
// node tools/test_page_parses.mjs
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { readdirSync, readFileSync } from 'node:fs';

const DIR = new URL('../web/js/', import.meta.url);
/** What node says is wrong with the module `source`; '' when it parses. */
const fault = source => new Promise(done => {
  const node = spawn(process.execPath, ['--check', '--input-type=module', '-'], { stdio: ['pipe', 'ignore', 'pipe'] });
  let said = '';
  node.stderr.on('data', x => { said += x; });
  node.on('close', code => done(code ? said || `code ${code}` : ''));
  node.stdin.end(source);
});

assert.match(await fault('const a = 1;\nconst a = 2;\n'), /already been declared/);
const files = readdirSync(DIR).filter(f => f.endsWith('.js'));
assert.ok(files.includes('app.js'));
const wrong = [];
while (files.length) {
  await Promise.all(files.splice(0, 8).map(async f => {
    const said = await fault(readFileSync(new URL(f, DIR), 'utf8'));
    if (said) wrong.push(`${f}: ${said}`);
  }));
}
assert.deepEqual(wrong, []);

console.log('page_parses ok');
