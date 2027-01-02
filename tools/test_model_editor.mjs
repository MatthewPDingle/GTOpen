// The Preflop Lab's model editor (web/js/preflop_lab.js) on the page's own
// index.html against a small server made up here: what SAVE PLAYER says is
// where it can be read, and the editor opens whatever the form's sizes are.
// node tools/test_model_editor.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { reply, until, wait, words } from './mini_dom.mjs';
import { NEEDS_SERVER_LEVEL } from '../web/js/version.js';

assert.ok(NEEDS_SERVER_LEVEL >= 69, 'page must require a server with fold_to_4bet');

const lost = [];   // rejections nobody caught
process.on('unhandledRejection', e => lost.push(e));
const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8').replaceAll('\r\n', '\n');
document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');
const $ = id => document.getElementById(id);

const SEATS = ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'], acts = [{ kind: 'fold', label: 'Fold', freq: 1 }];
const root = {
  kind: 'action', actor: 0, actor_pos: 'UTG', pot: 1.5, actions: acts, positions: SEATS, live: SEATS.map(() => true), invested: [0, 0, 0, 0, 0.5, 1],
  reach: Array(169).fill(1), reach_prob: 1, strategy: Array(169).fill(1), locks: [], publication: { state: 'final', iteration: 500 },
  history: [{ kind: 'action', actor: 0, actor_pos: 'UTG', pot: 1.5, actions: acts, chosen: null }],
};
const chart = { call: Array(169).fill(0), raise: Array(169).fill(0.2), jam: Array(169).fill(0) };
let status = null;   // of the game that is built
let serverLevel = 68; // start on the last server without a separate 4-bet response
let positions;
const generated = [], inspections = [];
// Old servers return the whole saved file, but would discard a new range on Apply.
const files = new Map([
  ['Shared', { name: 'Shared', buckets: Array(5).fill(chart) }],
  ['Separate', { name: 'Separate', buckets: Array(5).fill(chart), response: { vs_4bet: chart } }],
]);
const saved = [...files.keys()], built = { session_id: 's', revision: 0, lock_count: 0, locks_moved: false };
globalThis.fetch = async (url, opt = {}) => {
  const what = String(url).split('?')[0].replace('/api/preflop/', '');
  const answer = {
    '/api/version': { version: '1', server_level: serverLevel }, status: status || { ...built, state: 'idle', iteration: 0 }, node: root, solve: { ok: true }, capabilities: {}, estimate: { ok: true, nodes: 1000, mem_bytes: 1e6 },
    spot: { nodes: 1000, lock_state: built }, archetypes: [], profiles: saved, scenarios: [], saves: [],
  }[what];
  if (what === 'session') return { ok: false, status: 400, text: async () => 'no preflop game built yet' };
  if (what === 'spot') positions = JSON.parse(opt.body).positions;
  if (what === 'solve') status = { ...built, revision: 1, state: 'running', iteration: 0 };
  if (what === 'generate') {
    const body = JSON.parse(opt.body);
    generated.push(body);
    const {name, stats, adaptive_from} = body;
    const response = {source_stats: stats, adaptive_from};
    const implied = {vpip: 25, pfr: 18, threebet: 6, cont_vs_raise: 16, cont_vs_3bet: 100 - stats.fold_to_3bet};
    if (serverLevel >= 69 && stats.fold_to_4bet != null) {
      response.vs_4bet = {...chart, call: Array(169).fill(1 - stats.fold_to_4bet / 100), raise: Array(169).fill(0)};
      implied.cont_vs_4bet = 100 - stats.fold_to_4bet;
    }
    return reply(200, {profile: {name, buckets: Array(5).fill(chart), response}, implied});
  }
  if (what === 'model-evidence') {
    inspections.push(JSON.parse(opt.body));
    return reply(200, {kind: 'saved_policy', label: 'Stored policy', summary: 'Stored probabilities.', details: []});
  }
  if (what === 'profiles/get') return reply(200, files.get(JSON.parse(opt.body).name));
  if (what === 'profiles/save') {
    const {name, profile} = JSON.parse(opt.body);
    if (!files.has(name)) saved.push(name);
    files.set(name, profile);
    return reply(200, { ok: true });
  }
  return answer ? reply(200, answer) : reply(404, { error: 'none' });
};

