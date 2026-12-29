import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { BRUSH_ACTIONS, pureBrush, setShare, brushParts, handBrush, brushText, classCombos, rangeTotals, copyChart, pasteChart,
  wheelActions, nudgeHand, isMixedBrush, rememberMix, mixBrush, holdHands, setHeldHands } from '../web/js/preflop_brush.js';

const shares = brush => [brush.call, brush.raise, brush.jam];

// A name on its own is the old brush: one action, every time.
assert.deepEqual(shares(pureBrush('call')), [100, 0, 0]);
assert.deepEqual(shares(pureBrush('raise')), [0, 100, 0]);
assert.deepEqual(shares(pureBrush('jam')), [0, 0, 100]);
assert.deepEqual(shares(pureBrush('fold')), [0, 0, 0]);
assert.deepEqual(brushParts(pureBrush('fold')), { raise: 0, jam: 0, call: 0, fold: 1 });

// The mix the editor could not paint before: call 60%, raise 40%. One number
// is enough, the call share gives way.
let brush = setShare(pureBrush('call'), 'raise', 40);
assert.deepEqual(shares(brush), [60, 40, 0]);
assert.deepEqual(brushParts(brush), { raise: 0.4, jam: 0, call: 0.6, fold: 0 });
assert.equal(brushText(brush), 'raise 40% · call 60%');

// The number just typed stays. The share changed longest ago gives way first.
brush = setShare(brush, 'jam', 10);
assert.deepEqual(shares(brush), [50, 40, 10]);
brush = setShare(brush, 'call', 70);
assert.deepEqual(shares(brush), [70, 20, 10], 'raise was changed before jam, so raise gives way');
brush = setShare(brush, 'jam', 100);
assert.deepEqual(shares(brush), [0, 0, 100]);

// Lowering a share leaves the room to fold, never to another action.
brush = setShare(setShare(pureBrush('call'), 'raise', 40), 'call', 25);
assert.deepEqual(shares(brush), [25, 40, 0]);
assert.equal(brushParts(brush).fold, 0.35);
assert.equal(brushText(brush), 'raise 40% · call 25% · fold 35%');

// What is typed is read as a whole percent from 0 to 100.
assert.deepEqual(shares(setShare(pureBrush('fold'), 'raise', '12.6')), [0, 13, 0]);
assert.deepEqual(shares(setShare(pureBrush('fold'), 'raise', 400)), [0, 100, 0]);
assert.deepEqual(shares(setShare(pureBrush('call'), 'raise', -5)), [100, 0, 0]);
assert.deepEqual(shares(setShare(pureBrush('call'), 'raise', 'x')), [100, 0, 0]);
assert.deepEqual(shares(setShare(pureBrush('call'), 'fold', 50)), [100, 0, 0], 'fold is the remainder, not a share to set');

// Typing "100" into the raise box passes through 1 and 10. The editor applies
// each keystroke to the brush as it was before typing, so the steps on the
// way do not matter: the result is the same as setting 100 at once.
const before = setShare(pureBrush('call'), 'jam', 30);
for (const typed of ['1', '10', '100', '10', '40']) {
  const step = setShare(before, 'raise', typed);
  assert.equal(step.call + step.raise + step.jam <= 100, true);
}
assert.deepEqual(shares(setShare(before, 'raise', '40')), [30, 40, 30]);

// Where checking is free nothing folds: the remainder checks.
const free = brushParts(setShare(pureBrush('fold'), 'raise', 30), true);
assert.equal(free.fold, 0);
assert.equal(free.call, 0.7);
assert.equal(free.raise, 0.3);
assert.equal(brushText(setShare(pureBrush('fold'), 'raise', 30), true), 'raise 30% · check 70%');
assert.equal(brushText(pureBrush('fold'), true), 'check 100%');

// Every brush paints shares that add up to 1 with the fold share.
for (const call of [0, 15, 60, 100]) for (const raise of [0, 40, 85]) for (const jam of [0, 5, 100]) {
  const made = setShare(setShare(setShare(pureBrush('fold'), 'call', call), 'raise', raise), 'jam', jam);
  for (const freeCheck of [false, true]) {
    const parts = brushParts(made, freeCheck);
    assert.ok(Math.abs(parts.call + parts.raise + parts.jam + parts.fold - 1) < 1e-9);
    assert.ok(BRUSH_ACTIONS.every(a => parts[a] >= 0 && parts[a] <= 1));
  }
}

