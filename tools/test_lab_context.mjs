// node tools/test_lab_context.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { reply, until } from './mini_dom.mjs';
import { chips, labCandidates, findLabExport, labBrowseContext, labSegments } from '../web/js/lab_context.js';

// SETUP rewrites a range's text; here: upper case, no spaces
const setupText = async t => { if (t === 'bad') throw new Error('parse'); return t.replace(/\s+/g, '').toUpperCase(); };

const older = { name: 'BB vs CO · old', oop_pos: 'BB', ip_pos: 'CO', pot_bb: 5.5, eff_stack_bb: 97.5,
  range_oop: 'aa, kk', range_ip: 'qq', segments: [{ pos: 'CO', label: 'raise 2.5' }],
  villains: { oop: null, ip: { name: 'Maniac Alt', stats: {} } }, aggressor: 1, pot_type: 'srp' };
const newer = { ...older, name: 'BB vs CO · new', villains: { oop: null, ip: { name: 'Nit', stats: {} } } };
const other = { ...older, name: 'other', range_ip: 'jj' };
const three = { name: '3 players', positions: ['SB', 'BB', 'CO'], ranges: ['aa', 'kk', 'qq'], pot_bb: 8.004, stacks_bb: [97.5, 97.5, 40.126],
  villains: [null, { name: 'Nit', stats: {} }, null], aggressor: 2, pot_type: 'single_raised' };
const req3 = { ranges: ['AA', 'KK', 'QQ'], starting_pot: 8.004, stacks: [97.5, 97.5, 40.126] };
const bad = { ...older, name: 'bad', range_oop: 'bad' };
const req = { range_oop: 'AA,KK', range_ip: 'QQ', starting_pot: 5.5000000001, effective_stack: 97.5 };

// pot and stack narrow the list, and so does the number of players
assert.deepEqual(labCandidates([three, older, other], req).map(s => s.name), ['BB vs CO · old', 'other']);
assert.deepEqual(labCandidates([older], { ...req, starting_pot: 6 }), []);
assert.deepEqual(labCandidates([older], { ...req, effective_stack: 100 }), []);
assert.deepEqual(labCandidates([older], { ranges: ['AA', 'KK', 'QQ'], starting_pot: 5.5 }), []);
assert.deepEqual(labCandidates([older, three], req3), [three]);
// solves from before 1.135.6 hold the cents SETUP showed then
assert.deepEqual(labCandidates([three], { ...req3, starting_pot: 8, stacks: [97.5, 97.5, 40.13] }), [three]);
assert.deepEqual(labCandidates([three], { ...req3, starting_pot: 8.005 }), []);
// SETUP shows chips without the noise of adding them up
assert.equal(chips(7.6000000000000005), 7.6);
assert.equal(chips(8.001), 8.001);
const bba = { ...three, pot_bb: 6.75, stacks_bb: [8.5, 8, 18], icm: { before_hand: [10.5, 10.75, 20] } };
const ante = { ...bba, icm: { before_hand: [10.75, 10.25, 20.25] } };
assert.deepEqual(labCandidates([bba, ante], { ...req3, starting_pot: 6.75, stacks: bba.stacks_bb, icm: ante.icm }), [ante]);
assert.deepEqual(labCandidates([three], { ...req3, stacks: [97.5, 97.5, 40] }), []);
assert.deepEqual(labCandidates([three], { ...req3, ranges: ['AA', 'KK', 'QQ', 'JJ'], stacks: [97.5, 97.5, 40.13, 40] }), []);
assert.deepEqual(labCandidates(null, req), []);
assert.deepEqual(labCandidates([older], null), []);

// ranges are compared as SETUP writes them; the first (newest) match wins
assert.equal((await findLabExport([bad, other, newer, older], req, setupText)).name, 'BB vs CO · new');
assert.equal(await findLabExport([other, three], req, setupText), null);
assert.equal(await findLabExport([older], { ...req, range_ip: 'QQ,JJ' }, setupText), null);
assert.equal(await findLabExport([], req, setupText), null);
assert.equal(await findLabExport([older, { ...three, ranges: ['aa', 'kk', 'jj'] }, three], req3, setupText), three);