const { initPreflopLab } = await import('../web/js/preflop_lab.js');
// the same boxes as app.js gives it
const app = web('js/app.js'), from = app.indexOf('initPreflopLab({');
const els = Object.fromEntries([...app.slice(from, app.indexOf('toast,', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], $(m[2])]));
initPreflopLab({ els, onExport() {}, onExport3() {}, toast() {}, gotoSetup() {} });
await wait(50);

const manager = document.querySelector('.pfl-model-manager');
Object.assign(manager, { showModal() { manager.open = true; }, close() { manager.open = false; } });
const says = () => words(manager.querySelector('.pfl-model-manager-status'));
const newModel = async () => { await manager.querySelector('[data-new-model]').click(); await wait(20); };
const openSaved = async name => {
  await manager.querySelectorAll('[data-edit-model]').find(b => b.dataset.editModel === 'saved:' + name).click();
  await until('saved player opens', () => $('pfe-name')?.value === name);
};

// ----- a size that cannot be read: the editor opens all the same -----
const size = document.querySelectorAll('input').find(e => /^4-bet and later multipliers; empty uses the 3-bet/.test(e.getAttribute('aria-label')));
size.value = '2.5x'; await size.fire('input');
await newModel();
assert.equal($('pfe-f4b').disabled, true);
assert.match($('pfe-f4b').closest('label').dataset.tip, /Restart GTOpen/);
assert.equal(words($('pfe-paint-caption')), 'Painting UNOPENED · first in', 'the chart can be painted');
assert.match(says(), /^Build and solve a Preflop game first/);
await $('pfe-close').click();
size.value = ''; await size.fire('input');

await openSaved('Shared');
assert.equal($('pfe-f4b').value, '');
assert.equal($('pfe-f4b').disabled, true);
await $('pfe-close').click();
await manager.querySelector('[data-edit-model="saved:Separate"]').click();
await until('old server refuses the new range', () => /Restart GTOpen/.test(says()));
assert.equal($('pfe-name'), null);

// ----- no game yet, no name -----
await newModel();
await $('pfe-save').click();
assert.match(says(), /^Build and solve a Preflop game first/);
$('pfe-name').value = '';
await $('pfe-save').click();
assert.equal(says(), 'Give the model a name before saving');
await $('pfe-close').click();

// ----- a solved game: saved -----
serverLevel = 69; // BUILD refreshes the server version after a restart
await els.build.click();
await wait(20);
await els.solve.click();
await until('the solve is seen running', () => !els.stop.classList.contains('hidden'));
status = { ...status, state: 'done', iteration: 500, published_iteration: 500, gap_total: 0.004 };
await until('its end is seen', () => els.stop.classList.contains('hidden'));
await newModel();
$('pfe-name').value = 'Sunday reg';
await $('pfe-save').click();
assert.deepEqual(saved, ['Shared', 'Separate', 'Sunday reg']);
assert.equal(says(), 'Model "Sunday reg" saved');
assert.equal(Object.hasOwn(files.get('Sunday reg').stats, 'fold_to_4bet'), false);
assert.equal(Object.hasOwn(generated.at(-1).stats, 'fold_to_4bet'), false);
await $('pfe-close').click();

// An old saved profile opens with a blank override. Invalid values never
// reach Generate, Copy or Save. An explicit zero must survive a round trip.
await openSaved('Sunday reg');
const fold4 = $('pfe-f4b');
assert.equal(fold4.disabled, false);
assert.equal(fold4.value, '');
assert.match(words(fold4.closest('label')), /fold to 4-bet %/);
assert.match(fold4.closest('label').dataset.tip, /Leave empty.*3-bet/);
assert.deepEqual(['type', 'min', 'max'].map(k => fold4.getAttribute(k)), ['number', '0', '100']);
const before = generated.length;
for (const bad of ['-1', '100.1', 'NaN']) {
  fold4.value = bad;
  await fold4.fire('input');
  await $('pfe-gen').click();
  await $('pfe-copyall').click();
  await $('pfe-save').click();
  assert.equal(fold4.getAttribute('aria-invalid'), 'true');
  assert.match(says(), /between 0 and 100%/);
  assert.equal(generated.length, before);
}
fold4.value = '0';
await fold4.fire('input');
await fold4.fire('change');
await $('pfe-save').click();
assert.match(says(), /GENERATE FROM STATS/, 'saved hand edits need explicit regeneration');
assert.equal(generated.length, before);
await $('pfe-gen').click();
assert.equal(generated.at(-1).stats.fold_to_4bet, 0);
assert.equal(fold4.getAttribute('aria-invalid'), 'false');
await $('pfe-save').click();
assert.equal(files.get('Sunday reg').response.source_stats.fold_to_4bet, 0);
await $('pfe-close').click();
await openSaved('Sunday reg');
assert.equal($('pfe-f4b').value, '0');

