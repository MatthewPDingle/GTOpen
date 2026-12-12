// The leaks of My Hands: node tools/test_hand_leaks.mjs
import assert from 'node:assert/strict';
import { contexts, factsOf, leaksOf, leakWords, sortLeaks, article, GROUPS, OFTEN, STATS, statsOf, CHART_SPOTS, CHART_KINDS, FAR_TIMES, chartSpots, chartOf } from '../web/js/hand_leaks.js';
import { timeline } from '../web/js/hand_words.js';

// six seats in the order they act before the flop; the user is `hero`
const POS = ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'];
const steps = list => list.map(([p, a, to]) => ({ p, a, ...(to == null ? {} : { to }) }));
let ids = 0;
const hand = (hero, cards, pre, { board = [], flop = [], turn = [], river = [], date = '2026-12-06 20:15:09' } = {}) => ({
  id: `h${++ids}`, date, bb: 1, n: 6, hero, cards, ante: 0, posts: [0, 0, 0, 0, 0.5, 1],
  seats: POS.map(pos => ({ pos, stack: 100 })),
  pre: steps(pre), flop: steps(flop), turn: steps(turn), river: steps(river), board,
});
const folds = (...ps) => ps.map(p => [p, 'fold']);

// --- the words ---
assert.equal(article('BTN'), 'a');
assert.equal(article('HJ'), 'an');
assert.equal(article('SB'), 'an');
assert.equal(article('UTG'), 'a');
assert.equal(article('LJ'), 'an');
assert.equal(article('CO'), 'a');
assert.deepEqual(GROUPS.map(g => g[0]), ['spot', 'street', 'line', 'held']);

// --- where a decision was made: before the flop ---
// folded to the user on the cutoff
let h = hand(2, ['Ks', '7d'], [...folds(0, 1), [2, 'fold']]);
assert.deepEqual(contexts(h), [{
  street: 'Preflop', spot: 'CO, folded to you', line: 'Preflop, folded to you', held: 'Preflop, with other offsuit cards',
  tag: { pre: 'first', seat: 'CO', first: true, vs: '' },
}]);
// the big blind against a button open
h = hand(5, ['9h', '8h'], [...folds(0, 1, 2), [3, 'raise', 2.5], [4, 'fold'], [5, 'fold']]);
assert.equal(contexts(h)[0].spot, 'BB against a BTN open');
assert.equal(contexts(h)[0].line, 'Preflop, against an open');
assert.equal(contexts(h)[0].held, 'Preflop, with suited connectors');
// ... with a caller in between, against an HJ open
h = hand(5, ['Ad', '5d'], [[0, 'fold'], [1, 'raise', 2.5], [2, 'fold'], [3, 'call', 2.5], [4, 'fold'], [5, 'call', 2.5]]);
assert.equal(contexts(h)[0].spot, 'BB against an HJ open and a caller');
assert.equal(contexts(h)[0].held, 'Preflop, with a suited ace');
// behind a limper
h = hand(3, ['Qc', 'Qd'], [[0, 'call', 1], ...folds(1, 2), [3, 'raise', 4]]);
assert.equal(contexts(h)[0].spot, 'BTN, behind a limper');
assert.equal(contexts(h)[0].held, 'Preflop, with a pocket pair');
// the user opens, is 3-bet by the button (behind them: out of position) and by the big blind (in position)
h = hand(2, ['Ah', 'Qh'], [...folds(0, 1), [2, 'raise', 2.5], [3, 'raise', 8], ...folds(4, 5), [2, 'call', 8]]);
assert.deepEqual(contexts(h).map(c => c.spot), ['CO, folded to you', 'Your open was 3-bet, out of position']);
assert.equal(contexts(h)[1].line, 'Preflop, your open was 3-bet');
assert.equal(contexts(h)[1].held, 'Preflop, with suited high cards');
h = hand(2, ['Ah', 'Qd'], [...folds(0, 1), [2, 'raise', 2.5], ...folds(3, 4), [5, 'raise', 9], [2, 'fold']]);
assert.equal(contexts(h)[1].spot, 'Your open was 3-bet, in position');
assert.equal(contexts(h)[1].held, 'Preflop, with offsuit high cards');
// a 3-bet in front of the user who has not acted, and a 4-bet back at the user
h = hand(5, ['Ac', '9d'], [[0, 'fold'], [1, 'raise', 2.5], [2, 'raise', 8], ...folds(3, 4), [5, 'fold']]);
assert.equal(contexts(h)[0].spot, 'Against an open and a 3-bet');
assert.equal(contexts(h)[0].held, 'Preflop, with an offsuit ace');
h = hand(3, ['Kc', 'Kd'], [...folds(0, 1), [2, 'raise', 2.5], [3, 'raise', 8], ...folds(4, 5), [2, 'raise', 20], [3, 'call', 20]]);
assert.deepEqual(contexts(h).map(c => c.spot), ['BTN against a CO open', 'Facing a 4-bet']);
// a limp that is raised
h = hand(4, ['7s', '6s'], [...folds(0, 1, 2, 3), [4, 'call', 1], [5, 'raise', 4], [4, 'fold']]);
assert.deepEqual(contexts(h).map(c => c.spot), ['SB, folded to you', 'SB, you limped and were raised']);

