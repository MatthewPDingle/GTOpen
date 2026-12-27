// A save (loadSolve of web/js/app.js), for a Browse page that was opened before the save was there.
// node tools/test_open_in_browse.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const app = readFileSync(new URL('../web/js/app.js', import.meta.url), 'utf8').replace(/\r\n/g, '\n');

// ----- a big save takes seconds to open: Browse, opened meanwhile, shows it then -----
{
  const at = app.indexOf('async function loadSolve'), end = app.indexOf('\n}\n', at) + 3;
  assert.ok(at > 0 && end > at);
  let tab = 'setup', did = [];
  const page = {
    $: id => (id === 'load-select' ? { value: '0' } : { classList: { contains: () => id === `view-${tab}` } }),
    savedSolves: [{ name: 'a flop', players: 2 }], state: {}, labCheckedFor: '', localStorage: { setItem() {} },
    api: { load: async name => { did.push(name); tab = clicked; }, status: async () => ({ spot_request: {}, trust: 0.5 }), locks: async () => [] },
    browser: { reset: () => did.push('reset'), setPositions() {}, refresh: () => did.push('read again') },
    statusPollEpoch: 0, stopPolling: () => page.statusPollEpoch++, trustDial: { reset() {} },
    rangesReady: Promise.resolve(), initialSession: Promise.resolve(),
    isThreeWay: () => false, applySpotToSetup: async () => did.push('SETUP'),
    pollStatus: async (epoch, st) => {
      assert.equal(epoch, page.statusPollEpoch);
      assert.equal(st.trust, 0.5);
      did.push('status');
    },
    clearError() {}, toast() {}, reportError: e => { throw e; },
  };
  let clicked = 'setup';
  const loadSolve = new Function('page', `with (page) { ${app.slice(at, end)}; return loadSolve; }`)(page);
  let ready;
  page.initialSession = new Promise(resolve => { ready = resolve; });
  const inFlight = loadSolve();
  await Promise.resolve();
  assert.deepEqual(did, [], 'load waits for the first poll and the default ranges');
  ready();
  await inFlight;
  assert.deepEqual(did.splice(0), ['a flop', 'reset', 'SETUP', 'status'], 'still in SETUP: the tab reads it when it is opened');
  clicked = 'browse';
  await loadSolve();
  assert.deepEqual(did, ['a flop', 'reset', 'SETUP', 'status', 'read again']);
}
// A .gto from the CLI can have a raise cap that heads-up SETUP cannot
// display. It must not trip the rebuild check on an untouched RE-SOLVE.
{
  const from = app.indexOf('function currentSpotRequest(');
  const to = app.indexOf('\n}\n', app.indexOf('function spotFingerprint(', from)) + 3;
  assert.ok(from > 0 && to > from);
  const state = { board: ['Ah', '2h', '3s'] };
  const page = {
    state, setupPlayers: 2, serverKeepsPositions: false,
    postflopIcm: { request() {} }, postflopSide: { request() {} },
    isThreeWay: () => false, collectSizes: () => [], editor: { textFor: i => i ? 'KK' : 'AA' },
    $: () => ({ value: '10', checked: true }), allinThresholdRequest: Number, allinThresholdPercent: Number,
    icmFingerprint: () => null, sideFingerprint: () => null,
  };
  const [request, key] = new Function('page',
    `with (page) { ${app.slice(from, to)}; return [currentSpotRequest, spotFingerprint]; }`)(page);
  assert.equal(request().max_raises, 10);
  state.built = true;
  state.builtSpot = { ...request(), max_raises: 1 };
  state.builtFingerprint = key(state.builtSpot);
  assert.equal(key(request()), state.builtFingerprint);
  state.board.push('4s');
  assert.notEqual(key(request()), state.builtFingerprint);
  assert.equal(request().max_raises, 10);
}
console.log('open in browse: ok');