// Picking a hand up gives the brush that paints it back.
assert.deepEqual(shares(handBrush(0.6, 0.4, 0)), [60, 40, 0]);
assert.deepEqual(shares(handBrush(0, 0, 0)), [0, 0, 0]);
// rounding up twice would make 101: the biggest share gives the point back
assert.deepEqual(shares(handBrush(0.335, 0.335, 0.33)), [33, 34, 33]);
const thirds = handBrush(0.335, 0.335, 0.335);
assert.ok(thirds.call + thirds.raise + thirds.jam <= 100);
// a hand stored over-full is read the way the engine reads it, scaled to 1
assert.deepEqual(shares(handBrush(1, 1, 0)), [50, 50, 0]);
// and the picked-up brush can be mixed further
assert.deepEqual(shares(setShare(handBrush(0.6, 0.4, 0), 'jam', 20)), [40, 40, 20]);

// Totals under the grid: the share of all 1,326 hands, pairs 6, suited 4, offsuit 12.
assert.equal(classCombos(12 * 14), 6);        // AA
assert.equal(classCombos(12 * 13 + 11), 4);   // AKs: hi*13+lo
assert.equal(classCombos(11 * 13 + 12), 12);  // AKo: lo*13+hi
let combos = 0;
for (let index = 0; index < 169; index++) combos += classCombos(index);
assert.equal(combos, 1326);
const policy = { call: new Array(169).fill(0), raise: new Array(169).fill(0), jam: new Array(169).fill(0) };
assert.ok(Math.abs(rangeTotals(policy).fold - 100) < 1e-9);
assert.equal(rangeTotals(policy).raise, 0);
policy.raise[12 * 14] = 1;            // AA always raises
policy.call[12 * 13 + 11] = 0.6;      // AKs: call 60, raise 40
policy.raise[12 * 13 + 11] = 0.4;
let totals = rangeTotals(policy);
assert.ok(Math.abs(totals.raise - (6 + 1.6) / 1326 * 100) < 1e-9);
assert.ok(Math.abs(totals.call - 2.4 / 1326 * 100) < 1e-9);
assert.ok(Math.abs(totals.raise + totals.jam + totals.call + totals.fold - 100) < 1e-9);
// free check: what does not raise checks
totals = rangeTotals(policy, true);
assert.equal(totals.fold, 0);
assert.ok(Math.abs(totals.raise + totals.call - 100) < 1e-9);
assert.deepEqual(rangeTotals(null), { raise: 0, jam: 0, call: 0, fold: 0 });

// Copy and paste of a whole chart. The copy is its own arrays, an over-full
// hand is scaled to 1, and a missing chart copies as nothing.
{
  const source = { call: new Array(169).fill(0), raise: new Array(169).fill(0), jam: new Array(169).fill(0), raise_size: 'min' };
  source.raise[168] = 0.9; source.call[168] = 0.1;          // AA raise 90 / call 10
  source.call[5] = 0.6;                                     // a hand that calls 60, folds 40
  source.raise[7] = 0.8; source.call[7] = 0.8;              // over-full
  const clip = copyChart(source);
  assert.deepEqual(Object.keys(clip), ['call', 'raise', 'jam'], 'only the hands travel, never the raise size');
  assert.equal(clip.raise.length, 169);
  assert.equal(clip.raise[168], 0.9);
  assert.equal(clip.call[168], 0.1);
  assert.ok(Math.abs(clip.raise[7] - 0.5) < 1e-9 && Math.abs(clip.call[7] - 0.5) < 1e-9);
  source.raise[168] = 0;
  assert.equal(clip.raise[168], 0.9, 'later edits to the source leave the copy alone');
  // pasting gives fresh arrays each time, the same shares
  const pasted = pasteChart(clip);
  assert.deepEqual(pasted, clip);
  assert.notEqual(pasted.call, clip.call);
  // where checking is free nothing folds: the folding share checks
  const free = pasteChart(clip, true);
  assert.ok(Math.abs(free.call[5] - 1) < 1e-9);
  assert.ok(Math.abs(free.call[168] - 0.1) < 1e-9 && free.raise[168] === 0.9);
  assert.equal(free.call[0], 1, 'a folded hand checks');
  assert.equal(copyChart(null), null);
  assert.equal(pasteChart(null), null);
}