// --- after the flop ---
// the user opens the button, the big blind calls; the user bets the flop and is called,
// checks the turn back, and folds the river to a small bet
h = hand(3, ['As', 'Kd'], [...folds(0, 1, 2), [3, 'raise', 2.5], [4, 'fold'], [5, 'call', 2.5]], {
  board: ['Qh', '8s', '4d', '2c', '9h'],
  flop: [[5, 'check'], [3, 'bet', 1.8], [5, 'call', 1.8]],
  turn: [[5, 'check'], [3, 'check']],
  river: [[5, 'bet', 3], [3, 'fold']],
});
let c = contexts(h);
assert.equal(c.length, timeline(h).length, 'one context per decision of the timeline');
assert.deepEqual(c.map(x => x.spot), [
  'BTN, folded to you',
  'Flop, in position, you raised before the flop',
  'Turn, in position, after your flop bet was called',
  'River, in position, facing a bet of half the pot or less',   // 3 into 9.1
]);
assert.deepEqual(c.map(x => x.line), [
  'Preflop, folded to you',
  'Flop, after you raised before the flop',
  'Turn, after you bet the flop',
  'River, after you bet the flop and checked the turn',
]);
assert.deepEqual(c.map(x => x.held), ['Preflop, with offsuit high cards', 'Flop, with no pair', 'Turn, with no pair', 'River, with no pair']);
assert.deepEqual(c.map(x => x.street), ['Preflop', 'Flop', 'Turn', 'River']);

// the user defends the big blind: check-calls the flop, leads the turn after a checked-through... no:
// check-calls a big flop bet, then faces an overbet on the turn and has their own river bet raised
h = hand(5, ['Jh', 'Th'], [...folds(0, 1, 2), [3, 'raise', 2.5], [4, 'fold'], [5, 'call', 2.5]], {
  board: ['Jd', '7h', '2h', '2s', '9c'],
  flop: [[5, 'check'], [3, 'bet', 4.5], [5, 'call', 4.5]],
  turn: [[5, 'check'], [3, 'bet', 20], [5, 'call', 20]],
  river: [[5, 'bet', 10], [3, 'raise', 40], [5, 'fold']],
});
c = contexts(h);
assert.deepEqual(c.map(x => x.spot), [
  'BB against a BTN open',
  'Flop, out of position, you called before the flop',
  'Flop, out of position, facing a bet of more than half the pot',   // 4.5 into 5.5
  'Turn, out of position, after you called a flop bet',
  'Turn, out of position, facing a bet of more than the pot',       // 20 into 14.5
  'River, out of position, after you called a turn bet',
  'River, out of position, your bet was raised',
]);
assert.equal(c[4].line, 'Turn, after you check-called the flop');
assert.equal(c[6].line, 'River, after you check-called the flop and check-called the turn');
assert.equal(c[1].held, 'Flop, with top pair');
assert.equal(c[5].held, 'River, with top pair');
// a draw with no pair reads as the draw; a 3-bet pot says so; a checked-through street too
h = hand(5, ['Ah', '5h'], [...folds(0, 1, 2), [3, 'raise', 2.5], [4, 'fold'], [5, 'raise', 10], [3, 'call', 10]], {
  board: ['Kh', '7h', '2c', '3d'],
  flop: [[5, 'check'], [3, 'check']],
  turn: [[5, 'bet', 7], [3, 'fold']],
});
c = contexts(h);
assert.equal(c[1].spot, 'Flop, out of position, you raised before the flop (3-bet pot)');
assert.equal(c[1].held, 'Flop, with a flush draw');
assert.equal(c[2].spot, 'Turn, out of position, after the flop was checked through');
assert.equal(c[2].line, 'Turn, after you checked the flop');
// an unraised pot: the small blind limps, the big blind checks
h = hand(5, ['8c', '3d'], [...folds(0, 1, 2, 3), [4, 'call', 1], [5, 'check']], { board: ['Kh', '8h', '2c'], flop: [[4, 'check'], [5, 'bet', 1]] });
c = contexts(h);
assert.equal(c[0].spot, 'BB, behind a limper');
assert.equal(c[1].spot, 'Flop, in position, nobody raised before the flop');
assert.equal(c[1].line, 'Flop, in an unraised pot');
assert.equal(c[1].held, 'Flop, with a pair below top pair');

