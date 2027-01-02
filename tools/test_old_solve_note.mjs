// Browse says when the solve on screen is from before the last change of the locks (web/js/browse.js). With two
// players the server's lock history tells it, so the note is there after a page refresh, a LOAD and a lock that was
// set in another window too. The real page code, against a small server made up here.
// node tools/test_old_solve_note.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { reply, wait, words } from './mini_dom.mjs';
import { setSpotPlayers } from '../web/js/api.js';
import { cardFromString } from '../web/js/cards.js';

const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8');
document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');
const { Browser } = await import('../web/js/browse.js');

// ----- one solve is open: its first decision, which has a lock -----
const HELD = ['AhKh', 'AdKd', 'QdQc'].map(t => [t.slice(0, 2), t.slice(2)].map(cardFromString));
const hands = plays => HELD.map(([c1, c2]) => ({ c1, c2, weight: 1, reach: 1, valid: 1, eq: 0.5, ev: 30, strategy: plays ? [0.5, 0.5] : null }));
const node = {
  node_type: 'action', street: 0, player: 0, board: ['7s', '5d', '2c'], pot: 60, put: [0, 0], locked: true, history: [],
  actions: [{ kind: 'check', label: 'Check' }, { kind: 'bet', label: 'Bet 30 (50%)', amount: 30 }], players: [{ hands: hands(true) }, { hands: hands(false) }],
};
let moved, solves, says;   // did a lock change since the last round; solves so far; does this server say the first
const history = () => ({ undo: [], redo: [], profile_players: [], locked_nodes: 1, ...(says ? { locks_moved: moved } : {}) });
globalThis.fetch = async url => {
  const what = String(url).replace(/^\/api\//, '');
  if (what === 'version') return reply(200, { version: '1', server_level: 99 });
  if (what === 'node') return reply(200, structuredClone(node));
  if (what === 'locks') return reply(200, ['7s5d2c root']);
  if (what === 'locks/history') return reply(200, history());
  if (what === 'status') return reply(200, { state: 'done', iteration: 100, solves });
  if (what === 'lock') { moved = true; return reply(200, { ok: true, frozen: 0, history: history() }); }
  return reply(404, 'none');
};

// ----- Browse, with the elements app.js gives it -----
const app = web('js/app.js'), from = app.indexOf('new Browser({');
const els = Object.fromEntries([...app.slice(from, app.indexOf('}, {', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], document.getElementById(m[2])]));
delete els.eqCanvas;   // (there is nothing to draw on here)
const b = new Browser(els, { onError: e => { throw e; } });
const read = async () => { await b.refresh(); await wait(5); };
const old = () => (b.staleNote.style.display === 'none' ? '' : words(b.staleNote));
/** A page that has just been opened, with a solve whose locks changed since (`is`) or did not. */
const opens = async (is, tells = true) => { [moved, solves, says] = [is, 1, tells]; setSpotPlayers(2); b.reset(); await read(); };
await wait(5);

await opens(false);
assert.equal(old(), '', 'solved with its locks');
await opens(true);
assert.match(old(), /^OLD SOLVE/, 'after a refresh, or a save from before the locks were solved with');
// a solve that was stopped before it played a round with them
solves++;
await read();
assert.match(old(), /^OLD SOLVE/);
// one that plays them: the note stays until it has ended
moved = false;
b.solveInfo = () => ({ label: 'SOLVE', drift: false, running: true });
await read();
assert.notEqual(old(), '');
b.solveInfo = null;
await read();
assert.equal(old(), '');
// a lock that is set here, and one that is set in another window
await b.lockHere({ kind: 'freeze' }, '7s5d2c root');
assert.match(old(), /^OLD SOLVE/);
await opens(false);
moved = true;
await read();
assert.match(old(), /^OLD SOLVE/);

// what the locks changed (old numbers beside the new ones) is not shown for a lock that waits for its solve
const tiles = () => words(b.els.actionList.querySelector('.act-tiles'));
node.without_locks = structuredClone(node);
for (const h of node.without_locks.players[0].hands) h.strategy = [0.9, 0.1];
await opens(false);
assert.match(tiles(), /90\.0% → 50\.0%/);
moved = true;
await read();
assert.doesNotMatch(tiles(), /→/);
moved = false;
await read();
assert.match(tiles(), /90\.0% → 50\.0%/);
delete node.without_locks;

// nothing solved yet, or not since the trust level moved: that is no OLD SOLVE, and the locks changed nothing yet
node.without_locks = structuredClone(node);
await opens(true);
for (const is of [true, false]) {
  moved = is;
  b.followSolve({ state: 'done', tree: {}, iteration: 0, solves, without_locks: { kept: {} } }, null);
  await read();
  assert.equal(old(), '');
  assert.match(words(b.liveNoteEl), /^NOT SOLVED/);
  assert.doesNotMatch(tiles(), /→/);
  assert.notEqual(b.lockSwitch().why, '');
}
delete node.without_locks;

// an older server does not say it: a lock that was set here counts until another solve has ended
await opens(true, false);
assert.equal(old(), '');
await b.lockHere({ kind: 'freeze' }, '7s5d2c root');
await wait(5);
await read();
assert.match(old(), /^OLD SOLVE/);
solves++;
await read();
await wait(5);
assert.equal(old(), '');

console.log('test_old_solve_note: ok');
process.exit(0);