// The two grids and their undo histories must stay independent.
$('pfe-f3b').value = '35';
$('pfe-f4b').value = '75.125';
await $('pfe-gen').click();
assert.match(words($('pfe-implied')), /folds to a 4-bet 75\.1% of its 3-bets/);
await document.querySelector('#pfe-buckets button[data-b="4"]').click();
const situation = $('pfe-reraise-context');
assert.equal(situation.value, 'entered');
assert.ok(situation.querySelector('[value="vs_4bet"]'));
const selectSituation = value => { situation.value = value; situation.onchange(); };
selectSituation('vs_4bet');
assert.match(words($('pfe-paint-caption')), /VS 4-BET\+ · after raising/);
await until('4-bet policy provenance', () => inspections.at(-1)?.vs_4bet === true);
assert.equal(inspections.at(-1).cold, false);
await document.querySelector('#pfe-palette button[data-a="jam"]').click();
const cell = $('pfl-paint').querySelector('.cell');
await cell.fire('mousedown', {button: 0});
assert.ok(!$('pfe-paint-undo').classList.contains('hidden'));
selectSituation('entered');
assert.ok($('pfe-paint-undo').classList.contains('hidden'));
await $('pfe-save').click();
const edited = files.get('Sunday reg');
assert.equal(edited.stats.fold_to_3bet, 35);
assert.equal(edited.stats.fold_to_4bet, 75.125);
assert.equal(edited.response.vs_4bet.jam[cell.dataset.idx], 1);
assert.equal(edited.buckets[4].jam[cell.dataset.idx], 0);
await $('pfe-close').click();
await openSaved('Sunday reg');
assert.equal($('pfe-f4b').value, '75.125');
const startCopy = generated.length;
await $('pfe-copyall').click();
assert.deepEqual(generated.slice(startCopy).map(r => [r.seat, r.stats.fold_to_4bet]), positions.map((_, i) => [i, 75.125]));

// Clearing the override removes its policy, readback and selector.
$('pfe-f4b').value = '';
await $('pfe-gen').click();
await document.querySelector('#pfe-buckets button[data-b="4"]').click();
assert.equal($('pfe-reraise-context').querySelector('[value="vs_4bet"]'), null);
assert.doesNotMatch(words($('pfe-implied')), /folds to a 4-bet/);
await $('pfe-save').click();
assert.equal(Object.hasOwn(files.get('Sunday reg').stats, 'fold_to_4bet'), false);
assert.equal(Object.hasOwn(files.get('Sunday reg').response, 'vs_4bet'), false);

// A stale version check must not let an older backend silently save the
// original range under a new number. Restore the backend and test auto-build.
serverLevel = 68;
$('pfe-f4b').value = '100';
await $('pfe-save').click();
assert.match(says(), /Restart GTOpen/);
assert.equal(Object.hasOwn(files.get('Sunday reg').stats, 'fold_to_4bet'), false);
serverLevel = 69;
await $('pfe-f4b').fire('input');
await $('pfe-f4b').fire('change');
await until('4-bet stat auto-generates', () => words($('pfe-implied')).includes('folds to a 4-bet 100.0%'));
await $('pfe-save').click();
assert.equal(files.get('Sunday reg').stats.fold_to_4bet, 100);