// --- the leaks ---
// A decision as the checker leaves it. `mine` is the solve's mix for the user's cards.
const FOLD_CALL_RAISE = [{ kind: 'fold' }, { kind: 'call' }, { kind: 'raise' }];
const dec = (street, actions, chosen, mine, evs) => {
  const best = Math.max(...evs);
  return { street, actions, freqs: actions.map(() => 1 / actions.length), mine, held: 1, chosen, evs, loss: best - evs[chosen] };
};
// The big blind against a button open, `n` times: the user folds `folded` of them, and each
// of the first `wrong` folds gives up 0.4 bb with cards the solve always calls.
function bbRows(n, folded, wrong) {
  const rows = [];
  for (let i = 0; i < n; i++) {
    const fold = i < folded, bad = i < wrong;
    const hnd = hand(5, ['9h', '8h'], [...folds(0, 1, 2), [3, 'raise', 2.5], [4, 'fold'], [5, fold ? 'fold' : 'call', fold ? undefined : 2.5]],
      { date: `2026-12-0${1 + (i % 5)} 20:00:00` });
    const entries = timeline(hnd);
    // right folds: the solve folds these cards; wrong ones: it calls them; calls: it calls
    entries[0].d = fold
      ? (bad ? dec('pre', FOLD_CALL_RAISE, 0, [0, 1, 0], [-1, -0.6, -0.9]) : dec('pre', FOLD_CALL_RAISE, 0, [1, 0, 0], [-1, -1.3, -1.8]))
      : dec('pre', FOLD_CALL_RAISE, 1, [0, 1, 0], [-1, -0.6, -0.9]);
    rows.push({ n: i, hand: hnd, entries, any: true, lost: entries[0].d.loss });
  }
  return rows;
}
let rows = bbRows(10, 6, 3);
let L = leaksOf(rows, 'spot');
assert.equal(L.hands, 10);
assert.equal(L.decisions, 10);
assert.ok(Math.abs(L.lost - 1.2) < 1e-9);
assert.equal(L.leaks.length, 1);
let k = L.leaks[0];
assert.equal(k.where, 'BB against a BTN open');
assert.equal(k.kind, 'fold');
assert.equal(k.times, 10);
assert.equal(k.mistakes, 3);
assert.ok(Math.abs(k.you - 0.6) < 1e-9, 'the user folds 6 of 10');
assert.ok(Math.abs(k.solve - 0.3) < 1e-9, 'the solve folds 3 of those 10 hands');
assert.equal(k.what, 'you fold too often');
assert.ok(Math.abs(k.lost - 1.2) < 1e-9);
assert.ok(Math.abs(k.per100 - 12) < 1e-9, '1.2 bb in 10 hands is 12 bb per 100');
assert.equal(k.ids.length, 3);
assert.deepEqual(k.ids, rows.slice(0, 3).map(r => r.hand.id));
assert.equal(k.at[k.ids[0]], 0, 'the hand opens at the decision of the leak');
// the other groupings name the same leak their own way
assert.equal(leaksOf(rows, 'street').leaks[0].where, 'Preflop');
assert.equal(leaksOf(rows, 'line').leaks[0].where, 'Preflop, against an open');
assert.equal(leaksOf(rows, 'held').leaks[0].where, 'Preflop, with suited connectors');
// a row with nothing checked is not counted as a hand
assert.equal(leaksOf([...rows, { hand: hand(0, ['2c', '7d'], [[0, 'fold']]), entries: [], any: false }], 'spot').hands, 10);

