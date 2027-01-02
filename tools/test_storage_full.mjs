// A browser whose storage is full refuses to write, and only that: a tree and a preflop game are built all the same, so
// SOLVE goes on with them, and a spot of the Preflop Lab still goes to SETUP.
// node tools/test_storage_full.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { reply, wait } from './mini_dom.mjs';

const lost = [];   // rejections nobody caught
process.on('unhandledRejection', e => lost.push(e));
const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8').replaceAll('\r\n', '\n');
document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');

const SEATS = ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'];
const acts = [{ kind: 'fold', label: 'Fold', freq: 0.8 }, { kind: 'raise', label: 'Raise 2.5 bb', to: 2.5, freq: 0.2 }];
function node(path) {
  const i = path.length, at = k => ({ kind: 'action', actor: k, actor_pos: SEATS[k], pot: 1.5, actions: acts });
  return {
    ...at(i), positions: SEATS, live: SEATS.map((_, k) => k >= i), invested: [0, 0, 0, 0, 0.5, 1], reach: Array(169).fill(1), reach_prob: 1,
    strategy: acts.flatMap(a => Array(169).fill(a.freq)), locks: [], locks_moved: false, publication: { state: 'final', iteration: 500 },
    history: SEATS.slice(0, i + 1).map((_, k) => ({ ...at(k), chosen: path[k] ?? null })),
  };
}
let status = { state: 'idle', iteration: 0 };
const lists = ['archetypes', 'profiles', 'scenarios', 'saves'].map(x => `/api/preflop/${x}`);
globalThis.fetch = async (url, opt = {}) => {
  const path = String(url).split('?')[0];
  if (path === '/api/version') return reply(200, { version: '1', server_level: 99 });
  if (path === '/api/preflop/session') return { ok: false, status: 400, text: async () => 'no preflop game built yet' };
  if (path === '/api/preflop/status') return reply(200, status);
  if (path === '/api/preflop/estimate') return reply(200, { ok: true, nodes: 1000, mem_bytes: 1e6 });
  if (path.startsWith('/api/preflop/spot')) return reply(200, { nodes: 1000, lock_state: { session_id: 's', revision: 0, lock_count: 0, locks_moved: false } });
  if (path === '/api/preflop/node') return reply(200, node(JSON.parse(opt.body).path));
  if (path === '/api/preflop/solve') return reply(200, { ok: true });
  if (path === '/api/preflop/capabilities') return reply(200, {});
  if (path === '/api/preflop/export') return reply(200, { oop_pos: 'BB', ip_pos: 'BTN', pot_bb: 5.5 });
  if (lists.includes(path)) return reply(200, []);
  return reply(404, { error: 'none' });
};

const { initPreflopLab } = await import('../web/js/preflop_lab.js');
// the same boxes as app.js gives it
const app = web('js/app.js'), from = app.indexOf('initPreflopLab({');
const els = Object.fromEntries([...app.slice(from, app.indexOf('toast,', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], document.getElementById(m[2])]));
const errors = [];
initPreflopLab({ els, onExport: async () => { throw new Error('no answer'); }, onExport3() {}, toast: (text, bad) => { if (bad) errors.push(text); }, gotoSetup() {} });
await wait(50);
// a browser whose storage is full: what the page cannot note there is no reason to call the game not built
const { setItem } = localStorage;
localStorage.setItem = () => { throw new Error('The quota has been exceeded.'); };
await els.build.click();
await wait(20);
localStorage.setItem = setItem;
assert.deepEqual(errors, []);
// SEND TO POSTFLOP that SETUP cannot take is said
await els.exportBtn.fire('click');
assert.deepEqual(errors, ['no answer']);

// ----- SETUP: a tree, and the spots the Preflop Lab sends -----
const part = (from, to) => { const at = app.indexOf(from), end = app.indexOf(to, at) + to.length; assert.ok(at > 0 && end > at, from); return app.slice(at, end); };
const sent = [], nothing = () => {};
const page = {
  localStorage: { getItem: () => null, setItem() { throw new Error('The quota has been exceeded.'); } },
  $: () => ({ classList: { contains: () => false } }), state: {}, browser: { reset() {}, setPositions() {} }, editor: { settle() {} }, pflSpots: () => [],
  firstSlot: () => 0, spotPlayerCount: () => 2, chips: x => x,
  api: { buildSpot: async () => ({}) }, currentSpotRequest: () => ({ range_oop: 'AA', range_ip: 'KK' }), labCheckedFor: null, positionsReady: null,
  applyExportedSpot: ex => { sent.push(ex.name); }, applyExportedThreeWay: ex => { sent.push(ex.name); },
};
for (const name of ['refreshSession', 'clearError', 'toast', 'pollStatus', 'isThreeWay', 'spotFingerprint', 'positionNames', 'updateIps', 'reportError', 'refreshPresetDropdown']) page[name] = nothing;
const { buildTree, onExport, onExport3 } = new Function('page', `with (page) { ${part('async function buildTree', '\n}\n')}
  return { buildTree, ${part('  onExport3: async', '\n  },\n')} ${part('  onExport: async', '\n  },\n')} }; }`)(page);
assert.equal(await buildTree(), true);
await onExport({ oop_pos: 'BB', ip_pos: 'BTN', pot_bb: 5.5 }, 'BTN raises, BB calls');
await onExport3({ positions: ['SB', 'BB', 'BTN'], pot_bb: 7.5 }, 'BTN raises, both call');
assert.equal(sent.length, 2);

assert.deepEqual(lost, []);
console.log('storage full: ok');
process.exit(0);