// Browse gets the line and the models, not the ranges. An export from before
// 1.104 names the models of two players oop and ip.
assert.deepEqual(labBrowseContext(older), { potBb: 5.5, effStackBb: 97.5,
  segments: older.segments, villains: [null, older.villains.ip], aggressor: 1, pot_type: 'srp' });
assert.deepEqual(labBrowseContext(three).villains, three.villains);
assert.equal(labBrowseContext(three).aggressor, 2);
assert.deepEqual(labBrowseContext({ pot_bb: 3, eff_stack_bb: 50 }),
  { potBb: 3, effStackBb: 50, segments: [], villains: null, aggressor: null, pot_type: null });

// the line before the flop: who put money in. Folds are left out, and a seat has the name the results give it
const steps = [{ pos: 'UTG', label: 'Straddle 2 bb', kind: 'straddle' }, { pos: 'CO', label: 'Fold', kind: 'fold' },
  { pos: 'BTN', label: 'Raise 5 bb', kind: 'raise' }, { pos: 'SB', label: 'Call 4.5 bb', kind: 'call' },
  { pos: 'BB', label: 'Fold', kind: 'fold' }, { pos: 'UTG', label: 'Call 3 bb', kind: 'call' }];
assert.deepEqual(labSegments(steps, pos => (pos === 'UTG' ? 'UTG (str)' : pos)), [{ pos: 'UTG (str)', label: 'Straddle 2 bb' },
  { pos: 'BTN', label: 'Raise 5 bb' }, { pos: 'SB', label: 'Call 4.5 bb' }, { pos: 'UTG (str)', label: 'Call 3 bb' }]);
assert.deepEqual(labSegments([]), []);
// three players take their line to Browse as two do; an export from before 1.107 has none
const sent = { ...three, segments: labSegments(steps) };
assert.deepEqual(labBrowseContext(sent).segments, sent.segments);
assert.deepEqual(labBrowseContext(three).segments, []);

const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8').replaceAll('\r\n', '\n');
const app = web('js/app.js');
/** The code of app.js from `from` to `to`. */
const part = (from, to = '\n}\n') => { const at = app.indexOf(from), end = app.indexOf(to, at) + to.length; assert.ok(at > 0 && end > at, from); return app.slice(at, end); };