// folding the wrong hands: the user folds no more often than the solve, but not the hands it folds
rows = bbRows(10, 3, 3);   // three folds, all of them hands the solve calls; the solve folds none of the ten
for (const r of rows.slice(3, 7)) r.entries[0].d = dec('pre', FOLD_CALL_RAISE, 1, [1, 0, 0], [-1, -1.3, -1.8]);   // four calls the solve folds
L = leaksOf(rows, 'spot');
assert.deepEqual(L.leaks.map(l => `${l.kind}: ${l.what}`).sort(), ['call: you call too often', 'fold: you fold the wrong hands']);
const fold = L.leaks.find(l => l.kind === 'fold');
assert.ok(Math.abs(fold.you - 0.3) < 1e-9 && Math.abs(fold.solve - 0.4) < 1e-9);
assert.equal(leakWords('fold', false, 0.3, 0.4), 'you fold the wrong hands');
assert.equal(leakWords('fold', false, 0.3 + OFTEN, 0.3), 'you fold too often');
assert.equal(leakWords('bet', true, null, null), 'you bet the wrong size');
assert.equal(leakWords('raise', false, null, null), 'you raise too often');

// a wrong size is its own leak, and a bet is told from a raise by what it faces
const CHECK_BET_BET = [{ kind: 'check' }, { kind: 'bet' }, { kind: 'bet' }];
const FOLD_CALL_RAISE_POST = [{ kind: 'fold' }, { kind: 'call' }, { kind: 'raise' }, { kind: 'allin' }];
h = hand(3, ['As', 'Kd'], [...folds(0, 1, 2), [3, 'raise', 2.5], [4, 'fold'], [5, 'call', 2.5]], {
  board: ['Qh', '8s', '4d'], flop: [[5, 'check'], [3, 'bet', 4], [5, 'raise', 12], [3, 'raise', 97.5]],
});
let e = timeline(h);
e[0].d = dec('pre', [{ kind: 'fold' }, { kind: 'raise' }], 1, [0, 1], [0, 0.4]);
e[1].d = dec(0, CHECK_BET_BET, 2, [0.6, 0.4, 0], [0.9, 1.0, 0.5]);                 // the small bet was right: wrong size
e[2].d = dec(0, FOLD_CALL_RAISE_POST, 3, [0.5, 0.5, 0, 0], [0, 0.1, -2, -6]);      // an all-in over a raise: a raise
L = leaksOf([{ hand: h, entries: e, any: true }], 'spot');
assert.deepEqual(L.leaks.map(l => [l.where, l.kind, l.size, l.what]), [
  ['Flop, in position, your bet was raised', 'raise', false, 'you raise too often'],
  ['Flop, in position, you raised before the flop', 'bet', true, 'you bet the wrong size'],
]);
assert.equal(L.leaks[1].you, null, 'a wrong size has no how-often');
assert.equal(L.leaks[0].at[h.id], 2);

// noise, and an action the solve itself takes with these cards, are no mistake
h = hand(5, ['9h', '8h'], [...folds(0, 1, 2), [3, 'raise', 2.5], [4, 'fold'], [5, 'fold']]);
e = timeline(h);
e[0].d = dec('pre', FOLD_CALL_RAISE, 0, [0.5, 0.5, 0], [-1, -0.7, -2]);   // the solve folds these cards half the time
assert.equal(leaksOf([{ hand: h, entries: e, any: true }], 'spot').leaks.length, 0);
e[0].d = dec('pre', FOLD_CALL_RAISE, 0, [0, 1, 0], [-1, -0.97, -2]);     // 0.03 bb is noise
assert.equal(leaksOf([{ hand: h, entries: e, any: true }], 'spot').leaks.length, 0);
// cards the solve never brings there: counted in the times and the loss, not in the how-often
e[0].d = { ...dec('pre', FOLD_CALL_RAISE, 1, [0, 0, 0], [-1, -1.6, -2]), held: 0 };
L = leaksOf([{ hand: h, entries: e, any: true }], 'spot');
assert.equal(L.leaks[0].times, 1);
assert.equal(L.leaks[0].you, null);
assert.equal(L.leaks[0].what, 'you call too often');
// a decision that was not priced is left out
e[0].d = { ...dec('pre', FOLD_CALL_RAISE, 1, [0, 1, 0], [-1, -0.6, -2]), loss: null };
assert.equal(factsOf({ hand: h, entries: e, any: true }).length, 0);

