// A browser that is set to keep no site data (web/js/site_data.js): asking for localStorage throws in Chrome and gives
// nothing in Firefox. The page gets a stand-in before any other script asks, or it would stop halfway.
// node tools/test_storage_off.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';

const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8');
const src = web('js/site_data.js'), html = web('index.html');
const at = html.indexOf('<script src="js/site_data.js"></script>');
assert.ok(at > 0 && at < html.indexOf('</head>'), 'index.html loads it in <head>');
assert.ok(at < html.indexOf('js/app.js'), 'before the page starts');

/** The window after the script ran in a browser where asking for site data goes as `asked`. */
const start = asked => {
  const window = {};
  for (const name of ['localStorage', 'sessionStorage']) Object.defineProperty(window, name, { configurable: true, ...asked });
  vm.runInNewContext(src, { window });
  return window;
};
for (const [what, asked] of [
  ['Chrome', { get() { throw new Error('Access is denied for this document.'); } }],
  ['Firefox', { get: () => null }],
]) {
  const window = start(asked);
  for (const store of [window.localStorage, window.sessionStorage]) {
    assert.equal(store.getItem('gtopen-last-spot'), null, what);
    store.setItem('gtopen-last-spot', 7);
    assert.equal(store.getItem('gtopen-last-spot'), '7', `${what}: text, as the real one`);
    store.removeItem('gtopen-last-spot');
    assert.equal(store.getItem('gtopen-last-spot'), null, what);
  }
  window.localStorage.setItem('tab', 'setup');
  assert.equal(window.sessionStorage.getItem('tab'), null, 'two stores');
}
// one that works stays what it is
const works = { getItem: () => null };
assert.equal(start({ value: works }).localStorage, works);

// ----- the page asks for nothing the stand-in does not have -----
const used = new Set();
for (const [, file] of [...html.matchAll(/type="module" src="js\/([\w]+\.js)"/g)]) {
  const seen = new Set(), look = name => {
    if (seen.has(name)) return;
    seen.add(name);
    const text = web(`js/${name}`);
    // (two files call it `store`)
    const names = /const store = .*: localStorage;/.test(text) ? /(?:localStorage|sessionStorage|\bstore)\??\.(\w+)/g : /(?:localStorage|sessionStorage)\??\.(\w+)/g;
    for (const [, method] of text.matchAll(names)) used.add(method);
    for (const [, next] of text.matchAll(/from '\.\/([\w]+\.js)'/g)) look(next);
  };
  look(file);
}
assert.deepEqual([...used].filter(m => !['getItem', 'setItem', 'removeItem'].includes(m)), []);
assert.ok(used.has('getItem'));

console.log('a browser that keeps nothing: ok');
