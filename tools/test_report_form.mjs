// node tools/test_report_form.mjs
import assert from 'node:assert/strict';
import { spotLine, durationWords, estimateLine, queueLine, timeLeft, canQueue } from '../web/js/report_form.js';

// the spot line names the seats when the spot knows them
assert.equal(spotLine({ positions: ['BB', 'BTN'], starting_pot: 20.5, effective_stack: 89.75, rake_pct: 5 }),
  'BB vs BTN · pot 20.5 · stack 89.75 · 5% rake');
assert.equal(spotLine({ starting_pot: 60, effective_stack: 970, rake_pct: 0 }), 'OOP vs IP · pot 60 · stack 970');
assert.equal(spotLine({ starting_pot: 5.5, effective_stack: 37.5, rake_pct: 0, seven_deuce: { gain: 15, pay: 5 } }),
  'OOP vs IP · pot 5.5 · stack 37.5 · 7-2 prize 15');
assert.equal(spotLine({ starting_pot: 5.5, effective_stack: 25, rake_pct: 0, icm: { payouts: [50, 30, 20] } }),
  'OOP vs IP · pot 5.5 · stack 25 · tournament payouts');
assert.equal(spotLine(null), '');

// times read like a person says them
assert.equal(durationWords(20), 'under a minute');
assert.equal(durationWords(60 * 12 + 10), '12 min');
assert.equal(durationWords(60 * 59.4), '59 min');
assert.equal(durationWords(60 * 62), '1 h');
assert.equal(durationWords(60 * 78), '1 h 20 min');
assert.equal(durationWords(60 * 60 * 9.4), '9 h 25 min');
assert.equal(durationWords(60 * 60 * 14.6), '15 hours');
assert.equal(durationWords(NaN), '');
assert.equal(durationWords(-1), '');

// the estimate says how far to trust it
const same = estimateLine({ flops: 47, estimate: { seconds: 1500, basis: 'same', from: 'BB 3-bets BTN' } });
assert.equal(same.text, 'Takes about 25 min');
assert.match(same.tip, /“BB 3-bets BTN”.*same spot/);
const other = estimateLine({ flops: 47, estimate: { seconds: 5000, basis: 'other', from: 'x' } });
assert.equal(other.text, 'Takes roughly 1 h 25 min');
assert.match(other.tip, /rough guide/);
assert.equal(estimateLine({ flops: 47, estimate: null }), null);
assert.equal(estimateLine({ flops: 47 }), null);
assert.equal(estimateLine(null), null);

// the queue
assert.equal(queueLine({ name: 'SRP', flops: 95, kind: 'report', estimate: { seconds: 2400, basis: 'same' } }, 0),
  '1 · SRP · 95 flops · about 40 min');
assert.equal(queueLine({ name: 'Sizes', flops: 1, kind: 'sweep' }, 1), '2 · Sizes · 1 flop · best size');
assert.equal(queueLine({ name: 'x', flops: 47, kind: 'report', estimate: { seconds: 600, basis: 'other' } }, 2),
  '3 · x · 47 flops · roughly 10 min');

// time left on the running report
assert.equal(timeLeft({ done: 10, total: 30, seconds: 600 }), '20 min left');
assert.equal(timeLeft({ done: 0, total: 30, seconds: 5 }), '');
assert.equal(timeLeft({ done: 30, total: 30, seconds: 600 }), '');

// an older server's status has no queue
assert.equal(canQueue({ running: false }), false);
assert.equal(canQueue({ running: false, queue: [] }), true);

console.log('report_form ok');
