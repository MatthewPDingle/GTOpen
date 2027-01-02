// What BUILD GAME sends for a tournament game (web/js/preflop_lab.js) on the
// page's own index.html against a small server made up here. A flop three
// players see has a stack-off rate of its own and the three-player net: a new
// game gets both, a game from before keeps neither, whatever is changed on the
// form, until a scenario is picked. One without the other is never sent, and
// a server from before them gets neither.
// node tools/test_lab_prizes.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { reply, wait } from './mini_dom.mjs';
import { STACK_OFF_3P } from '../web/js/preflop_icm.js';
import { NET_3P_PRIZES_LEVEL } from '../web/js/preflop_leafnet.js';

const lost = [];   // rejections nobody caught
process.on('unhandledRejection', e => lost.push(e));
const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8');
document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');

const SEATS = ['CO', 'BTN', 'SB', 'BB'];
const acts = [{ kind: 'fold', label: 'Fold', freq: 0.8 }, { kind: 'raise', label: 'Raise 2 bb', to: 2, freq: 0.2 }];
const first = { kind: 'action', actor: 0, actor_pos: 'CO', pot: 1.5, actions: acts };
const view = {
  ...first, positions: SEATS, live: SEATS.map(() => true), invested: [0, 0, 0.5, 1], reach: Array(169).fill(1), reach_prob: 1,
  strategy: acts.flatMap(a => Array(169).fill(a.freq)), locks: [], locks_moved: false,
  history: [{ ...first, chosen: null }],
};
const chips = {
  positions: SEATS, posts: [0, 0, 0.5, 1], stack: 20, limp: true, open_raises: [2], raise_mults: [3], max_raises: 3, add_allin: true,
  rake_pct: 0, rake_cap: 0, realization: 'leafnet', leaf_net: 'v4',
};
const icm = { payouts: [50, 30, 20], stack_off: 0.4 };
const files = {
  'old tournament': { ...chips, icm, leaf_net_icm: 'v1' },
  'old cash game': chips,
  'simple tournament': { ...chips, realization: 'balanced', leaf_net: undefined, icm },
  'with both': { ...chips, icm: { ...icm, stack_off_3p: 0.3 }, leaf_net_3p: 'v1' },
  'individual heads': { ...chips, icm: { ...icm, bounties: { start: 10, seats: [20, 30, 40, 0], paid: 1 } } },
  'custom progressive': { ...chips, icm: { ...icm, bounties: { start: 10, seats: [20, 30.0012, 40, 0], paid: 0.41275 } } },
};
const built = [];
let level = NET_3P_PRIZES_LEVEL, games = 0;
const stamp = () => ({ session_id: `game ${games}`, revision: 0, lock_count: 0, locks_moved: false });
const lists = ['archetypes', 'profiles', 'scenarios'].map(x => `/api/preflop/${x}`);
globalThis.fetch = async (url, opt = {}) => {
  const path = String(url).split('?')[0], sent = opt.body ? JSON.parse(opt.body) : null;
  if (path === '/api/version') return reply(200, { version: '1', server_level: level });
  if (path === '/api/preflop/session') return { ok: false, status: 400, text: async () => 'no preflop game built yet' };
  if (path === '/api/preflop/status') return reply(200, { state: 'idle', iteration: 0, ...stamp() });
  if (path === '/api/preflop/estimate') return reply(200, { ok: true, nodes: 1000, mem_bytes: 1e6 });
  if (path === '/api/preflop/spot') { games++; built.push(sent); return reply(200, { nodes: 1000, lock_state: stamp() }); }
  if (path === '/api/preflop/node') return reply(200, { ...view, publication: { state: 'final', iteration: 0, ...stamp() } });
  if (path === '/api/preflop/locks') return reply(200, { locks: [], lock_state: stamp() });
  if (path === '/api/preflop/load') { games++; return reply(200, { config: files[sent.name], seats: SEATS.map(() => ({})), iteration: 0, lock_state: stamp() }); }
  if (path === '/api/preflop/saves') return reply(200, Object.keys(files));
  if (path === '/api/preflop/capabilities') return reply(200, {});
  if (lists.includes(path)) return reply(200, []);
  return reply(404, { error: 'none' });
};
globalThis.confirm = () => true;