// The mouse wheel on a hand. With a brush of two actions the wheel trades
// those two: up gives the hand more of the bigger one.
{
  const mixed = setShare(setShare(pureBrush('fold'), 'call', 10), 'raise', 90);
  assert.deepEqual(wheelActions(mixed), { main: 'raise', other: 'call' });
  assert.deepEqual(nudgeHand({ call: 0.8, raise: 0.2, jam: 0 }, mixed, 1), { call: 0.7, raise: 0.3, jam: 0 });
  assert.deepEqual(nudgeHand({ call: 0.1, raise: 0.9, jam: 0 }, mixed, -1), { call: 0.2, raise: 0.8, jam: 0 });
  // a pure raise goes to raise or call, never to fold, with a raise-and-call brush
  assert.deepEqual(nudgeHand({ call: 0, raise: 1, jam: 0 }, mixed, -1), { call: 0.1, raise: 0.9, jam: 0 });
  // up and down undo each other
  let hand = { call: 0.3, raise: 0.5, jam: 0 };
  hand = nudgeHand(nudgeHand(hand, mixed, 1), mixed, -1);
  assert.deepEqual(hand, { call: 0.3, raise: 0.5, jam: 0 });
  // at the end nothing changes
  assert.deepEqual(nudgeHand({ call: 0, raise: 1, jam: 0 }, mixed, 1), { call: 0, raise: 1, jam: 0 });
  assert.deepEqual(nudgeHand({ call: 1, raise: 0, jam: 0 }, mixed, -1), { call: 1, raise: 0, jam: 0 });
  // the other action has nothing left: folding gives first
  assert.deepEqual(nudgeHand({ call: 0, raise: 0.2, jam: 0 }, mixed, 1), { call: 0, raise: 0.3, jam: 0 });
  // an odd share lands on a whole step
  assert.deepEqual(nudgeHand({ call: 0, raise: 0.37, jam: 0 }, pureBrush('raise'), 1), { call: 0, raise: 0.4, jam: 0 });
  assert.deepEqual(nudgeHand({ call: 0, raise: 0.37, jam: 0 }, pureBrush('raise'), -1), { call: 0, raise: 0.3, jam: 0 });
  // an over-full hand is read as the engine reads it
  assert.deepEqual(nudgeHand({ call: 0.8, raise: 0.8, jam: 0 }, mixed, 1), { call: 0.4, raise: 0.6, jam: 0 });
}
// A brush that does one thing trades with whatever else the hand does most.
{
  const raise = pureBrush('raise');
  assert.deepEqual(wheelActions(raise, false, { call: 0.5, raise: 0.5, jam: 0 }), { main: 'raise', other: 'call' });
  assert.deepEqual(wheelActions(raise, false, { call: 0, raise: 0.6, jam: 0 }), { main: 'raise', other: 'fold' });
  assert.deepEqual(wheelActions(raise, false, { call: 0, raise: 1, jam: 0 }), { main: 'raise', other: 'fold' });
  assert.deepEqual(nudgeHand({ call: 1, raise: 0, jam: 0 }, raise, 1), { call: 0.9, raise: 0.1, jam: 0 });
  assert.deepEqual(nudgeHand({ call: 0.5, raise: 0.5, jam: 0 }, raise, -1), { call: 0.6, raise: 0.4, jam: 0 });
  assert.deepEqual(nudgeHand({ call: 0, raise: 0, jam: 0 }, raise, 1), { call: 0, raise: 0.1, jam: 0 });
  assert.deepEqual(nudgeHand({ call: 0, raise: 0.6, jam: 0 }, raise, -1), { call: 0, raise: 0.5, jam: 0 });
  // the fold brush: up folds more, taken from what the hand does most
  assert.deepEqual(nudgeHand({ call: 0.3, raise: 0.7, jam: 0 }, pureBrush('fold'), 1), { call: 0.3, raise: 0.6, jam: 0 });
  assert.deepEqual(nudgeHand({ call: 0.3, raise: 0.6, jam: 0 }, pureBrush('fold'), -1), { call: 0.3, raise: 0.7, jam: 0 });
  // all-in works like any other action
  assert.deepEqual(nudgeHand({ call: 0, raise: 1, jam: 0 }, pureBrush('jam'), 1), { call: 0, raise: 0.9, jam: 0.1 });
}
// Where checking is free nothing folds: the wheel trades with checking.
{
  const raise = pureBrush('raise');
  assert.deepEqual(wheelActions(raise, true), { main: 'raise', other: 'call' });
  assert.deepEqual(nudgeHand({ call: 1, raise: 0, jam: 0 }, raise, 1, true), { call: 0.9, raise: 0.1, jam: 0 });
  assert.deepEqual(nudgeHand({ call: 0.9, raise: 0.1, jam: 0 }, raise, -1, true), { call: 1, raise: 0, jam: 0 });
  // a stored fold share checks there
  assert.deepEqual(nudgeHand({ call: 0.2, raise: 0.3, jam: 0 }, raise, 1, true), { call: 0.6, raise: 0.4, jam: 0 });
}
// The row of recent mixes: only brushes that mix, each once, a mix already
// in the row keeps its place, the oldest drops out.
{
  const a = setShare(pureBrush('call'), 'raise', 90);       // call 10 / raise 90
  const b = setShare(pureBrush('fold'), 'raise', 40);       // raise 40 / fold 60
  assert.equal(isMixedBrush(a), true);
  assert.equal(isMixedBrush(b), true, 'a share of folding is a mix too');
  assert.equal(isMixedBrush(pureBrush('raise')), false);
  assert.equal(isMixedBrush(pureBrush('fold')), false);
  let row = rememberMix([], a);
  assert.deepEqual(row, [{ call: 10, raise: 90, jam: 0 }]);
  row = rememberMix(row, pureBrush('raise'));
  assert.equal(row.length, 1, 'a click on a name is not a recent mix');
  row = rememberMix(row, b);
  assert.deepEqual(row, [{ call: 0, raise: 40, jam: 0 }, { call: 10, raise: 90, jam: 0 }]);
  assert.deepEqual(rememberMix(row, a), row, 'painting a mix in the row again does not move it');
  for (let k = 1; k <= 9; k++) row = rememberMix(row, setShare(pureBrush('call'), 'jam', k));
  assert.equal(row.length, 8);
  assert.deepEqual(row[0], { call: 91, raise: 0, jam: 9 });
  // what was stored by an older page or by hand is cleaned up
  assert.deepEqual(rememberMix([null, { call: 100, raise: 0, jam: 0 }, { call: 30, raise: 70, jam: 0 }], null), [{ call: 30, raise: 70, jam: 0 }]);
  assert.deepEqual(rememberMix('nonsense', null), []);
  const back = mixBrush({ call: 10, raise: 90, jam: 0 });
  assert.deepEqual([back.call, back.raise, back.jam], [10, 90, 0]);
}

