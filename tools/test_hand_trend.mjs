// My Hands over time: node tools/test_hand_trend.mjs
import assert from 'node:assert/strict';
import { SPANS, SITTING_GAP, TREND_HANDS, TREND_MISTAKES, weekStart, shortDay, dated, periodsOf, trendsOf, niceTop } from '../web/js/hand_trend.js';
import { timeline } from '../web/js/hand_words.js';

const POS = ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'];
const steps = list => list.map(([p, a, to]) => ({ p, a, ...(to == null ? {} : { to }) }));
let ids = 0;
// the big blind against a button open; `fold` folds, and `bad` makes that fold a 0.4 bb mistake
function row(date, { fold = false, bad = false, any = true } = {}) {
  const hand = {
    id: `h${++ids}`, date, bb: 1, n: 6, hero: 5, cards: ['9h', '8h'], ante: 0, posts: [0, 0, 0, 0, 0.5, 1],
    seats: POS.map(pos => ({ pos, stack: 100 })), flop: [], turn: [], river: [], board: [],
    pre: steps([[0, 'fold'], [1, 'fold'], [2, 'fold'], [3, 'raise', 2.5], [4, 'fold'], [5, fold ? 'fold' : 'call', fold ? undefined : 2.5]]),
  };
  const entries = timeline(hand);
  const actions = [{ kind: 'fold' }, { kind: 'call' }, { kind: 'raise' }];
  const evs = bad || !fold ? [-1, -0.6, -0.9] : [-1, -1.3, -1.8];
  const chosen = fold ? 0 : 1;
  entries[0].d = { street: 'pre', actions, freqs: [1 / 3, 1 / 3, 1 / 3], mine: bad || !fold ? [0, 1, 0] : [1, 0, 0], held: 1, chosen, evs, loss: Math.max(...evs) - evs[chosen] };
  return { n: ids, hand, entries, any, lost: entries[0].d.loss };
}

assert.deepEqual(SPANS.map(s => s[0]), ['sitting', 'week', 'month']);
assert.equal(weekStart('2026-12-10'), '2026-12-07', 'a Thursday belongs to the week of its Monday');
assert.equal(weekStart('2026-12-07'), '2026-12-07');
assert.equal(weekStart('2026-03-01'), '2026-02-23', 'a Sunday ends its week');
assert.equal(shortDay('2026-03-03 20:15:09'), '3 Mar');
assert.equal(shortDay('2026-03-03', true), '3 Mar 2026');
assert.deepEqual([niceTop(9.8), niceTop(3), niceTop(0.42), niceTop(10), niceTop(0), niceTop(120)], [10, 5, 0.5, 10, 1, 200]);

// --- the spans ---
let rows = [
  row('2026-03-03 20:00:00', { fold: true, bad: true }),
  row('2026-03-03 20:30:00'),
  row('2026-03-03 22:00:00'),                               // 90 minutes later: a new sitting
  row('2026-03-10 19:00:00', { fold: true, bad: true }),
  row('2026-04-02 19:00:00'),
  row('', { fold: true, bad: true }),                       // no date: left out and counted
  row('2026-04-03 19:00:00', { any: false }),               // not checked: left out
];
// out of order on purpose: the spans go by the dates
rows = [rows[4], rows[0], rows[6], rows[2], rows[1], rows[5], rows[3]];
assert.deepEqual([dated(rows).list.length, dated(rows).undated], [5, 1]);
let P = periodsOf(rows, 'month');
assert.deepEqual([P.hands, P.undated], [5, 1]);
assert.deepEqual(P.periods.map(p => [p.key, p.label, p.title, p.hands, p.open]), [['2026-03', 'Mar', 'Mar 2026', 4, false], ['2026-04', 'Apr', 'Apr 2026', 1, true]]);
assert.ok(Math.abs(P.periods[0].lost - 0.8) < 1e-9 && Math.abs(P.periods[0].per100 - 20) < 1e-9);
assert.equal(P.periods[0].ids.length, 4);
P = periodsOf(rows, 'week');
assert.deepEqual(P.periods.map(p => [p.key, p.label, p.title, p.hands, p.open]), [
  ['2026-03-02', '2 Mar', 'Week of 2 Mar 2026', 3, false], ['2026-03-09', '9 Mar', 'Week of 9 Mar 2026', 1, false], ['2026-03-30', '30 Mar', 'Week of 30 Mar 2026', 1, true]]);
P = periodsOf(rows, 'sitting');
assert.equal(SITTING_GAP, 60);
assert.deepEqual(P.periods.map(p => [p.label, p.sub, p.title, p.hands]), [
  ['3 Mar', '20:00', '3 Mar 2026, 20:00 to 20:30', 2], ['3 Mar', '22:00', '3 Mar 2026, 22:00', 1],
  ['10 Mar', '19:00', '10 Mar 2026, 19:00', 1], ['2 Apr', '19:00', '2 Apr 2026, 19:00', 1]]);
// a month whose last day was played is over; two years put the year in the label
P = periodsOf([row('2025-12-30 19:00:00'), row('2026-01-31 19:00:00')], 'month');
assert.deepEqual(P.periods.map(p => [p.label, p.open]), [['Dec 25', false], ['Jan 26', false]]);
assert.deepEqual(periodsOf([], 'month'), { periods: [], hands: 0, undated: 0 });

// --- then and now ---
assert.equal(trendsOf(rows), null, 'too few hands to compare');
// 600 hands, one a minute; `wrong(i)` says which are the wrong fold
const many = wrong => Array.from({ length: 600 }, (_, i) => {
  const t = new Date(Date.UTC(2026, 2, 1 + Math.floor(i / 60), 19, i % 60)).toISOString();
  return row(`${t.slice(0, 10)} ${t.slice(11, 19)}`, wrong(i) ? { fold: true, bad: true } : {});
});
assert.ok(TREND_HANDS <= 600 && TREND_MISTAKES === 8);
// a leak that fades: every 5th hand at first, every 50th at the end
let T = trendsOf(many(i => (i < 200 ? i % 5 === 0 : i >= 400 ? i % 50 === 0 : i % 10 === 0)));
assert.deepEqual([T.then.hands, T.now.hands, T.then.from, T.now.to], [200, 200, '2026-03-01 19:00:00', '2026-03-10 19:59:00']);
assert.equal(T.leaks.length, 1);
let l = T.leaks[0];
assert.equal(l.where, 'BB against a BTN open');
assert.ok(Math.abs(l.then - 8) < 1e-9, '40 mistakes of 0.4 bb in 200 hands are 8 bb per 100');
assert.ok(Math.abs(l.now - 0.8) < 1e-9);
assert.equal(l.verdict, 'fixed');
assert.equal(l.points.length, 4, 'a point for every 150 hands, eight at most');
assert.ok(l.points[0] > l.points[3]);
assert.equal(l.ids.length, 64, 'the row opens every mistake of the leak');
// the other way round
T = trendsOf(many(i => (i < 200 ? i % 50 === 0 : i >= 400 ? i % 5 === 0 : false)));
assert.equal(T.leaks[0].verdict, 'worse');
// much the same, and too few to tell
assert.equal(trendsOf(many(i => i % 10 === 0)).leaks[0].verdict, 'same');
assert.equal(trendsOf(many(i => i === 3 || i === 590 || i === 300)).leaks[0].verdict, 'early');
assert.deepEqual(trendsOf(many(() => false)).leaks, []);

console.log('hand trend: ok');
