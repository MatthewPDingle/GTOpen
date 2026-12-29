// About how long something still takes, in words (web/js/time_left.js), and where a
// running solve says it. Run: node tools/test_time_left.mjs
import assert from 'node:assert/strict';
import { LEFT_TIP, solveLeft, timeLeft } from '../web/js/time_left.js';
import { statusChips } from '../web/js/preflop_status.js';

// a check of My Hands
assert.deepEqual([0, 50, 1000, 3 * 3600].map(timeLeft), ['', 'about a minute left', 'about 17 min left', 'about 3.0 hours left']);

const running = left_secs => ({ state: 'running', left_secs });
const say = seconds => solveLeft(running(seconds));
assert.deepEqual([0, 12, 49.9].map(say), Array(3).fill('under a minute left'));
assert.deepEqual([50, 89].map(say), Array(2).fill('about a minute left'));
assert.deepEqual([90, 200, 594].map(say), ['about 2 min left', 'about 3 min left', 'about 10 min left']);
// a guess: from ten minutes on in steps of five, from an hour on in half hours
assert.deepEqual([620, 740, 760, 1700, 3440].map(say),
  ['about 10 min left', 'about 10 min left', 'about 15 min left', 'about 30 min left', 'about 55 min left']);
assert.deepEqual([3460, 4400, 4600, 9000, 36000].map(say),
  ['about 60 min left', 'about 60 min left', 'about 1.5 hours left', 'about 2.5 hours left', 'about 10.0 hours left']);

// nothing while nobody can say, for a solve that is being stopped or has ended, and from an older server
for (const st of [running(null), running(undefined), running(NaN), { state: 'done', left_secs: 100 }, { state: 'stopped' }, {}, null, undefined]) {
  assert.equal(solveLeft(st), '');
}
assert.equal(solveLeft(running(300), true), '');

// the Preflop Lab says it in a chip beside the engine's
const lab = { state: 'running', phase: 'iterating', iteration: 400, gap_total: 0.0123, left_secs: 130 };
const chips = (st, opts) => statusChips(st, opts).map(c => c.label);
assert.deepEqual(chips(lab), ['CPU', 'about 2 min left']);
assert.equal(statusChips(lab)[1].tip, LEFT_TIP);
assert.deepEqual(chips({ ...lab, phase: 'measuring' }), ['CPU', 'about 2 min left']);
assert.deepEqual(chips({ ...lab, left_secs: null }), ['CPU']);
// STOP pressed here, or on another page
assert.deepEqual(chips(lab, { stopping: true }), ['CPU']);
assert.deepEqual(chips({ ...lab, stopping: true }), ['CPU']);

console.log('time left: ok');