// On an assigned seat the change event starts a short debounce. Going back
// immediately must still stage the edited range for Apply model.
await $('pfe-close').click();
const editSeat = () => manager.querySelector('[data-edit-seat="0"]').click();
await editSeat();
assert.equal($('pfe-f4b').value, '75.125');
$('pfe-f4b').value = '20';
await $('pfe-f4b').fire('input');
await $('pfe-f4b').fire('change');
await $('pfe-close').click();
await editSeat();
assert.equal($('pfe-f4b').value, '20');

// Clicking COPY TO ALL SEATS before the debounce fires must also regenerate seat 0.
const copyBeforeDebounce = generated.length;
$('pfe-f4b').value = '80';
await $('pfe-f4b').fire('input');
await $('pfe-copyall').click();
assert.deepEqual(
  generated.slice(copyBeforeDebounce).map(r => [r.seat, r.stats.fold_to_4bet]),
  positions.map((_, i) => [i, 80]),
);

// A measured response to a single raise does not supply fold to 4-bet.
// Adding that read must not require throwing out the measured hands.
await $('pfe-close').click();
const dataset = {site: 'Pool', rows: [{responses: {raise: 0}}], response_policies: [chart]};
files.get('Sunday reg').response.source_stats.dataset = dataset;
await openSaved('Sunday reg');
assert.equal($('pfe-f3b').disabled, true);
assert.equal($('pfe-f4b').disabled, false);
$('pfe-f4b').value = '63';
await $('pfe-gen').click();
assert.equal(generated.at(-1).stats.fold_to_4bet, 63);
assert.deepEqual(generated.at(-1).stats.dataset, dataset);

// ----- an empty box shows the number it stands for, and none where the answer goes by the size -----
await $('pfe-close').click();
await newModel();
const type = async (id, value) => { $(id).value = value; await $(id).fire('input'); };
const derived = id => $(id).closest('label').querySelector('.pfe-derived')?.hidden === false;
await type('pfe-vpip', '24');
await type('pfe-fvr', '');
await type('pfe-fsq', '');
assert.match($('pfe-fvr').placeholder, /84\.4/, '100 - 0.65 x 24');
assert.ok(derived('pfe-fvr') && derived('pfe-fsq'));
assert.ok(!$('pfe-fvrb').placeholder, 'they fold more to a big raise, how much more goes by the size');
assert.doesNotMatch($('pfe-buckets').querySelector('[data-b="2"]').dataset.tip, /every open size/);
await type('pfe-fsq', '80');
assert.ok(!derived('pfe-fsq'), 'a typed number is not a derived one');

// ----- a number for big raises counts with its size, and beside one for the others: the box says what is missing -----
const needs = $('pfe-fvrb-needs'), bands = async () => { await $('pfe-gen').click(); return generated.at(-1).stats.cont_vs_raise_bands; };
assert.ok(needs.hidden);
await type('pfe-fvrb', '90');
assert.deepEqual([needs.hidden, words(needs), await bands()], [false, 'not used without its size', null]);
await type('pfe-fvrthr', '5');
assert.deepEqual([needs.hidden, words(needs), await bands()], [false, 'not used without \u201cfold vs raise\u201d', null]);
await type('pfe-fvr', '85');
assert.deepEqual([needs.hidden, await bands()], [true, [[4.99, 15], [999, 10]]]);
await type('pfe-fvr', '');
assert.deepEqual([needs.hidden, await bands()], [false, null]);
await type('pfe-fvrb', '');
assert.ok(needs.hidden, 'empty again: they react to the size like most do');
await $('pfe-close').click();

// ----- a size box that is left empty says what that means -----
const empty = async (allin, raises) => {
  els.allin.checked = allin; await els.allin.fire('change');
  els.maxRaises.value = raises; await els.maxRaises.fire('input'); await els.maxRaises.fire('change');
  await wait(400);   // (with the estimate of the game's size)
  return [els.opens.placeholder, els.mult.placeholder];
};
assert.deepEqual(await empty(true, '3'), ['all-in', 'all-in']);
assert.deepEqual(await empty(true, '1'), ['all-in', 'no 3-bet']);
assert.deepEqual(await empty(false, '3'), ['no raise', 'no 3-bet']);

assert.deepEqual(lost, []);
console.log('model editor: ok');
process.exit(0);
