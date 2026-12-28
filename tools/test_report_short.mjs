// REPORTS "In short" (web/js/report_short.js): from a report's flops at one
// decision to the lines the page shows.
import assert from 'node:assert/strict';
import { inShort, lineText, actionName, FLOP_KINDS, MIN_SPREAD } from '../web/js/report_short.js';
import { TEX } from '../web/js/textures.js';
import { MADE_ORDER } from '../web/js/classify.js';

// every kind of flop a line can name is a REPORTS flop filter, so its name can switch the filter on
const filters = new Set(TEX.map(t => t[0]));
for (const [key] of FLOP_KINDS) assert.ok(filters.has(key), `${key} is a flop filter`);

assert.equal(actionName('Bet 6.77 (33%)', 'bet'), 'the 33% bet');
assert.equal(actionName('Raise 27.18', 'raise'), 'the raise to 27.18');
assert.equal(actionName('All-in 90', 'bet'), 'the all-in');
assert.equal(actionName('Check', 'check'), 'a check');

// ----- a first-to-act decision: check, small bet, big bet -----
const ACTIONS = ['Check', 'Bet 6.77 (33%)', 'Bet 15.38 (75%)'], KINDS = ['check', 'bet', 'bet'];
const made = freqsByKey => MADE_ORDER.map(key => ({ w: freqsByKey[key] ? 10 : 0, ev: 1, eq: 0.5, freqs: freqsByKey[key] || [0, 0, 0] }));
const flop = (board, freqs, ev, cats) => ({
  board, weight: 1, pot: 20,
  strat: { actor: 0, actions: ACTIONS, kinds: KINDS, freqs, w: 1 },
  players: [{ ev, w: 1, cats: cats ? { made: made(cats) } : null }, { ev: 20 - ev, w: 1, cats: null }],
});
const hands = { overpair: [0.1, 0.1, 0.8], top_pair: [0.2, 0.5, 0.3], underpair: [0.6, 0.3, 0.1], no_made: [0.3, 0.4, 0.3] };
const rows = [
  // ace-high: mostly the small bet, good for the bettor
  flop('AcKd4h', [0.05, 0.75, 0.20], 14, hands), flop('AcQd9d', [0.05, 0.80, 0.15], 14, hands),
  flop('AcJd2h', [0.05, 0.70, 0.25], 14, hands), flop('Ac8d3h', [0.05, 0.85, 0.10], 14, hands),
  // low and connected: checked a lot, bad for the bettor
  flop('8c7d6h', [0.70, 0.10, 0.20], 8, hands), flop('7c6d5h', [0.75, 0.05, 0.20], 8, hands),
  flop('6c5d4h', [0.65, 0.15, 0.20], 8, hands), flop('8c6d5h', [0.80, 0.10, 0.10], 8, hands),
  // queen-high: the big bet
  flop('QcJd4h', [0.10, 0.20, 0.70], 11, hands), flop('Qc9d3h', [0.10, 0.15, 0.75], 11, hands),
  flop('Qc7d2h', [0.10, 0.25, 0.65], 11, hands), flop('KcTd5h', [0.10, 0.20, 0.70], 11, hands),
];
const short = inShort(rows, { names: ['BB', 'BTN'] });
assert.equal(short.who, 'BB');
assert.equal(short.flops, 12);
const by = Object.fromEntries(short.lines.map(l => [l.key, l]));
const text = key => lineText(by[key]);

// how often: bets and checks add to 100, the usual size is named with its share
assert.equal(text('often'), 'BB bets 71% of the time and checks 29%. The usual size is the 33% bet (36%), ahead of the 75% bet (35%).');
// the big bet: most on king- and queen-high, least on ace-high or low
assert.match(text('size'), /^The 75% bet is used most on king- and queen-high flops \(70%\) and least on /);
// checks: most on low / connected flops
assert.match(text('quiet'), /^BB checks most on (low|connected) flops \(7\d%\) and least on ace-high flops \(5%\)\.$/);
// the names of the kinds of flop are links to their filter
assert.ok(by.quiet.parts.some(p => p[0] === 'tex' && p[1] === 'acehigh'));
// by hand: the big bet from overpairs, checks from underpairs
assert.match(text('hands'), /the 75% bet comes most from overpairs \(80%\)/);
assert.match(text('hands'), /Checks come most from underpairs \(60%\)\./);
assert.equal(by.hands.view, 'hands');
// the money: EV as a share of the pot
const prizes = inShort(rows, { chipEv: false });
assert.deepEqual(prizes.lines.map(l => l.key), short.lines.filter(l => l.key !== 'ev').map(l => l.key));
assert.match(text('ev'), /^BB does best on ace-high flops \(70% of the pot\) and worst on (low|connected) flops \(40%\)\.$/);
// the flops furthest from the usual play, as flops to pick
assert.equal(by.odd.parts.filter(p => p[0] === 'board').length, 3);
assert.match(text('odd'), /check 80%/);

// ----- facing a bet: fold, call, raise -----
{
  const A = ['Fold', 'Call', 'Raise 27.18'], K = ['fold', 'call', 'raise'];
  const f = (board, freqs) => ({ board, weight: 1, pot: 27, strat: { actor: 1, actions: A, kinds: K, freqs, w: 1 }, players: [{ ev: 17, w: 1 }, { ev: 10, w: 1 }] });
  const s = inShort([
    f('AcKd4h', [0.5, 0.45, 0.05]), f('AcQd9d', [0.5, 0.45, 0.05]), f('AcJd2h', [0.5, 0.45, 0.05]),
    f('8c7d6h', [0.2, 0.7, 0.1]), f('7c6d5h', [0.2, 0.7, 0.1]), f('6c5d4h', [0.2, 0.7, 0.1]),
  ], { names: ['BB', 'BTN'] });
  assert.equal(lineText(s.lines[0]), 'BTN folds 35%, calls 58% and raises 8%.');
  assert.match(lineText(s.lines.find(l => l.key === 'quiet')), /^BTN folds most on ace-high flops \(50%\) and least on (low|connected) flops \(20%\)\.$/);
  assert.ok(!s.lines.some(l => l.key === 'size'), 'one raise size: no line about sizes');
  assert.ok(!s.lines.some(l => l.key === 'hands'), 'no hand classes in the report: no line about hands');
}

// ----- nothing to say -----
assert.equal(inShort([], {}), null);
assert.equal(inShort([{ board: 'AcKd4h', strat: null, players: [] }], {}), null);
// every flop plays alike: only the first line is left
{
  const same = ['AcKd4h', 'AcQd9d', 'AcJd2h', '8c7d6h', '7c6d5h', '6c5d4h'].map(b => flop(b, [0.3, 0.4, 0.3], 10));
  const s = inShort(same, { names: ['OOP', 'IP'] });
  assert.deepEqual(s.lines.map(l => l.key), ['often']);
  assert.ok(MIN_SPREAD > 0);
}
// a flop's weight counts: a flop that comes three times as often pulls the average
{
  const a = flop('AcKd4h', [1, 0, 0], 10), b = flop('8c7d6h', [0, 1, 0], 10);
  a.weight = 3;
  assert.match(lineText(inShort([a, b], {}).lines[0]), /^OOP bets 25% of the time and checks 75%\./);
}
console.log('report_short ok');