// costliest first, and the other orders
rows = [...bbRows(10, 6, 3), ...bbRows(4, 0, 0)];
h = hand(2, ['Ks', '7d'], [...folds(0, 1), [2, 'raise', 2.5], ...folds(3, 4, 5)]);
e = timeline(h);
e[0].d = dec('pre', [{ kind: 'fold' }, { kind: 'raise' }], 1, [1, 0], [0, -2]);
rows.push({ hand: h, entries: e, any: true });
L = leaksOf(rows, 'spot');
assert.deepEqual(L.leaks.map(l => l.where), ['CO, folded to you', 'BB against a BTN open']);
assert.deepEqual(sortLeaks(L.leaks, 'mistakes', -1).map(l => l.mistakes), [3, 1]);
assert.deepEqual(sortLeaks(L.leaks, 'times', 1).map(l => l.times), [1, 14]);
assert.deepEqual(sortLeaks(L.leaks, 'lost', -1).map(l => l.where), ['CO, folded to you', 'BB against a BTN open']);

// --- the tags the stats read ---
// opened the button, bet the flop, checked the turn back, folded the river (the hand above)
h = hand(3, ['As', 'Kd'], [...folds(0, 1, 2), [3, 'raise', 2.5], [4, 'fold'], [5, 'call', 2.5]], {
  board: ['Qh', '8s', '4d', '2c', '9h'],
  flop: [[5, 'check'], [3, 'bet', 1.8], [5, 'call', 1.8]],
  turn: [[5, 'check'], [3, 'check']],
  river: [[5, 'bet', 3], [3, 'fold']],
});
assert.deepEqual(contexts(h).map(x => x.tag), [
  { pre: 'first', seat: 'BTN', first: true, vs: '' },
  { post: 0, facing: 'none', had: 'me', ip: true },
  { post: 1, facing: 'none', had: 'me', ip: true },
  { post: 2, facing: 'bet', had: 'nobody', ip: true },
]);
// the big blind calls an open, check-raises the flop and is called, bets the turn and is raised
h = hand(5, ['Jh', 'Th'], [...folds(0, 1, 2), [3, 'raise', 2.5], [4, 'fold'], [5, 'call', 2.5]], {
  board: ['Jd', '7h', '2h', '2s'],
  flop: [[5, 'check'], [3, 'bet', 2], [5, 'raise', 7], [3, 'call', 7]],
  turn: [[5, 'bet', 12], [3, 'raise', 40], [5, 'fold']],
});
assert.deepEqual(contexts(h).map(x => x.tag), [
  { pre: 'open', seat: 'BB', first: true, vs: 'BTN' },
  { post: 0, facing: 'none', had: 'them', ip: false },
  { post: 0, facing: 'bet', had: 'them', ip: false },
  { post: 1, facing: 'none', had: 'me', ip: false },
  { post: 1, facing: 'raise', had: 'me', ip: false },
]);
// an open that is 3-bet: the second decision is not the hand's first
h = hand(2, ['Ah', 'Qh'], [...folds(0, 1), [2, 'raise', 2.5], [3, 'raise', 8], ...folds(4, 5), [2, 'fold']]);
assert.deepEqual(contexts(h).map(x => x.tag), [{ pre: 'first', seat: 'CO', first: true, vs: '' }, { pre: 'threebet', seat: 'CO', first: false, vs: 'BTN' }]);
h = hand(5, ['Ac', '9d'], [[0, 'fold'], [1, 'raise', 2.5], [2, 'raise', 8], ...folds(3, 4), [5, 'fold']]);
assert.equal(contexts(h)[0].tag.pre, 'cold');