// ----- the Preflop Lab: SEND TO POSTFLOP on a flop of three gives the line, as boxes and in words -----
const lines = [];
{
  document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');
  const SEATS = ['CO', 'BTN', 'SB', 'BB'];
  const config = { positions: SEATS, posts: [0, 0, 0.5, 1], stack: 30, open_raises: [2.5], raise_mults: [3], max_raises: 2, limp: false, add_allin: false, realization: 'balanced' };
  const stamp = { session_id: 'game', revision: 1, lock_count: 0, locks_moved: false, published_iteration: 60, accuracy_iteration: 60, gap_total: 0.001, converged: true };
  // every seat acts once: the first two fold or raise, the blinds fold or call
  const acts = k => (k < 2 ? [{ kind: 'fold', label: 'Fold', to: 0, freq: 0.7 }, { kind: 'raise', label: 'Raise 2.5', to: 2.5, freq: 0.3 }]
    : [{ kind: 'fold', label: 'Fold', to: 0, freq: 0.5 }, { kind: 'call', label: 'Call 2.5', to: 2.5, freq: 0.5 }]);
  const step = (path, k) => (k < SEATS.length ? { kind: 'action', actor_pos: SEATS[k], pot: 1.5, actions: acts(k), chosen: path[k] ?? null }
    : { kind: 'pot_share', actor_pos: '', pot: 7.5, actions: [], chosen: null });
  const node = path => {
    const k = path.length, live = SEATS.map((_, i) => i >= k || path[i] > 0), history = Array.from({ length: k + 1 }, (_, i) => step(path, i));
    const all = { positions: SEATS, live, invested: [0, 2.5, 2.5, 2.5], history, publication: stamp, strategy_note: null };
    if (k < SEATS.length) return { ...all, ...step(path, k), actor: k, reach: Array(169).fill(1), reach_prob: 1, strategy: acts(k).flatMap(a => Array(169).fill(a.freq)), locks: [], locks_moved: false };
    return { ...all, kind: 'pot_share', actor: null, actor_pos: null, pot: 7.5, actions: [], exportable: false, exportable3: true, spr: 3.67, reaches_all: SEATS.map(() => Array(169).fill(1)) };
  };
  const lists = ['archetypes', 'profiles', 'scenarios', 'saves'].map(x => `/api/preflop/${x}`);
  globalThis.fetch = async (url, opt = {}) => {
    const path = String(url).split('?')[0];
    if (path === '/api/version') return reply(200, { version: '1', server_level: 99 });
    if (path === '/api/preflop/session') return reply(200, { config, seats: SEATS.map(() => ({})), state: 'done', iteration: 60, hero: null, locks: [], lock_state: stamp });
    if (path === '/api/preflop/status') return reply(200, { ...stamp, state: 'done', hero: null, iteration: 60 });
    if (path === '/api/preflop/locks') return reply(200, { locks: [], lock_state: stamp });
    if (path === '/api/preflop/node') return reply(200, node(JSON.parse(opt.body).path));
    if (path === '/api/preflop/export3') return reply(200, { pot_type: 'single_raised', positions: ['SB', 'BB', 'BTN'], ranges: ['AA', 'KK', 'QQ'], pot_bb: 7.5, stacks_bb: [27.5, 27.5, 27.5], publication: stamp });
    if (path === '/api/preflop/capabilities') return reply(200, {});
    if (lists.includes(path)) return reply(200, []);
    return reply(404, { error: 'none' });
  };
  const from = app.indexOf('initPreflopLab({');
  const els = Object.fromEntries([...app.slice(from, app.indexOf('toast,', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], document.getElementById(m[2])]));
  const { initPreflopLab } = await import('../web/js/preflop_lab.js');
  const errors = [];
  initPreflopLab({ els, onExport() {}, onExport3: (ex, line) => lines.push([ex, line]), toast: (text, bad) => { if (bad) errors.push(text); }, gotoSetup() {} });
  const taken = () => els.ribbon.querySelectorAll('.hist-chip.taken').length;
  await until('the game on the page', () => els.ribbon.querySelectorAll('.hist-chip').length === 2);
  for (const [k, choice] of [0, 1, 1, 1].entries()) {
    await els.ribbon.querySelectorAll('.hist-seg').at(-1).querySelectorAll('.hist-chip')[choice].click();
    await until(`step ${k + 1} of the line`, () => taken() >= k + 1 && els.ribbon.querySelectorAll('.hist-seg').length === k + 2);
  }
  await until('the flop can be sent', () => !els.exportBtn.disabled);
  await els.exportBtn.fire('click');
  await until('sent', () => lines.length === 1);
  const [[ex, line]] = lines;
  assert.deepEqual(ex.segments, [{ pos: 'BTN', label: 'Raise 2.5 bb' }, { pos: 'SB', label: 'Call 2 bb' }, { pos: 'BB', label: 'Call 1.5 bb' }], 'the fold is no box');
  assert.equal(line, 'CO Fold \u00b7 BTN Raise 2.5 bb \u00b7 SB Call 2 bb \u00b7 BB Call 1.5 bb');
  assert.deepEqual([ex.positions, ex.aggressor], [['SB', 'BB', 'BTN'], 2], 'with what the models need, as before');
  assert.deepEqual(errors, []);
}