const { initPreflopLab } = await import('../web/js/preflop_lab.js');
// the same boxes as app.js gives it
const app = web('js/app.js'), from = app.indexOf('initPreflopLab({');
const els = Object.fromEntries([...app.slice(from, app.indexOf('toast,', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], document.getElementById(m[2])]));
const said = [];
initPreflopLab({ els, onExport() {}, onExport3() {}, toast: text => said.push(text), gotoSetup() {} });
await wait(50);

const panel = document.querySelector('.pfl-icm');
const set = async (e, value) => { e.value = value; await e.fire('input'); await e.fire('change'); };
const box = panel.querySelectorAll('input').find(e => e.type === 'checkbox');
const prizes = async on => { box.checked = on; await box.fire('change'); };
const stage = id => set(panel.querySelector('select'), id);
const rate = panel.querySelectorAll('input').find(e => e.placeholder === '0.4');
const load = async name => { await set(els.savedSel, name); await els.loadGame.click(); await wait(20); };
/** BUILD GAME, and what it sent of the two: the rate and the net. */
const build = async () => {
  built.length = 0;
  await els.build.click();
  await wait(20);
  assert.equal(built.length, 1, `one game is built (${said.at(-1)})`);
  return [built[0].icm?.stack_off_3p, built[0].leaf_net_3p];
};
const BOTH = [STACK_OFF_3P, 'v1'], NEITHER = [undefined, undefined];

// ----- a new game -----
assert.deepEqual(await build(), [undefined, 'v1'], 'no payouts, no rate');
await prizes(true);
assert.deepEqual(await build(), BOTH);
await set(rate, '0.8');
assert.deepEqual(await build(), [2 * STACK_OFF_3P, 'v1'], 'it moves with the rate for two players');

// ----- a tournament game from before -----
await load('old tournament');
assert.deepEqual(await build(), NEITHER, 'built again as it was');
await stage('t2');
assert.deepEqual(await build(), NEITHER, 'and with another stage, which does not bring the net either');
await set(rate, '0.8');
assert.deepEqual(await build(), NEITHER);

// ----- one from before the nets: BUILD GAME starts a game with learned values -----
await load('simple tournament');
assert.deepEqual(await build(), BOTH, 'with the net and its rate, not the net alone');

// ----- a scenario starts a new game -----
await load('old tournament');
await set(els.preset, els.preset.options.find(o => /6-max/i.test(o.textContent)).value);
await prizes(true);
assert.deepEqual(await build(), BOTH, 'nothing of the loaded game is left');

// ----- payouts for a cash game from before, and a game that has both -----
await load('old cash game');
await prizes(true);
assert.deepEqual(await build(), NEITHER);
await load('with both');
assert.deepEqual(await build(), [0.3, 'v1'], 'its own rate');
await set(rate, '0.8');
assert.deepEqual(await build(), [2 * STACK_OFF_3P, 'v1'], 'until one is typed');
await load('with both');
await stage('t2');
assert.deepEqual(await build(), BOTH, 'or another stage is picked');

// ----- LOAD then BUILD GAME keeps every bounty and the cash rate -----
const kind = panel.querySelectorAll('select')[1];
for (const [name, id] of [['individual heads', 'ko'], ['custom progressive', 'pko']]) {
  await load(name);
  assert.equal(kind.value, id);
  await build();
  assert.deepEqual(built[0].icm.bounties, files[name].icm.bounties);
}
assert.match(kind.querySelector('option[value="pko"]').textContent, /41.275%/);
await set(kind, 'ko');
await set(kind, 'pko');
await build();
assert.equal(built[0].icm.bounties.paid, 0.5, 'picking Progressive anew resets the loaded cash share');

// ----- a server from before the two -----
level--;
await set(els.preset, els.preset.options.find(o => /6-max/i.test(o.textContent)).value);
assert.deepEqual(await build(), [undefined, 'v1'], 'a cash game has the net as before');
await prizes(true);
assert.deepEqual(await build(), NEITHER, 'it would refuse a tournament game with them');

assert.deepEqual(lost, []);
console.log('lab prizes: ok');
process.exit(0);