// --- you against the solve ---
assert.deepEqual(STATS.map(st => st.key), ['vpip', 'pfr', 'rfi', '3bet', 'f3b', 'bb', 'cbet', 'fcb', 'rf', 'bt', 'ft', 'br', 'fr', 'rr']);
assert.ok(STATS.every(st => st.tip && st.name && st.group));
// the big blind against a button open ten times: six folds, three of them hands the solve calls
rows = bbRows(10, 6, 3);
let st = Object.fromEntries(statsOf(rows).map(x => [x.key, x]));
assert.equal(st.vpip.times, 10);
assert.ok(Math.abs(st.vpip.you - 0.4) < 1e-9, 'the user plays 4 of 10');
assert.ok(Math.abs(st.vpip.solve - 0.7) < 1e-9, 'the solve plays 7 of those 10 hands');
assert.equal(st.vpip.mistakes, 3);
assert.ok(Math.abs(st.vpip.cost - 1.2) < 1e-9);
assert.deepEqual(st.vpip.ids, rows.slice(0, 3).map(r => r.hand.id));
assert.equal(st.vpip.at[st.vpip.ids[0]], 0);
assert.ok(Math.abs(st.bb.you - 0.4) < 1e-9 && Math.abs(st.bb.solve - 0.7) < 1e-9 && st.bb.times === 10);
assert.equal(st.pfr.you, 0);
assert.equal(st.pfr.solve, 0);
assert.equal(st.pfr.mistakes, 0, 'a fold where the solve calls does not move the raises');
assert.equal(st['3bet'].times, 10);
assert.equal(st.rfi.times, 0);
assert.equal(st.rfi.you, null, 'no times, no number');
assert.equal(st.cbet.times, 0);
// after the flop: the button's hand above, with a bet the solve checks and a river fold the solve calls
h = hand(3, ['As', 'Kd'], [...folds(0, 1, 2), [3, 'raise', 2.5], [4, 'fold'], [5, 'call', 2.5]], {
  board: ['Qh', '8s', '4d', '2c', '9h'],
  flop: [[5, 'check'], [3, 'bet', 1.8], [5, 'call', 1.8]],
  turn: [[5, 'check'], [3, 'check']],
  river: [[5, 'bet', 3], [3, 'fold']],
});
e = timeline(h);
e[0].d = dec('pre', [{ kind: 'fold' }, { kind: 'raise' }], 1, [0, 1], [0, 0.4]);
e[1].d = dec(0, CHECK_BET_BET, 1, [1, 0, 0], [1.0, 0.6, 0.2]);          // a c-bet the solve checks: 0.4
e[2].d = dec(1, CHECK_BET_BET, 0, [0.5, 0.5, 0], [1.0, 1.0, 0.5]);      // the solve mixes: no mistake
e[3].d = dec(2, FOLD_CALL_RAISE, 0, [0, 1, 0], [0, 0.9, -3]);           // a river fold the solve calls: 0.9
st = Object.fromEntries(statsOf([{ hand: h, entries: e, any: true }]).map(x => [x.key, x]));
assert.deepEqual([st.vpip.you, st.pfr.you, st.rfi.you, st.rfi.solve], [1, 1, 1, 1]);
assert.deepEqual([st.cbet.times, st.cbet.you, st.cbet.solve, st.cbet.mistakes], [1, 1, 0, 1]);
assert.ok(Math.abs(st.cbet.cost - 0.4) < 1e-9);
assert.deepEqual([st.bt.times, st.bt.you, st.bt.solve, st.bt.mistakes], [1, 0, 0.5, 0]);
assert.deepEqual([st.fr.times, st.fr.you, st.fr.solve, st.fr.mistakes], [1, 1, 0, 1]);
assert.ok(Math.abs(st.fr.cost - 0.9) < 1e-9);
assert.deepEqual([st.rr.times, st.rr.you, st.rr.solve, st.rr.mistakes], [1, 0, 0, 0], 'folding where the solve calls does not move the raises');
assert.equal(st.br.times, 0, 'the river was bet into: no bet of the user to count');
assert.equal(st.fcb.times, 0);
// a wrong size moves no number
e[1].d = dec(0, CHECK_BET_BET, 2, [0, 1, 0], [0.5, 1.0, 0.6]);
st = Object.fromEntries(statsOf([{ hand: h, entries: e, any: true }]).map(x => [x.key, x]));
assert.deepEqual([st.cbet.you, st.cbet.solve, st.cbet.mistakes, st.cbet.cost], [1, 1, 0, 0]);