// ----- SEND TO POSTFLOP to SETUP and back out to BUILD: one chip can decide a knockout -----
{
  const ex = { ...three, pot_bb: 6.003, stacks_bb: [8.001, 8, 18] };
  const page = {
    chips,
    $: id => document.getElementById(id), state: { board: ['Ks', '9d', '4c'] },
    treeWindow: { hideNotes() {} }, setSetupPlayers() {}, setupPlayers: 3, SEAT_DEFAULTS: ex.positions,
    cleanName: x => x, postflopIcm: { set() {}, request() {} }, postflopSide: { set() {}, request() {} },
    putRanges() {}, THREE_SLOT: 2, syncSeatNames() {}, selectRangeTab() {}, showExportNote() {},
    preflopKey() {}, showTab() {}, refreshSession() {}, labContextOfOpenSpot() {},
    rangeFor: i => ex.ranges[i], multiwaySizes() {},
  };
  const { send, request } = new Function('page', `with (page) {
    ${part('const seatDefaults =', '\n\n')}
    ${part('async function applyExportedThreeWay(')}
    ${part('function currentSpotRequest(')}
    return { send: applyExportedThreeWay, request: currentSpotRequest };
  }`)(page);
  await send(ex);
  const spot = request();
  assert.deepEqual(spot.stacks, ex.stacks_bb);
  assert.equal(spot.starting_pot, ex.pot_bb);
  assert.deepEqual(labCandidates([{ ...ex, stacks_bb: [8, 8, 18] }, ex], spot), [ex]);
}

// ----- "from Preflop Lab…" in SETUP: a spot of three players is named by its line, so one line is one entry -----
{
  let kept = [];
  const page = {
    chips,
    pflSpots: () => kept, localStorage: { setItem: (key, text) => { assert.equal(key, 'gtopen-pfl-spots'); kept = JSON.parse(text); } },
    refreshPresetDropdown() {}, applyExportedThreeWay: async () => {}, toast() {},
  };
  const { onExport3 } = new Function('page', `with (page) { return { ${part('  onExport3: async', '\n  },\n')} }; }`)(page);
  const flop = pot_bb => ({ positions: ['SB', 'BB', 'BTN'], pot_bb });
  await onExport3(flop(22.5), 'BTN Raise 2.5 bb \u00b7 SB 3-bet 7.5 bb \u00b7 BB Call 6.5 bb \u00b7 BTN Call 5 bb');
  await onExport3(flop(22.5), 'BTN Raise 2.5 bb \u00b7 SB Call 2 bb \u00b7 BB 3-bet 7.5 bb \u00b7 BTN Call 5 bb \u00b7 SB Call 5 bb');
  assert.deepEqual(kept.map(sp => sp.name), ['SB vs BB vs BTN \u00b7 22.5bb pot \u00b7 BTN Raise 2.5 bb \u00b7 SB Call 2 bb \u00b7 BB 3-bet 7.5 bb \u00b7 BTN Call 5 bb \u00b7 SB Call 5 bb',
    'SB vs BB vs BTN \u00b7 22.5bb pot \u00b7 BTN Raise 2.5 bb \u00b7 SB 3-bet 7.5 bb \u00b7 BB Call 6.5 bb \u00b7 BTN Call 5 bb'], 'the same players and pot, two lines');
  // the same line again, after more solving, takes its place
  await onExport3({ ...flop(22.5), ranges: ['AA'] }, 'BTN Raise 2.5 bb \u00b7 SB 3-bet 7.5 bb \u00b7 BB Call 6.5 bb \u00b7 BTN Call 5 bb');
  assert.deepEqual(kept.map(sp => sp.ranges), [['AA'], undefined]);
  await onExport3(flop(22.501), 'BTN Raise 2.5 bb \u00b7 SB 3-bet 7.5 bb \u00b7 BB Call 6.5 bb \u00b7 BTN Call 5 bb');
  assert.deepEqual(kept.map(sp => sp.pot_bb), [22.501, 22.5, 22.5], 'a different pot keeps its own entry');
}

