// Browse keeps the decisions it has read and reads the likely next ones ahead (readNode, schedulePrefetch in
// web/js/browse.js). They have to be those of the solve as it stands: a made-up server here counts its solves, and each
// decision says from which one it is. node tools/test_kept_decisions.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { reply, until, wait } from './mini_dom.mjs';
import { setSpotPlayers } from '../web/js/api.js';
import { cardFromString } from '../web/js/cards.js';

const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8');
document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');
const { Browser } = await import('../web/js/browse.js');

// ------------------------------------------------------- the made-up server --
const HELD = ['AhKh', 'AdKd', 'QdQc'].map(t => [t.slice(0, 2), t.slice(2)].map(cardFromString));
const ACTIONS = [{ kind: 'check', label: 'Check' }, { kind: 'bet', label: 'Bet 30 (50%)', amount: 30 }];
let players = 2, solves = 1, asked = [], slow = null, locks = 0;
const onTheWay = new Map(); // the numbers of this decision are read at once, but the reply travels until the promise is kept
/** Everybody checks or bets, for ever: what counts is which solve a number is from (the pot says it). */
function decision(path, light) {
  const box = i => ({ kind: 'action', street: 0, player: i % players, pot: 60, stack: 100, actions: ACTIONS, chosen: path[i]?.index ?? null });
  const player = path.length % players;
  const hands = p => HELD.map(([c1, c2]) => ({ c1, c2, weight: 1, reach: 1, valid: 1, eq: 0.5, ev: light ? null : 30, strategy: p === player ? [0.5, 0.5] : null }));
  return {
    node_type: 'action', street: 0, player, board: ['7s', '5d', '2c'], dead: [], pot: 60, put: Array(players).fill(0), actions: ACTIONS,
    history: [...path, null].map((_, i) => box(i)), locked: false, available_cards: null, solve: 7, state: solves,
    ...(light && { ev_skipped: 'all' }), players: Array.from({ length: players }, (_, p) => ({ hands: hands(p) })),
  };
}
globalThis.fetch = async (url, opt = {}) => {
  const what = String(url).replace(/^\/api\/(mw4?\/)?/, ''), body = opt.body ? JSON.parse(opt.body) : {};
  if (what === 'version') return reply(200, { version: '1', server_level: 99 });
  if (what === 'node') {
    asked.push(text(body.path) + (body.strategy_only ? ' light' : ''));
    if (!body.strategy_only) await slow;
    const view = decision(body.path, body.strategy_only), travels = !body.strategy_only && onTheWay.get(text(body.path));
    if (travels) { onTheWay.delete(text(body.path)); await travels; }
    return reply(200, view);
  }
  if (what === 'locks') return reply(200, []);
  if (what === 'locks/history') return reply(200, { undo: [], redo: [], profile_players: [], locked_nodes: 0, locks_moved: locks });
  return reply(404, 'none');
};
const text = path => path.map(s => s.index).join('') || '-', steps = line => [...line].map(k => ({ type: 'action', index: +k }));

// ---------------------------------------------------------------- the page --
const app = web('js/app.js'), from = app.indexOf('new Browser({');
const els = Object.fromEntries([...app.slice(from, app.indexOf('}, {', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], document.getElementById(m[2])]));
delete els.eqCanvas; // (there is nothing to draw on here)
const errors = [];
const b = new Browser(els, { onError: e => errors.push(e.message) });
document.getElementById('view-browse').classList.add('active');
await wait(5);

const status = (more = {}) => b.followSolve({ state: 'done', exploit_pct: 0.4, solves: solves + (more.state === 'running'), ...more }, 0.5);
const begin = async (n = 2) => { players = n; setSpotPlayers(n); b.reset(); status(); await b.refresh(); await quiet(); asked = []; };
/** Until nothing is read any more. */
const quiet = async () => { let n; do { n = asked.length; await wait(40); } while (n !== asked.length || b._prefetchTimer || b._prefetchInFlight); };
const shown = () => [text(b.viewPath), b.view.state, b.loadingNode];

