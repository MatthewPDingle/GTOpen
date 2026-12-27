// A save (loadSolve of web/js/app.js), for a Browse page that was opened before the save was there.
// node tools/test_open_in_browse.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const app = readFileSync(new URL('../web/js/app.js', import.meta.url), 'utf8');

// ----- a big save takes seconds to open: Browse, opened meanwhile, shows it then -----
{
  const at = app.indexOf('async function loadSolve'), end = app.indexOf('\n}\n', at) + 3;
  assert.ok(at > 0 && end > at);
  let tab = 'setup', did = [];
  const page = {
    $: id => (id === 'load-select' ? { value: '0' } : { classList: { contains: () => id === `view-${tab}` } }),
    savedSolves: [{ name: 'a flop', players: 2 }], state: {}, labCheckedFor: '', localStorage: { setItem() {} },
    api: { load: async name => { did.push(name); tab = clicked; }, status: async () => ({ spot_request: {} }), locks: async () => [] },
    browser: { reset: () => did.push('reset'), setPositions() {}, refresh: () => did.push('read again') },
    isThreeWay: () => false, applySpotToSetup: async () => did.push('SETUP'), pollStatus: async () => did.push('status'),
    clearError() {}, toast() {}, reportError: e => { throw e; },
  };
  let clicked = 'setup';
  const loadSolve = new Function('page', `with (page) { ${app.slice(at, end)}; return loadSolve; }`)(page);
  await loadSolve();
  assert.deepEqual(did.splice(0), ['a flop', 'reset', 'SETUP', 'status'], 'still in SETUP: the tab reads it when it is opened');
  clicked = 'browse';
  await loadSolve();
  assert.deepEqual(did, ['a flop', 'reset', 'SETUP', 'status', 'read again']);
}
console.log('open in browse: ok');
