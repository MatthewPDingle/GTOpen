// A save (loadPicked of web/js/app.js), for a Browse page that was opened before the save was there.
// node tools/test_open_in_browse.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const app = readFileSync(new URL('../web/js/app.js', import.meta.url), 'utf8');

// ----- a big save takes seconds to open: Browse, opened meanwhile, shows it then -----
{
  const at = app.indexOf('async function loadPicked'), end = app.indexOf('\n}\n', at) + 3;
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
  const loadPicked = new Function('page', `with (page) { ${app.slice(at, end)}; return loadPicked; }`)(page);
  await loadPicked();
  assert.deepEqual(did.splice(0), ['a flop', 'reset', 'SETUP', 'status'], 'still in SETUP: the tab reads it when it is opened');
  clicked = 'browse';
  await loadPicked();
  assert.deepEqual(did, ['a flop', 'reset', 'SETUP', 'status', 'read again']);
}
// ----- a spot built and solved while a big save is still being written is not saved by it -----
{
  const at = app.indexOf('async function saveSolve('), end = app.indexOf('\n}\n', at) + 3;
  const state = { builtFingerprint: 'this flop' };
  let written;
  const page = {
    state, $: () => ({ value: 'a flop' }), sanitizeSaveName: s => s, savedSolves: [], spotPlayers: () => 2,
    api: { save: () => new Promise(done => { written = done; }) }, whileBusy: (button, words, work) => work(),
    clearError() {}, toast() {}, refreshSaves() {}, reportError: e => { throw e; },
  };
  const saveSolve = new Function('page', `with (page) { ${app.slice(at, end)}; return saveSolve; }`)(page);
  for (const next of ['this flop', 'another flop']) {
    state.saved = false;
    const saving = saveSolve();
    state.builtFingerprint = next;
    written();
    await saving;
    assert.equal(state.saved, next === 'this flop');
  }
}
// ----- a save being opened takes the place of what is open, as a build does: neither starts while the other is at work -----
{
  const cut = name => { const at = app.search(new RegExp(`(async )?function ${name}\\(`)); return app.slice(at, app.indexOf('\n}\n', at) + 3); };
  const state = {}, button = { textContent: 'LOAD' };
  let loads = 0, opened;
  const page = {
    state, $: () => button, syncRunState() {}, syncSolveActions() {},
    loadPicked: () => { loads++; return new Promise(done => { opened = done; }); },
  };
  const names = ['whileBusy', 'loadSolve', 'buildTree', 'startSolve'];
  const [, load, build, solve] = new Function('page', `with (page) { ${names.map(cut).join('')}; return [${names}]; }`)(page);
  const opening = load();
  assert.deepEqual([state.loading, button.disabled, button.textContent], [true, true, 'loading…']);
  // (any of these would go on to what this page does not have)
  assert.equal(await build(), false);
  await solve();
  await load();
  opened();
  await opening;
  assert.deepEqual([state.loading, button.disabled, button.textContent], [false, false, 'LOAD']);
  state.building = true;
  await load();
  assert.equal(loads, 1);
  // four players: a spot too big for this computer keeps BUILD TREE shut as well, and SOLVE only when it would build
  const off = (now, players = 4) => {
    const buttons = {}, $ = id => (buttons[id] ??= { classList: { toggle() {} } });
    new Function('state', 'setupPlayers', '$', `${cut('syncSolveActions')}; syncSolveActions();`)(now, players, $);
    return Object.keys(buttons).filter(id => buttons[id].disabled && !id.startsWith('btn-stop')).join(' ');
  };
  const all = 'btn-build btn-load btn-solve btn-solve-top';
  assert.equal(off({ built: true }), '');
  assert.equal(off({ built: true, loading: true }), all);
  assert.equal(off({ building: true }), all);
  assert.equal(off({ built: true, loading: true, fourBlocked: true }), all);
  assert.equal(off({ built: true, fourBlocked: true }), 'btn-build');
  assert.equal(off({ built: true, drift: true, fourBlocked: true }), 'btn-build btn-solve btn-solve-top');
  assert.equal(off({ built: true, drift: true, fourBlocked: true }, 2), '');
}
// ----- a solve from solve-cli can have a raise cap that SETUP does not show: untouched, it is not an edit -----
{
  const from = app.indexOf('function currentSpotRequest('), to = app.indexOf('\n}\n', app.indexOf('function spotFingerprint(', from)) + 3;
  assert.ok(from > 0 && to > from);
  const state = { board: ['Ah', '2h', '3s'] };
  const page = {
    state, setupPlayers: 2, serverKeepsPositions: false,
    postflopIcm: { request() {} }, postflopSide: { request() {} },
    isThreeWay: () => false, isMultiway: () => false, collectSizes: () => [], editor: { textFor: i => (i ? 'KK' : 'AA') },
    $: () => ({ value: '10', checked: true }), allinThresholdRequest: Number, allinThresholdPercent: Number,
    icmFingerprint: () => null, sideFingerprint: () => null,
  };
  const [request, key] = new Function('page',
    `with (page) { ${app.slice(from, to)}; return [currentSpotRequest, spotFingerprint]; }`)(page);
  assert.equal(request().max_raises, 10);
  Object.assign(state, { built: true, builtSpot: { ...request(), max_raises: 1 } });
  state.builtFingerprint = key(state.builtSpot);
  assert.equal(key(request()), state.builtFingerprint);
  state.board.push('4s');
  assert.notEqual(key(request()), state.builtFingerprint);
  assert.equal(request().max_raises, 10, 'a new spot gets the usual cap');
}
console.log('open in browse: ok');