// --- the preflop chart ---
assert.deepEqual(CHART_SPOTS.map(x => x[0]), ['first', 'open', 'limpers', 'threebet', 'cold', 'limped', 'fourbet']);
assert.deepEqual(CHART_KINDS, ['raise', 'call', 'check', 'fold']);
rows = bbRows(10, 6, 3);
// one more spot: the cutoff opens K7o where the solve folds, and a CO open the big blind folds rightly
h = hand(2, ['Ks', '7d'], [...folds(0, 1), [2, 'raise', 2.5], ...folds(3, 4, 5)]);
e = timeline(h);
e[0].d = dec('pre', [{ kind: 'fold' }, { kind: 'raise' }], 1, [1, 0], [0, -0.3]);
rows.push({ hand: h, entries: e, any: true });
h = hand(5, ['7c', '2d'], [...folds(0, 1), [2, 'raise', 2.5], ...folds(3, 4), [5, 'fold']]);
e = timeline(h);
e[0].d = dec('pre', FOLD_CALL_RAISE, 0, [1, 0, 0], [-1, -1.5, -2]);
rows.push({ hand: h, entries: e, any: true });
assert.deepEqual(chartSpots(rows), { spots: { open: 11, first: 1 }, vs: { BTN: 10, CO: 1 } });
let ch = chartOf(rows, { pre: 'open' });
assert.equal(ch.times, 11);
assert.equal(ch.n, 11);
assert.deepEqual(ch.kinds, ['raise', 'call', 'fold']);
assert.deepEqual(Object.keys(ch.cells).sort(), ['72o', '98s']);
let cell = ch.cells['98s'];
assert.deepEqual([cell.times, cell.n, cell.mistakes, cell.far], [10, 10, 3, false]);
assert.deepEqual(cell.did, { fold: 6, call: 4 });
assert.ok(Math.abs(cell.solve.fold - 0.3) < 1e-9 && Math.abs(cell.solve.call - 0.7) < 1e-9 && cell.solve.raise === 0);
assert.ok(Math.abs(cell.lost - 1.2) < 1e-9);
assert.equal(cell.ids.length, 10, 'a cell opens every deal of the hand in the spot');
assert.ok(Math.abs(ch.you.fold - 7 / 11) < 1e-9 && Math.abs(ch.solve.fold - 4 / 11) < 1e-9);
assert.equal(ch.differ.length, 1);
assert.deepEqual([ch.differ[0].did, ch.differ[0].best, ch.differ[0].mistakes, ch.differ[0].ids.length], ['fold', 'call', 3, 3]);
assert.deepEqual(ch.differ[0].classes.map(x => [x.cls, x.mistakes]), [['98s', 3]]);
// by the seat that opened
ch = chartOf(rows, { pre: 'open', vs: 'CO' });
assert.deepEqual([ch.times, Object.keys(ch.cells), ch.differ.length], [1, ['72o'], 0]);
// folded to the user
ch = chartOf(rows, { pre: 'first' });
assert.deepEqual([ch.times, ch.you.raise, ch.solve.raise, ch.solve.fold], [1, 1, 0, 1]);
assert.deepEqual([ch.differ[0].did, ch.differ[0].best, ch.differ[0].classes[0].cls], ['raise', 'fold', 'K7o']);
assert.equal(ch.cells.K7o.far, false, 'one mistake is no habit');
// far from the solve: the same mistake at least twice and at least every other time
assert.equal(FAR_TIMES, 2);
assert.equal(chartOf(bbRows(4, 3, 3), { pre: 'open' }).cells['98s'].far, true);
assert.equal(chartOf(bbRows(4, 3, 1), { pre: 'open' }).cells['98s'].far, false);
// a spot that never came up
ch = chartOf(rows, { pre: 'cold' });
assert.deepEqual([ch.times, ch.kinds, ch.differ, ch.you], [0, [], [], {}]);

console.log('hand leaks: ok');
