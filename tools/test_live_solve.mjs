// node tools/test_live_solve.mjs
// Browse while a solve runs: when it opens by itself, the line over the grid,
// and when the decision on screen is read again (web/js/live_solve.js,
// browse.js).
import assert from 'node:assert/strict';
import { openBrowse, shownPct, liveNote, pctText, rereadDue, OPEN_AT } from '../web/js/live_solve.js';
import { Browser } from '../web/js/browse.js';

const run = (pct, state = 'running') => ({ state, exploit_pct: pct ?? 0, shown_pct: pct, history: [] });
const ask = (st, over = {}) => openBrowse({ st, target: 0.3, tab: 'setup', busy: false, ...over });

// it opens at about 1.5% of the pot, from the page the solve was started on
assert.equal(OPEN_AT, 1.5);
assert.equal(ask(run(null)), 'wait', 'nothing measured yet');
assert.equal(ask(run(4)), 'wait');
assert.equal(ask(run(1.5)), 'open');
assert.equal(ask(run(0.29, 'done')), 'open', 'a solve that was done between two looks');
// a coarser aim is met before 1.5%
assert.equal(ask(run(2.9), { target: 3 }), 'open');
assert.equal(ask(run(2.9), { target: NaN }), 'wait');
// ended by its round limit far off, stopped or failed: nothing opens
assert.equal(ask(run(5, 'done')), 'never');
assert.equal(ask(run(1, 'stopped')), 'never');
assert.equal(ask(run(1, 'error')), 'never');
assert.equal(ask(null), 'never');
// somebody on another tab stays there, and is not fetched when they come back
for (const tab of ['reports', 'hands', 'practice', 'preflop']) assert.equal(ask(run(1), { tab }), 'never');
assert.equal(ask(run(4), { tab: 'reports' }), 'wait', 'they may be back before it is close');
assert.equal(ask(run(9), { tab: 'browse' }), 'never', 'been there themselves: no second time');
// somebody using the page is left alone until they are done
assert.equal(ask(run(1), { busy: true }), 'wait');
assert.equal(ask(run(0.2, 'done'), { busy: true }), 'never');

// a new solve carries the last one's exploit_pct until its first check
assert.equal(shownPct({ state: 'running', exploit_pct: 0.2, shown_pct: null, history: [] }), null);
assert.equal(shownPct(null), null);
// an older server does not say how accurate what it would hand out is, nor do four players: as before, nothing opens
const older = (pct, state = 'running') => ({ state, exploit_pct: pct, history: [{ iteration: 10, exploit_pct: pct }] });
assert.equal(shownPct(older(1)), null);
assert.deepEqual([ask(older(1)), ask(older(0.2, 'done'))], ['wait', 'never']);
// four players: after REBUILD & SOLVE every hand still plays all its actions alike, and that stays up until the end
assert.equal(liveNote(older(1), 0.3, null), 'The solve goes on. These numbers are from an earlier round and can still change; the final ones show when it is over.');
assert.equal(liveNote(older(0.2, 'done'), 0.3, null, true), '');

assert.equal(pctText(0.843), '0.84%');
assert.equal(pctText(3.27), '3.3%');
assert.equal(pctText(41.8), '42%');