// ----- an export of the very spot that is open: Browse gets its hand at once, no tree is built for it -----
{
  const read = [];
  const page = {
    chips,
    state: { built: true, builtFingerprint: 'the spot', builtSpot: req3 }, browser: { preflop: null, refresh: () => read.push('Browse') },
    findLabExport, labBrowseContext, setupTextOf: setupText, $: () => ({ classList: { contains: () => true } }),
  };
  const open = new Function('page', `with (page) { ${part('async function labContextOfOpenSpot(')} return labContextOfOpenSpot; }`)(page);
  await open(sent);
  assert.deepEqual([page.browser.preflop.segments, read], [sent.segments, ['Browse']], 'a browser that never had the export');
  // one that was sent before the line was kept gives way to the same spot sent again
  page.browser.preflop = labBrowseContext(three);
  await open(sent);
  assert.deepEqual(page.browser.preflop.segments, sent.segments);
  // ... and does not take the line away again when it is picked from the list
  await open(three);
  assert.deepEqual(page.browser.preflop.segments, sent.segments);
  // an export of another spot waits for its tree: what is open keeps its own
  const mine = page.browser.preflop;
  await open({ ...sent, pot_bb: 9, segments: [] });
  await open(older);
  assert.equal(page.browser.preflop, mine);
  // nothing is open, or another tree was built while the ranges were read
  for (const [state, setupTextOf] of [[{ built: false }, setupText],
    [page.state, async text => { page.state.builtFingerprint = 'another spot'; return setupText(text); }]]) {
    Object.assign(page, { state: { ...page.state, ...state }, setupTextOf });
    page.browser.preflop = null;
    await open(sent);
    assert.equal(page.browser.preflop, null);
  }
}

// ----- the line under the ranges about the preflop solve stands with the ranges it is about -----
{
  document.body.innerHTML = '<section id="panel-ranges"></section>';
  const note = () => document.getElementById('setup-preflop-preview');
  const shown = () => note() && !note().classList.contains('hidden');
  // whatever else of the page these functions touch takes everything and does nothing
  const rest = new Proxy(function () {}, { get: (_, k) => (k === 'then' ? undefined : rest), apply: () => rest, set: () => true });
  const asked = [];
  const page = {
    chips,
    $: id => (/^(setup-preflop-preview|panel-ranges)$/.test(id) ? document.getElementById(id) : rest),
    exportPublicationLabel: publication => (publication ? `Preflop source: iteration ${publication.published_iteration}` : ''),
    isMultiway: spot => !!spot.ranges, spotPlayerCount: spot => spot.ranges?.length || 2, labContextOfOpenSpot: ex => asked.push(ex),
  };
  const scope = new Proxy(page, { has: (t, k) => k in t || !(k in globalThis), get: (t, k) => (k in t ? t[k] : typeof k === 'symbol' ? undefined : rest) });
  const setup = new Function('page', `with (page) { ${['function showExportNote(', 'async function applyExportedSpot(', 'async function applyExportedThreeWay(',
    'async function fillMultiwayForm(', 'async function applySpotToSetup(', 'async function applySpot('].map(x => part(x)).join('')}
    return { applyExportedSpot, applyExportedThreeWay, fillMultiwayForm, applySpotToSetup, applySpot }; }`)(scope);
  const publication = { published_iteration: 60 };
  const two = { range_oop: 'AA', range_ip: 'KK', publication }, flop3 = { ...three, publication };
  for (const [what, send, players] of [['three players', () => setup.applyExportedThreeWay(flop3), 3], ['two players', () => setup.applyExportedSpot(two), 2]]) {
    await send();
    assert.equal(asked.pop(), players === 3 ? flop3 : two, `${what}: it may be the spot that is open`);
    assert.ok(shown(), what);
    assert.equal(note().textContent, 'Preflop source: iteration 60');
    // with Players on another number the ranges on show are other ones (the page hides `only-2` and `only-3` then)
    assert.deepEqual([...note().classList].filter(c => /^only-/.test(c)), [`only-${players}`], what);
    for (const [way, fill] of [['a hand of My Hands that three players saw', () => setup.fillMultiwayForm({ ranges: ['AA', 'KK', 'QQ'] })],
      ['a save', () => setup.applySpotToSetup({ range_oop: 'AA', range_ip: 'KK' })], ['a save of three players', () => setup.applySpotToSetup({ ranges: ['AA', 'KK', 'QQ'] })],
      ['a report or a hand', () => setup.applySpot({ range_oop: 'AA', range_ip: 'KK' }, 'AhKd2c')]]) {
      await send();
      await fill();
      assert.ok(!shown(), `${what}, then ${way}`);
    }
  }
  // charts that were not solved here say nothing about a solve
  await setup.applyExportedThreeWay(three);
  assert.ok(!shown());
  assert.equal(document.querySelectorAll('#setup-preflop-preview').length, 1);
}

console.log('lab context: ok');
process.exit(0); // (the Preflop Lab keeps asking for its status)
