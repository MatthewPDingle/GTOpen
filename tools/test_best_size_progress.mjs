import assert from 'node:assert/strict';

// Browse's "find best size" shows a progress bar while the sizes solve. The
// server only reports which solve it is on ("size 50% (3/5)", "refine 62%
// (1/3)"), so the bar's position is worked out on the page: finished solves
// set it, the clock moves it inside the running one.
const { sweepProgress } = await import('../web/js/best_size.js');

const close = (a, b) => assert.ok(Math.abs(a - b) < 1e-9, `${a} is not ${b}`);
const at = o => sweepProgress({ grid: 5, total: 8, ...o });

// nothing to read yet: an empty bar
assert.deepEqual(at({ step: '' }), { index: -1, value: 0 });
assert.deepEqual(at({ step: undefined }), { index: -1, value: 0 });
assert.deepEqual(at({ step: 'starting' }), { index: -1, value: 0 });

// each candidate size is one share of the bar; five sizes and up to three
// refinements make eight
assert.equal(at({ step: 'size 25% (1/5)' }).index, 0);
close(at({ step: 'size 25% (1/5)' }).value, 0);
close(at({ step: 'size 50% (3/5)' }).value, 2 / 8);
close(at({ step: 'size 125% (5/5)' }).value, 4 / 8);
assert.equal(at({ step: 'size 12.5% (2/5)' }).index, 1);

// refinements come after every size
assert.equal(at({ step: 'refine 62% (1/3)' }).index, 5);
close(at({ step: 'refine 62% (1/3)' }).value, 5 / 8);
close(at({ step: 'refine 58.5% (3/3)' }).value, 7 / 8);

// inside a solve the bar follows the clock: the finished solves took 10 s
// each, so 5 s into the third one it is half way through that share (which
// never fills past 90% while the solve still runs)
close(at({ step: 'size 50% (3/5)', ms: 25000, stepMs: 5000 }).value, (2 + 0.9 * 0.5) / 8);
close(at({ step: 'size 50% (3/5)', ms: 60000, stepMs: 40000 }).value, (2 + 0.9) / 8);

// the first solve has nothing to go by: it creeps, and stays under its share
const first = [1000, 10000, 60000, 600000].map(stepMs => at({ step: 'size 25% (1/5)', ms: stepMs, stepMs }).value);
for (let i = 1; i < first.length; i++) assert.ok(first[i] > first[i - 1], 'the first solve keeps moving');
assert.ok(first[0] > 0 && first.at(-1) < 1 / 8);

// the bar never goes back when the next solve starts
let last = 0;
const walk = [
  ['size 25% (1/5)', 0, 0], ['size 25% (1/5)', 9000, 9000],
  ['size 33% (2/5)', 10000, 0], ['size 33% (2/5)', 30000, 20000],
  ['size 50% (3/5)', 31000, 0], ['size 75% (4/5)', 40000, 0], ['size 125% (5/5)', 52000, 2000],
  ['refine 62% (1/3)', 60000, 0], ['refine 58% (2/3)', 75000, 1000], ['refine 60% (3/3)', 99000, 9000],
];
for (const [step, ms, stepMs] of walk) {
  const v = at({ step, ms, stepMs }).value;
  assert.ok(v >= last, `${step} at ${ms} ms moved back: ${v} < ${last}`);
  assert.ok(v <= 1);
  last = v;
}

// a server that did not say how many solves it runs, and odd totals
close(sweepProgress({ step: 'size 50% (2/2)', grid: 2 }).value, 1 / 2);
close(sweepProgress({ step: 'refine 40% (1/3)', grid: 2 }).value, 2 / 5);
assert.ok(sweepProgress({ step: 'refine 40% (3/3)', grid: 5, total: 6 }).value <= 1);
close(sweepProgress({ step: 'size 50% (1/1)', grid: 1, total: 1, ms: 5000, stepMs: 5000 }).value,
  0.9 * (1 - Math.exp(-5000 / 20000)));

console.log('ok: find best size progress');
