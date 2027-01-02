// LOCKS ON / OFF: the play from before the locks (web/js/without_locks.js), and what Browse does with it on its own page,
// against a small server made up here.
// node tools/test_without_locks.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { reply, wait } from './mini_dom.mjs';
import { lockSwitch, switchTips, wasText } from '../web/js/without_locks.js';
import { setSpotPlayers } from '../web/js/api.js';
import { cardFromString } from '../web/js/cards.js';

// --------------------------------------------- what the switch can do --
const kept = { without_locks: { kept: { pct: 0.3 } } };
const at = (more = {}) => lockSwitch({ level: 88, locks: 1, pending: false, here: true, st: kept, sizes: false, ...more });
assert.equal(at({ level: 87 }), null, 'an older server keeps nothing');
assert.equal(at({ locks: 0 }), null, 'nothing to switch off');
assert.deepEqual(at(), { why: '' });
assert.deepEqual(at({ here: false }), { why: '' }, 'it takes long to read, so it was not sent along');
assert.match(at({ pending: true }).why, /^Solve again first/);
assert.equal(at({ pending: true, here: false, st: {} }), null, 'the first lock, not solved yet: nothing to say');
assert.match(at({ sizes: true }).why, /^These are other bet sizes/);
assert.match(at({ here: false, st: {} }).why, /solve first, then lock, then solve again/);
assert.match(at({ here: false, st: { without_locks: { no_room: { mb: 900 } } } }).why, /that takes 858 MB\./);

assert.match(switchTips({ st: kept, key: true }).off, /solved to 0\.30% of the pot\. Hold the key L/);
assert.doesNotMatch(switchTips({ st: {}, key: false }).off, /solved to|key L/);

const two = x => x.toFixed(2);
assert.equal(wasText(0.51, 0.85, two), '0.51');
assert.equal(wasText(0.851, 0.854, two), '', 'the same to read');
assert.equal(wasText(null, 1, two), '');

// ------------------------------------------------- Browse, with its page --
const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8');
document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');
const { Browser } = await import('../web/js/browse.js');

const HANDS = ['AhKh', 'AdKd', 'QdQc'].map(t => [t.slice(0, 2), t.slice(2)].map(cardFromString));
const ACTIONS = [{ kind: 'check', label: 'Check' }, { kind: 'bet', label: 'Bet 30 (50%)', amount: 30 }];
/** The first decision, where everyone bets this often and earns this much. */
const play = (players, bets, ev) => ({
  node_type: 'action', street: 0, player: 0, board: ['7s', '5d', '2c'], dead: [], pot: 60, put: Array(players).fill(0), actions: ACTIONS, drill: true, locked: true,
  history: [{ kind: 'action', street: 0, player: 0, pot: 60, stack: 100, actions: ACTIONS, chosen: null }], available_cards: null,
  players: Array.from({ length: players }, (_, p) => ({ hands: HANDS.map(([c1, c2]) => ({
    c1, c2, weight: 1, reach: 1, valid: 1, eq: 0.5, ev, strategy: p === 0 ? [1 - bets, bets] : null })) })),
});
const server = { players: 2, quick: true, asked: [], locks: null };
globalThis.fetch = async (url, opt = {}) => {
  const what = String(url).replace(/^\/api\/(mw4?\/)?/, ''), body = opt.body ? JSON.parse(opt.body) : {};
  if (what === 'version') return reply(200, { version: '1', server_level: 99 });
  if (what === 'node') {
    const also = body.also_without_locks;
    server.asked.push(also);
    return reply(200, { ...play(server.players, 0.8, 12),
      ...((also === 'yes' || (also && server.quick)) && { without_locks: play(server.players, 0.5, 10) }) });
  }
  if (what === 'locks') return reply(200, []);
  if (what === 'locks/list') return reply(200, server.locks);
  if (what === 'locks/history') return reply(200, { undo: ['Lock BB root'], redo: [], profile_players: [], locked_nodes: 1 });
  if (what === 'exploit') return reply(200, { exploiter: 0, hands: [] });
  return reply(404, 'none');
};
// the elements app.js gives it
const app = web('js/app.js'), from = app.indexOf('new Browser({');
const els = Object.fromEntries([...app.slice(from, app.indexOf('}, {', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], document.getElementById(m[2])]));
delete els.eqCanvas; // (there is nothing to draw on here)
const errors = [], tab = document.getElementById('view-browse');
const b = new Browser(els, { onError: e => errors.push(e.message) });
tab.classList.add('active');
await wait(5);