// the line names the accuracy of the numbers on screen, not of a newer state
const at = (now, shown, target = 0.3) => liveNote({ state: 'running', shown_pct: now, history: [{ exploit_pct: 80 }, { exploit_pct: now }] }, target, shown);
assert.equal(at(1.24, 1.24), 'These numbers are accurate to 1.2% of the pot, but how often a hand bets can still change a lot. The solve goes on to 0.30%.');
assert.equal(at(0.9, 1.24), at(1.24, 1.24), 'a little further by now: still what is on screen');
assert.equal(at(36, 36, null), 'These numbers are accurate to 36% of the pot and still move a lot. The solve goes on.', 'after a refresh of the page nobody knows the aim');
assert.equal(at(0.25, 0.25), 'These numbers are accurate to 0.25% of the pot and still move a little. The solve goes on.', 'past its aim: a sweep, or a lock that is being fitted');
assert.equal(at(0.304, 0.304), 'These numbers are accurate to 0.30% of the pot and still move a little. The solve goes on.', 'not "to 0.30%" as well');
assert.equal(at(1.1, 17), 'These numbers are from when the solve was at 17% of the pot. It is at 1.1% now and goes on to 0.30%.');
assert.equal(at(5.5, null), 'These numbers are from before the first accuracy check and can still change a lot. The solve is at 5.5% of the pot now and goes on to 0.30%.');
assert.equal(liveNote(run(null), 0.3, null), 'The accuracy is not measured yet, so these numbers can still change a lot.');
// on a graphics card the solve is ahead of the last copy there is to read
const ahead = (copied, shown) => liveNote({ state: 'running', shown_pct: copied, history: [{ exploit_pct: 45 }, { exploit_pct: 1.9 }] }, 0.5, shown);
assert.equal(ahead(7, 7), 'These numbers are from when the solve was at 7.0% of the pot. It is at 1.9% now and goes on to 0.50%.');
assert.equal(ahead(null, null), 'These numbers are from before the first accuracy check and can still change a lot. The solve is at 1.9% of the pot now and goes on to 0.50%.');
assert.equal(ahead(7, null), ahead(null, null), 'copied since, and read again soon');
// SOLVE once more: until its first check the solve is where the last one left it
assert.equal(liveNote(run(0.42), 0.1, 0.42), 'These numbers are accurate to 0.42% of the pot and still move a little. The solve goes on to 0.10%.');
// it has ended: only as long as what is on screen is from before that
assert.equal(liveNote(run(0.3, 'done'), 0.3, 0.3), '');
assert.equal(liveNote(run(0.3, 'done'), 0.3, 1.2, true), 'The solve has ended. These numbers are from when it was at 1.2% of the pot; the final ones follow.');
assert.equal(liveNote(run(0.3, 'stopped'), 0.3, null, true), 'The solve has ended. These numbers are from before its first accuracy check; the final ones follow.');
assert.equal(liveNote(run(0.3, 'error'), 0.3, 1.2, true), '');

// read again only after a new measurement, and no more than a twentieth of the time
const due = over => rereadDue({ pct: 1, shown: 2, now: 100000, last: 90000, took: 100, ...over });
assert.ok(due({}));
assert.ok(!due({ pct: 2 }), 'the same measurement');
assert.ok(!due({ pct: null }));
assert.ok(!due({ last: 98000 }), 'just read');
assert.ok(!due({ took: 1000 }), 'a slow decision waits longer');
assert.ok(!due({ reading: 1 }), 'one read at a time');
// what is on screen is from the start, or was four times as far off: sooner
assert.ok(due({ took: 1000, shown: 4 }) && due({ took: 1000, shown: null }));
assert.ok(!due({ took: 1300, shown: null }));
// a graphics card plays on while a decision is read
assert.ok(due({ took: 4900, shown: 2, gpu: true }) && due({ took: 4900, shown: null, gpu: true }));
assert.ok(!due({ took: 5100, shown: null, gpu: true }));
assert.ok(!due({ took: 1000, shown: 1.9, gpu: true }), 'not much better: a twentieth again');

