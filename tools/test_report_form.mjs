// node tools/test_report_form.mjs
import assert from 'node:assert/strict';
import { spotLine, durationWords, estimateLine, cardWarning, queueLine, timeLeft, canQueue } from '../web/js/report_form.js';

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
assert.equal(same.rough, false);
const other = estimateLine({ flops: 47, estimate: { seconds: 5000, basis: 'other', from: 'x' } });
assert.equal(other.text, 'Takes roughly 1 h 25 min');
assert.match(other.tip, /rough guide/);
assert.equal(other.rough, true);
assert.equal(estimateLine({ flops: 47, estimate: null }), null);
assert.equal(estimateLine({ flops: 47 }), null);
assert.equal(estimateLine(null), null);

// what does not fit on the graphics card
const card = (short, body = {}) => cardWarning({ short: { flops: 95, over: 0, after: 0, step: 'why', need_gb: 6.1, room_gb: 5, room: 'most', ...short } }, body);
// the line itself is short, the numbers and what helps are in its tip
assert.equal(card({ over: 25 }).text,
  '25 of the 95 flops do not fit on your graphics card and will run on the processor, many times slower.');
assert.match(card({ over: 25 }).tip, /^They need up to 6\.1 GB of the card's memory, and GTOpen can use 5 GB\. /);
assert.equal(card({ over: 1, room: 'others' }).text,
  '1 of the 95 flops does not fit in what is free on your graphics card now and will run on the processor, many times slower.');
assert.match(card({ over: 1, room: 'others' }).tip, /^It needs up to 6\.1 GB of the card's memory, and 5 GB is free\. Closing other programs that use the card, such as a game, can help\. /);
assert.deepEqual(['most', 'others', 'beside'].map(room => card({ over: 1, room }).now), [false, true, true]);
assert.match(card({ over: 95, room: 'beside' }).text, /^None of the 95 flops fits in .* now, so all will run on the processor/);
assert.match(card({ over: 95, room: 'beside' }).tip, /and the solve that is running leaves 5 GB\. It is quicker to start the report when that solve has ended\. /);
// the answer to a player model, and WHY's second solve, which only some flops get
assert.match(card({ after: 64, step: 'model' }).text, /^On 64 of the 95 flops the answer to the player model does not fit on your graphics card and will run on the processor/);
assert.match(card({ after: 64 }).text, /^On up to 64 of the 95 flops the second solve for WHY does not fit/);
assert.match(card({ over: 25, after: 40, step: 'model' }).tip, /^On 40 more, the answer to the player model does not fit either\. They need/);
assert.match(card({ over: 12 }, { sweep: {} }).text, /^With the smallest bet size, 12 of the 95 flops do not fit/);
// what helps depends on what does not fit
const helps = (short, body) => card(short, body).tip.match(/WHY|trust/)?.[0];
assert.equal(helps({ after: 9 }), 'WHY');
assert.equal(helps({ over: 9 }), undefined);
assert.equal(helps({ after: 9, step: 'model' }, { villain: { trust: 0.5 } }), 'trust');
assert.equal(helps({ after: 9, step: 'model' }, { villain: {} }), undefined);
// all fits, no card, an older server, or no answer in time
assert.equal(card({}), null);
assert.equal(cardWarning({ short: null }), null);
assert.equal(cardWarning({}), null);
assert.equal(cardWarning(undefined), null);
// three players: their seats and stacks, and no word from two-player reports
const spot3 = { ranges: ['AA', 'KK', 'QQ'], starting_pot: 7.5, stacks: [97.5, 97.5, 97.5], rake_pct: 0, seats: ['BB', 'CO', 'BTN'] };
assert.equal(spotLine(spot3), 'BB · CO · BTN · pot 7.5 · stack 97.5');
assert.equal(spotLine({ ...spot3, stacks: [97.5, 40, 97.5], rake_pct: 5 }), 'BB · CO · BTN · pot 7.5 · stacks 97.5 / 40 · 5% rake');
assert.match(estimateLine({ flops: 47, estimate: null }, { three: true }).text, /No earlier three-player report/);
assert.equal(estimateLine({ flops: 47, estimate: { seconds: 1500, basis: 'same' } }, { three: true }).text, 'Takes about 25 min');
assert.equal(estimateLine(null, { three: true }), null);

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
