// A save (loadPicked of web/js/app.js), for a Browse page that was opened before the save was there.
// node tools/test_open_in_browse.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El, reply } from './mini_dom.mjs';
import { cellInfo, cellCombos, comboIndex } from '../web/js/cards.js';
import { RangeEditor } from '../web/js/range_editor.js';

const app = readFileSync(new URL('../web/js/app.js', import.meta.url), 'utf8');
/** The code of app.js from `start` to the end of the function there. */
const part = start => { const at = app.indexOf(start), end = app.indexOf('\n}', at); assert.ok(at > 0 && end > at, start); return `${app.slice(at, end)}\n}\n`; };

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
    isThreeWay: () => false, applySpotToSetup: async (spot, { from }) => did.push(`SETUP, from ${from}`), pollStatus: async () => did.push('status'),
    clearError() {}, toast() {}, refreshSaves() {}, reportError: e => { throw e; },
  };
  let clicked = 'setup';
  const loadPicked = new Function('page', `with (page) { ${app.slice(at, end)}; ${part('async function mayGo')} ${part('async function showOpened')} return loadPicked; }`)(page);
  await loadPicked();
  const order = ['a flop', 'reset', 'SETUP, from the loaded solve', 'status'];
  assert.deepEqual(did.splice(0), order, 'still in SETUP: the tab reads it when it is opened');
  clicked = 'browse';
  await loadPicked();
  assert.deepEqual(did, [...order, 'read again']);
}
// ----- undo in SETUP by a key says what it took back and whose range; key or button, SETUP is compared with the solve again -----
{
  const at = app.indexOf('  onStep: '), end = app.indexOf('\n  },', at), did = [];
  assert.ok(at > 0 && end > at);
  const page = { toast: said => did.push(said), scheduleSessionRefresh: () => did.push('compared'), document: { querySelector: () => ({ textContent: 'BB \u00b7 OOP' }) } };
  const { onStep } = new Function('page', `with (page) { return {${app.slice(at, end)}\n  } }; }`)(page);
  onStep('undo', 'clear', true);
  onStep('redo', 'painting', false);
  assert.deepEqual(did, ['undid: clear (BB \u00b7 OOP)', 'compared', 'compared']);
}
// ----- a spot built and solved while a big save is still being written is not saved by it -----
{
  const at = app.indexOf('async function saveSolve('), end = app.indexOf('\n}\n', at) + 3;
  const state = { builtFingerprint: 'this flop' };
  let written;
  const page = {
    state, $: () => ({ value: 'a flop' }), sanitizeSaveName: s => s, savedSolves: [], writtenOver: () => null, spotPlayers: () => 2,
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
    state, $: () => button, syncRunState() {}, syncSolveActions() {}, browser: { renderEmptyState() {} },
    loadPicked: () => { loads++; return new Promise(done => { opened = done; }); },
  };
  const names = ['whileBusy', 'whileOpening', 'loadSolve', 'buildTree', 'startSolve'];
  const [, , load, build, solve] = new Function('page', `with (page) { ${names.map(cut).join('')}; return [${names}]; }`)(page);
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
  const from = app.indexOf('function betSizing('), to = app.indexOf('\n}\n', app.indexOf('function spotFingerprint(', from)) + 3;
  assert.ok(from > 0 && to > from);
  const state = { board: ['Ah', '2h', '3s'] };
  const page = {
    state, setupPlayers: 2, serverKeepsPositions: false,
    postflopIcm: { request() {} }, postflopSide: { request() {} },
    isThreeWay: () => false, isMultiway: () => false, collectSizes: () => [], editor: { textFor: i => (i ? 'KK' : 'AA') },
    $: () => ({ value: '10', checked: true }), allinThresholdRequest: Number, allinThresholdPercent: Number,
    icmFingerprint: () => null, sideFingerprint: () => null, boardCards: text => text.match(/../g),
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
// ----- a save is open but SETUP cannot be filled: that is said, and a refreshed page still opens with the spot that is loaded -----
{
  const said = [], kept = [];
  await new Function('page', `with (page) { ${part('async function showOpened')} return showOpened(2, { saved: true, from: 'the loaded solve' }); }`)({
    state: {}, labCheckedFor: '', clearError() {}, pollStatus: async () => {}, $: () => ({ classList: { contains: () => false } }),
    api: { status: async () => ({ spot_request: {} }) }, browser: { reset() {}, setPositions() {} },
    localStorage: { setItem: key => kept.push(key) }, applySpotToSetup: async () => { throw new Error('no answer'); },
    reportError: (e, retry, what) => said.push(`${what}: ${e.message}`),
  });
  assert.deepEqual([said, kept], [['SETUP not updated: no answer'], ['gtopen-last-spot']]);
}
// ----- OPEN IN BROWSE from a report or a hand, and a spot picked from the Preflop Lab's: what fails is said, and RETRY tries it again -----
{
  let did = [], failing = '', said = null, pick, from;
  const step = (name, out = true) => async (...given) => {
    if (failing === name) throw new Error(`${name} failed`);
    if (/^(applySpot|fillMultiwayForm)$/.test(name)) ({ from } = given.at(-1));
    did.push(name);
    return out;
  };
  const page = {
    applySpot: step('applySpot'), fillMultiwayForm: step('fillMultiwayForm'), buildTree: step('buildTree'), browsePath: step('browsePath', ['its place']),
    applyExportedSpot: step('applyExportedSpot'), applyExportedThreeWay: step('applyExportedThreeWay'),
    startSolve: () => did.push('startSolve'), showTab: tab => did.push(tab), roomFor: () => true, state: {}, api: {}, browser: {},
    isMultiway: spot => !!spot.ranges, spotPlayerCount: spot => spot.ranges.length, setSetupPlayers() {}, refreshSession() {}, toast() {},
    reportError: (e, retry) => { said = { message: e.message, retry }; },
    pflSpots: () => [{ oop_pos: 'BB' }, { positions: ['SB', 'BB', 'CO'] }], $: () => sel,
  };
  const sel = { value: '', addEventListener: (_, listener) => { pick = async v => { sel.value = v; await listener(); }; } };
  const [openReportSpot, openHandSpot] = new Function('page', `with (page) { ${part('async function openReportSpot')} ${app.slice(app.indexOf('async function openHandSpot'), app.indexOf('const reports = initReports('))}
    ${part("$('preset-select').addEventListener('change'")}); return [openReportSpot, openHandSpot]; }`)(page);
  const hand = { spot: { starting_pot: 6 }, board: 'AhKd2c', menus: [{}], steps: [], player: 1, cell: 'AA' };
  const solved = ['startSolve', 'browse'];
  for (const [open, stops, ends, named] of [
    [() => openReportSpot({ starting_pot: 6 }, 'AhKd2c', [1]), ['applySpot'], solved, "the report's spot"],
    [() => openHandSpot(hand), ['applySpot', 'browsePath'], solved, 'the hand from My Hands'],
    [() => openHandSpot({ ...hand, spot: { ranges: ['AA', 'KK', 'QQ'] } }), ['fillMultiwayForm', 'browsePath'], solved, 'the hand from My Hands'],
    [() => pick('pfl:0'), ['applyExportedSpot'], ['applyExportedSpot']],
    [() => pick('pfl:1'), ['applyExportedThreeWay'], ['applyExportedThreeWay']],
  ]) {
    for (const at of stops) {
      did = []; said = null; failing = at; from = undefined;
      await open();
      assert.equal(said?.message, `${at} failed`);
      assert.ok(!did.includes('startSolve') && !did.includes('browse'), 'nothing is solved or shown');
      did = []; failing = '';
      await said.retry();
      assert.deepEqual(did.slice(-ends.length), ends);
      assert.equal(from, named, 'undo in SETUP says which spot brought the ranges');
    }
  }
  assert.deepEqual([page.browser.path, page.browser.player, page.browser.selectedCell], [['its place'], 1, 'AA']);
}
// ----- a spot's ranges go into SETUP together: with one that cannot be read there are none, and never the ones of the spot before -----
{
  const PAIRS = ['AA', 'KK', 'QQ', 'JJ'], box = () => new El('input');
  globalThis.fetch = async (_, { body }) => {
    const at = PAIRS.indexOf(JSON.parse(body).text.toUpperCase()), weights = Array(1326).fill(0);
    if (at < 0) return reply(400, { error: 'no such hand' });
    for (const [a, b] of cellCombos(cellInfo(at, at))) weights[comboIndex(a, b)] = 1;
    return reply(200, { weights });
  };
  const editor = new RangeEditor(new El('div'), { textEl: box(), countEl: box(), brushEl: box(), brushValEl: box(), slots: 9 });
  let lit = 0;
  const page = {
    editor, setupPlayers: 2, THREE_SLOT: 2, FOUR_SLOT: 5, firstSlot: n => [0, 0, 0, 2, 5][n], selectRangeTab: slot => { lit = slot; editor.setPlayer(slot); },
    isMultiway: spot => !!spot.ranges, spotPlayerCount: spot => spot.ranges?.length || 2, setSetupPlayers: n => { page.setupPlayers = n; },
  };
  // whatever else of the page these functions touch takes everything and does nothing
  const rest = new Proxy(function () {}, { get: (_, k) => (k === 'then' ? undefined : rest), apply: () => rest, set: () => true });
  const scope = new Proxy(page, { has: (t, k) => k in t || !(k in globalThis), get: (t, k) => (k in t ? t[k] : typeof k === 'symbol' ? undefined : rest) });
  const put = new Function('page', `with (page) { ${['async function putRanges', 'async function applyExportedSpot', 'async function applyExportedThreeWay', 'let restoredFour = []',
    'async function fillMultiwayForm', 'async function applySpotToSetup', 'async function applySpot('].map(x => (app.includes(x) ? part(x) : '')).join('')}
    return { applyExportedSpot, applyExportedThreeWay, applySpotToSetup, applySpot, fillMultiwayForm }; }`)(scope);
  const two = ([range_oop, range_ip]) => ({ range_oop, range_ip });
  const from = 'the loaded solve', lab = 'the Preflop Lab spot';
  for (const [what, first, n, fill, named = from] of [
    ['a report or a hand', 0, 2, r => put.applySpot(two(r), 'AhKd2c', { from })],
    ['a spot of the Preflop Lab', 0, 2, r => put.applyExportedSpot(two(r)), lab],
    ['one of three players', 2, 3, r => put.applyExportedThreeWay({ positions: ['SB', 'BB', 'CO'], stacks_bb: [9, 9, 9], ranges: r }), lab],
    ['a save', 0, 2, r => put.applySpotToSetup(two(r), { from })],
    ['a save of three players', 2, 3, r => put.applySpotToSetup({ ranges: r }, { from })],
    ['a save of four', 5, 4, r => put.applySpotToSetup({ ranges: r }, { from })],
  ]) {
    const held = () => Array.from({ length: n }, (_, i) => editor.textFor(first + i));
    // what the page starts with, or the spot the server holds then, is no step for undo
    await put.fillMultiwayForm({ ranges: PAIRS.slice(0, n).reverse() });
    await put.applySpotToSetup(n > 2 ? { ranges: PAIRS.slice(0, n).reverse() } : two(['KK', 'AA']));
    page.selectRangeTab(first + 1);
    assert.equal(editor.step('undo'), false, what);
    await fill(PAIRS.slice(0, n));
    assert.deepEqual(held(), PAIRS.slice(0, n), what);
    assert.deepEqual([lit, editor.player], [first, first], `${what}: the first tab is lit, and its range on show`);
    await assert.rejects(fill([...PAIRS.slice(1, n), '??']), /no such hand/, what);
    assert.deepEqual(held(), Array(n).fill(''), `${what}: BUILD TREE then says that a range is empty`);
    // undo: back to the spot before the one that could not be read, and to the ranges before that one, each in one step
    assert.deepEqual(editor.past[first].map(step => step.from), [named, named], what);
    assert.ok(editor.step('undo'));
    assert.deepEqual(held(), [PAIRS[0], ...Array(n - 1).fill('')], `${what}: only the range on show goes back`);
    assert.ok(editor.step('undo'));
    assert.equal(editor.textFor(first), PAIRS[n - 1], what);
  }
  // a save's own way of writing them stays: SETUP does not look edited
  await put.applySpotToSetup(two(['aa', 'kk']));
  await put.applySpotToSetup({ ranges: ['aa', 'kk', 'qq'] });
  assert.deepEqual([0, 1, 2, 3, 4].map(i => editor.textFor(i)), ['aa', 'kk', 'aa', 'kk', 'qq']);
  const at = app.indexOf('const rangesReady = '), begin = app.slice(at, app.indexOf('\n})();', at) + 6);
  for (const [bad, sizes] of [[[2], '2'], [[3], '3'], [[2, 3], '2 and 3']]) {
    const errors = [];
    Object.assign(page, { setupPlayers: 2, lastSpot: two(['aa', bad.includes(2) ? '??' : 'kk']),
      lastSpot3: { ranges: ['aa', 'kk', bad.includes(3) ? '??' : 'qq'] }, reportError: (e, _, what) => errors.push(what) });
    page.selectRangeTab(1);
    await new Function('page', `with (page) { ${part('async function putRanges')} ${begin} return rangesReady; }`)(scope);
    assert.deepEqual([0, 1].map(i => editor.textFor(i)), bad.includes(2) ? ['', ''] : ['aa', 'kk']);
    assert.deepEqual([2, 3, 4].map(i => editor.textFor(i)), bad.includes(3) ? ['', '', ''] : ['aa', 'kk', 'qq']);
    assert.deepEqual(errors, [`Could not restore the ranges for ${sizes} players`]);
    assert.deepEqual([lit, editor.player], [1, 1]);
  }
}
console.log('open in browse: ok');