// ----- the page: a decision read again moves nothing the user set -----
const node = freq => ({
  node_type: 'action', player: 1, street: 0, board: ['Qs', '7h', '2d'], pot: 6, put: [0, 0],
  actions: [{ kind: 'check', label: 'Check' }, { kind: 'bet', label: 'Bet 3 (50%)' }],
  history: [{ kind: 'action', chosen: 0, actions: [{ kind: 'check', label: 'Check' }] }],
  players: [0, 1].map(() => ({ hands: [{ combo: 'AhAd', c1: 50, c2: 49, reach: 1, valid: 1, ev: 1, eq: 0.8, strategy: [1 - freq, freq] }] })),
});
globalThis.document = {
  activeElement: null, scrollingElement: { scrollTop: 420, scrollLeft: 0 },
  getElementById: () => ({ classList: { contains: () => true, add() {}, remove() {} } }),
};
const calls = [];
const server = { node: () => node(0.7), status: { state: 'running', solves: 1 } };
const quick = async url => {
  calls.push(url);
  const body = url === '/api/node' ? await server.node() : url === '/api/exploit' ? { exploiter: 0, hands: [] }
    : url === '/api/locks/list' ? { locks: [], profile: [0, 0] } : url === '/api/status' ? server.status
      : url === '/api/locks/history' ? { undo: [], redo: [] } : [];
  return { ok: true, json: async () => body };
};
globalThis.fetch = quick;
const reads = () => calls.filter(url => url === '/api/node').length;
const moment = (ms = 5) => new Promise(done => setTimeout(done, ms));
const on = b => b.view.players[1].hands[0].strategy[1]; // the numbers on screen
const browser = (over = {}) => {
  const b = Object.create(Browser.prototype);
  const box = { style: {}, innerHTML: '', classList: { toggle: (name, on) => { box[name] = on; } } };
  Object.assign(b, {
    els: { matrix: { style: {} }, pot: { textContent: 'pot 6' }, history: { scrollTop: 0, scrollLeft: 90 },
      actionList: { contains: el => el?.box === 'lock', querySelectorAll: () => { b.greyed = true; return []; } } },
    live: { st: { state: 'running', solves: 1, shown_pct: 1.2, history: [] }, target: 0.3, shown: 3, ended: 0, last: 0, took: 0, read: null, reading: 0, timer: null },
    path: [{ type: 'action', index: 0 }], line: [{ type: 'action', index: 0 }], lineHistory: [],
    view: node(0.2), locksOff: false, _refreshGen: 0, _exploitGen: 0, lockSel: new Set(['0,0']), lockLabels: [], lockCells: new Map(),
    player: 0, mode: 'ev', actionFilter: 1, blockerSort: { col: 1, dir: 1 }, selectedCell: [0, 0],
    filterCats: new Set(['tp']), filterSuits: new Set(), handsTab: 'filters', pendingLockEdits: 0, pathLabels: ['Check'],
    liveNoteEl: box, said: () => box.innerHTML.replace(/(<[^>]+>)+/g, ' ').trim(),
  }, over);
  b.lockSelAt = b.lockNodeLabel();
  b.fail = e => { throw e; };
  // the painting needs a page: it is looked at in a real browser
  for (const f of ['renderEmptyState', 'renderLocksBar', 'renderHistory', 'renderVillainLocks', 'renderActions', 'renderMatrix',
    'renderLegend', 'renderHandsPanel', 'buildEqCurves', 'renderEqStats', 'drawEquityChart', 'syncSegs', 'saveLockCells',
    'hideHandPop', 'setLockHistory', 'dropWhy', 'clearPendingAfterSolve']) b[f] = () => { if (f === 'renderActions') b.painted = true; };
  calls.length = 0;
  document.activeElement = null;
  server.node = () => node(0.7);
  return b;
};
{
  const b = browser();
  b.lockDraft = { at: b.lockNodeLabel(), vals: ['30', '70'] };
  b.onNodeChange = () => assert.fail('the same decision: "find best size" keeps what it shows');
  b.renderHistory = () => { b.els.history.scrollLeft = 0; document.scrollingElement.scrollTop = 0; };
  let list = { scrollTop: 310, scrollLeft: 0 }; // that of BLOCKERS, which is made anew
  b.els.handsContent = { scrollTop: 0, scrollLeft: 0, contains: () => false, querySelector: () => list };
  b.renderHandsPanel = () => { list = { scrollTop: 0, scrollLeft: 0 }; };
  await b.refresh({ still: true });
  assert.equal(on(b), 0.7, 'the new numbers are in');
  assert.deepEqual([b.player, b.mode, b.actionFilter, b.handsTab], [0, 'ev', 1, 'filters']);
  assert.deepEqual([b.blockerSort, b.selectedCell, [...b.filterCats], [...b.lockSel]], [{ col: 1, dir: 1 }, [0, 0], ['tp'], ['0,0']]);
  assert.deepEqual(b.lockDraft.vals, ['30', '70'], 'typed for a lock and not set yet');
  assert.deepEqual(b.path, [{ type: 'action', index: 0 }]);
  assert.deepEqual([b.els.history.scrollLeft, document.scrollingElement.scrollTop, list.scrollTop], [90, 420, 310], 'scroll put back');
  // moving along the line starts afresh, as before
  b.onNodeChange = () => { b.told = true; };
  await b.refresh();
  assert.deepEqual([b.player, b.actionFilter, b.blockerSort, b.told], [1, null, null, true]);
}
{
  // the line goes by what is on screen, and by nothing newer
  const b = browser();
  const status = (pct, more) => ({ state: 'running', solves: 1, shown_pct: pct, history: [{ exploit_pct: pct }], ...more });
  b.live.last = Date.now(); // just read
  b.followSolve(status(2.4), 0.3);
  assert.equal(b.said(), 'SOLVING These numbers are accurate to 3.0% of the pot and still move a lot. The solve goes on to 0.30%.');
  assert.equal(reads(), 0);
  b.live.last = 0;
  b.followSolve(status(0.9), 0.3);
  assert.match(b.said(), /from when the solve was at 3\.0% of the pot\. It is at 0\.90% now/);
  await moment();
  assert.deepEqual([reads(), on(b)], [1, 0.7]);
  assert.match(b.said(), /accurate to 0\.90% of the pot/);
  // a lock or the trust level moved: what is on screen is from before that
  b.followSolve(status(null, { history: [] }), 0.3);
  assert.equal(b.said(), 'SOLVING The accuracy is not measured yet, so these numbers can still change a lot.');
  b.live.shown = 0.9;
  b.live.last = Date.now();
  b.followSolve(status(25), 0.3);
  assert.match(b.said(), /from before the first accuracy check and can still change a lot\. The solve is at 25%/);
  assert.equal(b.liveNoteEl.live, true, 'nothing is wrong while it runs: green');
  // a tree that is built and not solved: an even mix. With another spot in SETUP the button would solve that one
  const built = { state: 'ready', tree: { nodes: 9 }, iteration: 0, solves: 0, history: [] };
  b.followSolve(built, null);
  assert.equal(b.said(), 'NOT SOLVED This spot is not solved yet: every action is played equally often. Press SOLVE.');
  assert.equal(b.liveNoteEl.live, false, 'yellow, as a warning');
  b.solveInfo = () => ({ label: 'REBUILD & SOLVE', drift: true });
  b.renderLiveNote();
  assert.match(b.said(), /equally often\.$/);
  b.view.locked = true; // it plays its lock
  b.renderLiveNote();
  assert.match(b.said(), /^NOT SOLVED .*your lock shows here, but without one every action is played equally often\.$/);
  b.view.locked = false;
  // the line about the locks stands there until the solve with them has ended; EXPLOIT goes without that one
  b.pendingLockEdits = 1;
  b.followSolve(status(9), 0.3);
  assert.equal(b.said(), '');
  b.mode = 'exploit';
  b.renderLiveNote();
  assert.match(b.said(), /^SOLVING These numbers are from before the first accuracy check/);
  [b.mode, b.pendingLockEdits] = ['ev', 0];

  // the end: one more read, and nothing to say after it
  b.live.shown = 9;
  let settled = 0;
  b.clearPendingAfterSolve = () => { settled++; };
  b.followSolve({ state: 'done', solves: 1, shown_pct: 0.29, history: [{ exploit_pct: 0.29 }] }, 0.3);
  assert.equal(b.said(), 'SOLVED The solve has ended. These numbers are from when it was at 9.0% of the pot; the final ones follow.');
  assert.equal(settled, 1, 'a lock that was solved for is no longer called pending, also when that read has to wait');
  server.node = () => node(0.9);
  b.reread();
  await moment();
  assert.deepEqual([on(b), b.said()], [0.9, '']);
}
{
  // a decision of a big flop takes longer than the next status: it is not asked for again meanwhile (every
  // such read made the one before it worthless, so nothing new was shown and the solve hardly went on)
  const b = browser();
  let answer;
  const slow = new Promise(done => { answer = done; });
  server.node = async () => { await slow; return node(0.7); };
  for (const pct of [1.2, 0.6, 0.35]) {
    b.followSolve({ state: 'running', solves: 1, shown_pct: pct, history: [] }, 0.3);
    await moment(0);
  }
  assert.deepEqual([reads(), b.live.reading], [1, 1]);
  answer();
  await moment();
  assert.equal(on(b), 0.7);
  assert.deepEqual([b.live.shown, b.live.reading], [1.2, 0], 'as accurate as the solve was when it was asked for');
}
for (const gpu of [false, true]) {
  // a graphics card plays on meanwhile, so numbers twice as good are fetched sooner there
  const b = browser();
  Object.assign(b.live, { shown: 2.4, took: 2000, last: Date.now() - 5000 });
  b.followSolve({ state: 'running', solves: 1, shown_pct: 1.2, history: [], gpu }, 0.3);
  assert.equal(reads(), gpu ? 1 : 0);
  await moment();
}
{
  // a decision that was read while no solve ran has no line
  const b = browser({ live: { st: null, reading: 0 } });
  await b.refresh();
  b.followSolve({ state: 'done', solves: 1, shown_pct: 0.29, history: [] }, null);
  assert.equal(b.said(), '');
}
{
  // an older server, and four players: nothing is read meanwhile and no line stands there. The end is read as ever:
  // the old numbers, of which nobody says how old they are, do not stand there as the answer meanwhile
  const b = browser({ live: { st: null, reading: 0 } });
  for (const pct of [9, 1]) b.followSolve(older(pct), 0.3);
  b.followSolve({ ...older(0.2, 'done'), solves: 1 }, 0.3);
  assert.deepEqual([reads(), b.said()], [0, '']);
  b.reread();
  assert.deepEqual([b.els.pot.textContent, b.els.matrix.style.opacity], ['computing\u2026', '.55']);
  await moment();
  assert.deepEqual([on(b), b.said(), b.player], [0.7, '', 1]);
}
{
  // in the middle of something: a box in the lock panel, a button held down
  const b = browser();
  document.activeElement = { box: 'lock', matches: () => true };
  b.reread();
  assert.equal(reads(), 0);
  assert.ok(b.live.timer, 'asked again later');
  clearTimeout(b.live.timer);
  // a control in a part that is not drawn anew (the trust slider) holds nothing up
  document.activeElement = { matches: () => true };
  assert.equal(b.handsFull(), false);
  // started on something while it was being read: what was read is left out
  document.activeElement = null;
  const going = b.refresh({ still: true });
  b._pressed = true;
  await going;
  assert.ok(!b.painted && on(b) === 0.2);
  assert.equal(b.live.shown, 3, 'and the line still goes by what is on screen');
  clearTimeout(b.live.timer);
}
{
  // a lock can be set while the numbers are read again: the box on screen stays good until they are there
  const b = browser();
  const going = b.refresh({ still: true });
  assert.deepEqual([b._refreshGen, b.loadingNode, b.greyed], [0, undefined, undefined]);
  await going;
  assert.equal(b._refreshGen, 1, 'the box was drawn anew');

  // set: the last status is from before it, so nobody knows how accurate what is read next is
  assert.equal(b.live.shown, 1.2);
  b.noteLockEdit();
  await b.refresh();
  assert.equal(b.live.shown, null);

  // set meanwhile: what was read before it is not taken over
  let answer;
  const slow = new Promise(done => { answer = done; });
  server.node = async () => { await slow; return node(0.1); };
  const old = b.refresh({ still: true });
  await moment();
  server.node = () => node(0.6);
  await b.refresh(); // what the lock box does when its lock is set
  answer();
  await old;
  assert.equal(on(b), 0.6);
}
{
  // EXPLOIT: the best reply comes with the new numbers, so the grid does not go grey
  const b = browser({ mode: 'exploit' });
  b.renderMatrix = () => { b.ready = b.exploitReady(); };
  await b.refresh({ still: true });
  assert.deepEqual([b.ready, on(b)], [true, 0.7]);
  // whose hands was changed meanwhile: that player's reply is fetched first
  const going = b.refresh({ still: true });
  b.player = 1;
  b.painted = false;
  await going;
  assert.ok(!b.painted && b.live.timer);
  clearTimeout(b.live.timer);
}
{
  // WHY is refused while a solve runs: it says so and asks for nothing
  const b = browser({ mode: 'why', solveInfo: () => ({ label: 'RE-SOLVE', running: true }) });
  assert.equal(b.whyBlock(), 'A solve is running. WHY shows when it stops or finishes.');
  b.solveInfo = () => ({ label: 'RE-SOLVE', running: false });
  assert.equal(b.whyBlock(), null);
}
{
  // moved on while it was being read: the new decision wins
  const b = browser();
  const going = b.refresh({ still: true });
  b._refreshGen++;
  await going;
  assert.ok(!b.painted);
  // a read that failed: silent while the solve goes on, with a way to try again after its end
  globalThis.fetch = async url => (url === '/api/node' ? { ok: false, status: 500, text: async () => 'gone' } : quick(url));
  await b.refresh({ still: true });
  assert.deepEqual([on(b), b.live.reading], [0.2, 0]);
  b.live.st = { state: 'done', solves: 1, shown_pct: 0.29 };
  let again = null;
  b.fail = (e, retry) => { again = retry; };
  await b.refresh({ still: true });
  assert.ok(on(b) === 0.2 && again);
  globalThis.fetch = quick;
  again();
  await moment();
  assert.equal(on(b), 0.7);
}
console.log('test_live_solve: ok');