const key = type => document.body.fire(type, { key: 'l', code: '', target: document.body, preventDefault() {} });
const button = v => b.locksBar.querySelector(`.lb-seg [data-v="${v}"]`);
const bet = () => els.actionList.querySelectorAll('.at-pct')[1].textContent.replace(/\s+/g, ' ').trim();
const ev = () => els.eqStats.querySelector('.eqstat-grid div').textContent.replace(/\s+/g, ' ').trim();
const shows = () => [bet(), ev(), tab.classList.contains('locks-off')];
const ON = ['50.0% → 80.0%', '10.0 → 12.0', false], OFF = ['50.0%', '10.0', true];

const lock = { label: 'BB root', path: [], player: 0, cells: null };
for (const [players, locks] of [[2, { locks: [lock], profile: [0, 0] }], [3, { locks: [lock], profile: [0, 0, 0] }],
  [2, { locks: [], profile: [0, 7] }]]) { // a player model counts as well
  Object.assign(server, { players, locks, quick: true });
  setSpotPlayers(players);
  b.reset();
  b.followSolve({ state: 'done', ...kept }, 0.3);
  await b.refresh();
  assert.deepEqual(shows(), ON, 'the old numbers stand beside the new ones');
  assert.match(els.actionList.querySelectorAll('.act-tile')[1].dataset.tip, /Taken 50\.0% of the time before your locks, 80\.0% with them\./);

  // OFF and back: the whole page, and nothing is asked for
  server.asked = [];
  button('off').click();
  assert.deepEqual(shows(), OFF);
  assert.equal(b.view.players[0].hands[0].strategy[1], 0.5, 'the grid reads the old play too');
  assert.equal(button('off').getAttribute('aria-pressed'), 'true');
  assert.equal(els.actionList.querySelector('.lock-panel').inert, true, 'a lock is set on the solve');
  assert.equal(b.canPickHands(), false);
  button('on').click();
  assert.deepEqual(shows(), ON);
  assert.ok(!els.actionList.querySelector('.lock-panel').inert);

  // L is a quick look: while it is down
  key('keydown'); key('keydown');
  assert.deepEqual(shows(), OFF);
  key('keyup');
  assert.deepEqual(shows(), ON);
  assert.deepEqual(server.asked, []);

  // EXPLOIT is worked out against the solve: it waits for ON
  b.mode = 'exploit';
  button('off').click();
  assert.equal(b.mode, 'strategy');
  button('on').click();
  assert.equal(b.mode, 'exploit');
  b.mode = 'strategy';

  // on another decision the switch stays where it is
  button('off').click();
  await b.refresh();
  assert.deepEqual(shows(), OFF);
  assert.deepEqual(server.asked.splice(0), ['yes']);

  // another lock: what is new is on ON, and OFF waits for the next solve
  b.noteLockEdit();
  await b.refresh();
  assert.deepEqual(shows(), ['80.0%', '12.0', false]);
  assert.match(button('off').dataset.tip, /^Solve again first/);
  button('off').click();
  assert.equal(b.locksOff, false);
  b.locksSolved();
  assert.deepEqual(shows(), ON);
  server.asked = [];

  // where one decision takes long to read, it comes when OFF is pressed
  server.quick = false;
  await b.refresh();
  assert.deepEqual(shows(), ['80.0%', '12.0', false]);
  button('off').click();
  await wait(5);
  assert.deepEqual(shows(), OFF);
  assert.deepEqual(server.asked.splice(0), ['if_quick', 'yes']);

  // a solve starts: what it finds shows on ON. One without locks leaves nothing to switch to
  b.followSolve({ state: 'running', ...kept }, 0.3);
  assert.equal(b.locksOff, false);
  b.followSolve({ state: 'running' }, 0.3);
  assert.equal(b.before, null);
  await b.refresh();
  assert.match(button('off').dataset.tip, /This spot has none/);
  assert.deepEqual(errors, []);
}
console.log('test_without_locks: ok');
