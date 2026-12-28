// The Preflop Lab's model editor (web/js/preflop_lab.js) on the page's own
// index.html against a small server made up here: what SAVE PLAYER says is
// where it can be read, and the editor opens whatever the form's sizes are.
// node tools/test_model_editor.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { reply, until, wait, words } from './mini_dom.mjs';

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
const saved = [], built = { session_id: 's', revision: 0, lock_count: 0, locks_moved: false };
globalThis.fetch = async (url, opt = {}) => {
  const what = String(url).split('?')[0].replace('/api/preflop/', '');
  const answer = {
    '/api/version': { version: '1', server_level: 99 }, status: status || { ...built, state: 'idle', iteration: 0 }, node: root, solve: { ok: true }, capabilities: {}, estimate: { ok: true, nodes: 1000, mem_bytes: 1e6 },
    spot: { nodes: 1000, lock_state: built }, archetypes: [], profiles: saved, scenarios: [], saves: [],
    generate: { profile: { buckets: Array.from({ length: 5 }, () => chart), response: {} }, implied: { vpip: 25, pfr: 18, threebet: 6, cont_vs_raise: 16, cont_vs_3bet: 50 } },
  }[what];
  if (what === 'session') return { ok: false, status: 400, text: async () => 'no preflop game built yet' };
  if (what === 'solve') status = { ...built, revision: 1, state: 'running', iteration: 0 };
  if (what === 'profiles/save') { saved.push(JSON.parse(opt.body).name); return reply(200, { ok: true }); }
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

// ----- a size that cannot be read: the editor opens all the same -----
const size = document.querySelectorAll('input').find(e => /^4-bet and later multipliers; empty uses the 3-bet/.test(e.getAttribute('aria-label')));
size.value = '2.5x'; await size.fire('input');
await newModel();
assert.equal(words($('pfe-paint-caption')), 'Painting UNOPENED · first in', 'the chart can be painted');
assert.match(says(), /^Build and solve a Preflop game first/);
await $('pfe-close').click();
size.value = ''; await size.fire('input');

// ----- no game yet, no name -----
await newModel();
await $('pfe-save').click();
assert.match(says(), /^Build and solve a Preflop game first/);
$('pfe-name').value = '';
await $('pfe-save').click();
assert.equal(says(), 'Give the model a name before saving');
await $('pfe-close').click();

// ----- a solved game: saved -----
await els.build.click();
await wait(20);
await els.solve.click();
await until('the solve is seen running', () => !els.stop.classList.contains('hidden'));
status = { ...status, state: 'done', iteration: 500, published_iteration: 500, gap_total: 0.004 };
await until('its end is seen', () => els.stop.classList.contains('hidden'));
await newModel();
$('pfe-name').value = 'Sunday reg';
await $('pfe-save').click();
assert.deepEqual(saved, ['Sunday reg']);
assert.equal(says(), 'Model "Sunday reg" saved');

assert.deepEqual(lost, []);
console.log('model editor: ok');
process.exit(0);