{
  // after a rest the next decisions are there at once, and nobody waits for the server
  await begin();
  let there; slow = new Promise(done => { there = done; });
  b.navigate(steps('1'));
  assert.deepEqual(shown(), ['1', 1, false]);
  assert.match(els.pot.textContent, /^pot 60/, 'no "computing" for it');
  b.navigate([]);
  assert.deepEqual(shown(), ['-', 1, false]);
  // one that was not read yet waits, as ever
  b.navigate(steps('0000'));
  assert.deepEqual(shown(), ['-', 1, true]);
  slow = null; there();
  await until('the other decision', () => !b.loadingNode);
  assert.deepEqual(shown(), ['0000', 1, false]);
}
{
  // the solve went on while Browse was not on screen: nothing from before it
  await begin();
  status({ state: 'running' });
  solves++;
  status();
  await b.navigate(steps('1'));
  assert.deepEqual(shown(), ['1', solves, false]);
  // ... also when its run fell between two looks at the server
  await quiet();
  solves++;
  status();
  await b.navigate(steps('0'));
  assert.deepEqual(shown(), ['0', solves, false]);
  // while a solve runs nothing is kept and nothing read ahead
  await quiet();
  status({ state: 'running' });
  await b.navigate(steps('0'));
  await quiet();
  asked = [];
  await b.navigate([]);
  await b.navigate(steps('0'));
  assert.deepEqual(asked, ['-', '0']);
}
{
  // another window locked and solved, and this one was not told: it finds out when the clicks have stopped
  status();
  await begin();
  solves++;
  b.navigate(steps('1'));
  b.navigate([]);
  assert.equal(b.view.state, solves - 1);
  assert.deepEqual(asked, [], 'quick clicks ask for nothing');
  await until('the new numbers', () => b.view.state === solves);
  assert.deepEqual(shown(), ['-', solves, false]);
  await quiet();
  b.navigate(steps('1'));
  assert.equal(b.view.state, solves, 'and the others are new too');
}
{
  // a lock here: the decisions of before it are gone
  await begin();
  solves++;
  b.noteLockEdit();
  await b.navigate(steps('1'));
  assert.deepEqual(shown(), ['1', solves, false]);
}
/** The next full reply for this decision stays on its way until the returned function is called. */
const late = line => { let come; onTheWay.set(line, new Promise(done => { come = done; })); return come; };
const sent = line => until('the question', () => !onTheWay.has(line));
for (const waits of [true, false]) {
  // a lock while a decision is still read ahead, over a slow line: what comes is of before the lock
  await begin();
  const come = late('11');
  await b.navigate(steps('1'));
  await sent('11');
  solves++;
  b.noteLockEdit();
  const again = b.refresh();
  if (waits) { // the click on that very decision comes first
    const step = b.navigate(steps('11'));
    come();
    await Promise.all([again, step]);
    assert.deepEqual(shown(), ['11', solves, false]);
  } else { // the new decisions are there first: they stay
    await again;
    await quiet();
    come();
    await quiet();
    asked = [];
    b.navigate(steps('11'));
    assert.deepEqual([shown(), asked], [['11', solves, false], []]);
  }
}
{
  // three players: the same for EVs that come late
  await begin(3);
  const come = late('0101');
  b.navigate(steps('0101'));
  await sent('0101');
  solves++;
  b.noteLockEdit();
  await b.refresh();
  await quiet();
  come();
  await quiet();
  asked = [];
  b.navigate(steps('01010'));
  assert.deepEqual([shown(), asked], [['01010', solves, false], []]);
}
{
  // three players: how the hands play comes first, the EVs when they are worked out, but not under somebody's hands
  await begin(3);
  let there; slow = new Promise(done => { there = done; });
  b.navigate(steps('0101'));
  await until('the decision', () => !b.loadingNode);
  assert.deepEqual([shown(), b.view.players[0].hands[0].ev, els.pot.querySelector('.info-dot')], [['0101', solves, false], null, null]);
  b._pressed = true;
  slow = null; there();
  await wait(30);
  assert.equal(b.view.players[0].hands[0].ev, null);
  b._pressed = false;
  await until('the EVs', () => b.view.players[0].hands[0].ev === 30);
  assert.deepEqual(shown(), ['0101', solves, false]);
  // four players: a read can take minutes, so none is made ahead
  await begin(4);
  await b.navigate(steps('1'));
  await quiet();
  assert.deepEqual(asked, ['1']);
}
assert.deepEqual(errors, []);
console.log('kept decisions: ok');