// A painted hand does the same against every size of raise: it is listed for
// the engine, once, where the answer moves with the size.
{
  const response = { usual_prices: { reraise: 0.315, raise: 0.38 } };
  holdHands(response, 'reraise', [20]);
  holdHands(response, 'reraise', [3, 20]);
  assert.deepEqual(response.painted_hands, { reraise: [3, 20] });
  const before = response.painted_hands.reraise;
  holdHands(response, 'raise', new Array(169).fill(0).keys()); // a pasted chart
  assert.equal(response.painted_hands.raise.length, 169);
  // undo: back to what it was, and nothing is left of the last one
  holdHands(response, 'reraise', [100]);
  setHeldHands(response, 'reraise', before);
  assert.deepEqual(response.painted_hands.reraise, [3, 20]);
  setHeldHands(response, 'raise', undefined);
  setHeldHands(response, 'reraise', undefined);
  assert.equal('painted_hands' in response, false);
  // an answer that is the same for every size needs no list, nor does an old model
  holdHands(response, 'squeeze', [5]);
  holdHands(response, null, [5]);
  holdHands(null, 'raise', [5]);
  assert.equal('painted_hands' in response, false);
}

// The editor is wired to the brush: a tile per action, a number box for each
// share, one undo step per stroke, and right-click to pick a hand up.
const lab = readFileSync(new URL('../web/js/preflop_lab.js', import.meta.url), 'utf8');
for (const action of BRUSH_ACTIONS) assert.match(lab, new RegExp(`id="pfe-mix-${action}"`));
for (const action of ['fold', ...BRUSH_ACTIONS]) assert.match(lab, new RegExp(`data-part="${action}"><button type="button" data-a="${action}"`));
assert.match(lab, /brushParts\(S\.brush, editorFreeCheck\(\)\)/);
assert.match(lab, /if \(before && strokeStart\) rememberPaint\(pm, key, before\)/);
assert.match(lab, /addEventListener\('contextmenu'/);
assert.doesNotMatch(lab, /paintWeight|paintAction/);
// the wheel changes a hand only where painting can, leaves a chart the solver
// plays alone, and lets a scroll in progress go on scrolling
assert.match(lab, /addEventListener\('wheel'/);
assert.match(lab, /if \(!canPaint\(\) \|\| !bucketPol\(\)\) return;/);
assert.match(lab, /if \(t - lastScrollWheel < 400\)/);
assert.match(lab, /id="pfe-recent"/);
// copy and paste: two buttons, one undo step for a paste, no paste into a read-only grid
assert.match(lab, /id="pfe-chart-copy"/);
assert.match(lab, /id="pfe-chart-paste"/);
assert.match(lab, /pasteChart\(chartClip\.chart, editorFreeCheck\(\)\)/);
assert.match(lab, /if \(!chartClip \|\| !canPaint\(\)\) return;/);
assert.match(lab, /holdHands\(pm\?\.profile\.response, raiseAnswer\(\), \[idx\]\)/);
assert.match(lab, /setHeldHands\(m\?\.profile\?\.response, raiseAnswer\(\), snap\.held\)/);
// (the chart against a 4-bet is a range of its own, not the one against a 3-bet)
assert.match(lab, /raiseAnswer = \(\) => S\.editBucket === 4 \? \(editorVs4bet\(\) \? 'vs_4bet'/);

console.log('preflop brush tests passed');
