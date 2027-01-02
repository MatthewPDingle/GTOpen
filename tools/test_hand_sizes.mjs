// My Hands, SIZES on the river (web/js/hand_sizes.js): what the block shows,
// made from what the hands worker keeps on a decision (river_sizes.rs).
import assert from 'node:assert/strict';
import { sizesOf, sizeWords, lacksSizes, sizesLevel, placeOf, KIND_ROWS, SIZES_LEVEL, THREE_SIZES_LEVEL } from '../web/js/hand_sizes.js';
import { MADE_ORDER, DRAW_ORDER } from '../web/js/classify.js';
import { whoCell } from '../web/js/hand_who.js';
import { SAME_HAND } from '../web/js/why.js';
import { NEEDS_SERVER_LEVEL } from '../web/js/version.js';

const kind = made => 8 * MADE_ORDER.indexOf(made) + DRAW_ORDER.indexOf('no_draw');
const near = (a, b, eps = 1e-9) => assert.ok(Math.abs(a - b) < eps, `${a} vs ${b}`);

/** A decision on A♥T♣6♥A♦3♦ in a pot of 20 bb: what a check is worth, and
 *  what bets of 25, 50, 75 and 100% and all-in (80 bb) are. */
const decision = ({ check = 5, evs = [6, 7, 8, 7, 6], you = 0, range = [9, 9.2, 9.5, 9.49, 9], rows = {} } = {}) => ({
  street: 2, board: ['Ah', 'Tc', '6h', 'Ad', '3d'], actions: [{ kind: 'check' }, { kind: 'bet' }],
  sizes: {
    pot: 20, stack: 80, you, check,
    rows: [5, 10, 15, 20, 80].map((to, i) => ({ to, allin: to === 80, rare: false, ev: evs[i], range: range[i], does: [500 + 100 * i, 500 - 100 * i, 0] })),
    kinds: [
      kind('no_made'), 6000, 900, 100, 950, 50, 1000, 0, 1000, 0, 1000, 0,
      kind('trips'), 1000, 0, 900, 0, 900, 0, 950, 0, 1000, 0, 1000,
      SAME_HAND, 3000, 500, 500, 600, 400, 700, 300, 800, 200, 900, 100,
    ],
    cells: [whoCell(2, 3), 6000, 0, 100, 200, 300, 200, 200, whoCell(0, 0), 4000, 1000, 0, 0, 0, 0, 0],
    own: [kind('no_made'), 6000, 0, 100, 200, 300, 200, 200, kind('boat'), 4000, 1000, 0, 0, 0, 0, 0],
    ...rows,
  },
});
const QJ = ['Qh', 'Jh'];
const head = (o, cards = QJ) => sizesOf(decision(o), cards).head;

// ----- the columns -----
{
  const m = sizesOf(decision(), QJ);
  assert.deepEqual(m.cols.map(c => c.label), ['Check', '25%', '50%', '75%', '100%', 'All-in']);
  assert.deepEqual(m.cols.map(c => c.over), [0, 1, 2, 3, 2, 1]);
  assert.deepEqual(m.cols.map(c => c.gives), [3, 2, 1, 0, 1, 2]);
  assert.deepEqual(m.cols.map(c => c.best), [false, false, false, true, false, false]);
  assert.deepEqual(m.cols.map(c => c.you), [true, false, false, false, false, false]);
  assert.deepEqual(m.sums, [['best', '75%'], ['your check', '−3.0']]);
  // the user's own size keeps its own percent
  const own = decision({ you: 2 });
  own.sizes.rows[1].to = 7.2;
  assert.equal(sizesOf(own, QJ).cols[2].label, '36%');
}

// ----- sizes this close are equally good: no false winner -----
{
  // 0.75% of a pot of 20 is 0.15 bb
  const m = sizesOf(decision({ evs: [7.9, 8, 7.86, 7.84, 6] }), QJ);
  assert.deepEqual(m.cols.map(c => c.best), [false, true, true, true, false, false]);
  assert.deepEqual(sizesOf(decision(), QJ).range.map(r => r.best), [false, false, true, true, false]);
  near(sizesOf(decision(), QJ).range[1].gives, 0.3, 1e-6);
  // a session checked with a range nobody could price keeps the rest
  assert.equal(sizesOf(decision({ range: [null, 1, 1, 1, 1] }), QJ).range, null);
}

// ----- what it comes to, in words -----
assert.equal(head(), 'bet 75%: 3.0 bb more than your check');
assert.equal(head({ evs: [6, 7.9, 8, 7.95, 6] }), 'bet 50 to 100%: 3.0 bb more than your check');
assert.equal(head({ evs: [6, 7, 7.2, 7.9, 8] }), 'bet 100% to all-in: 3.0 bb more than your check');
// best sizes that are not side by side: the biggest speaks for them
assert.equal(head({ evs: [8, 7, 8, 7, 6] }), 'bet 75%: 3.0 bb more than your check');
assert.equal(head({ check: 0, evs: [11, 11, 11.1, 11, 10.5] }), 'just bet: the size barely matters here');
assert.equal(head({ check: 9 }), 'a check is best: every size earns less');
assert.equal(head({ check: 8 }), 'a check is as good as the best bet');
assert.equal(head({ check: 8, evs: [8, 8, 8, 8, 8] }), 'a check and every size earn about the same');
assert.equal(head({ you: 1 }), 'go bigger: 75% earns 2.0 bb more than your 25%');
assert.equal(head({ you: 5 }), 'go smaller: 75% earns 2.0 bb more than your all-in');
assert.equal(head({ you: 2, evs: [8, 7, 8, 7, 6] }), '75% earns 1.0 bb more than your 50%');
assert.equal(head({ you: 3 }), 'your 75% is the best size');
assert.equal(head({ you: 3, evs: [6, 8, 8, 7, 6] }), 'your 75% is as good as any size');
assert.equal(head({ you: 3, evs: [8, 8, 8, 8, 8] }), 'the size barely matters here');
assert.equal(head({ you: 2, check: 9 }), 'a check earns 2.0 bb more than your 50%');

// ----- Practice: the answer may be another action than the one at the table -----
{
  const { sizes } = decision();
  assert.deepEqual([{ kind: 'check', amount: 0 }, { kind: 'bet', amount: 5.1 }, { kind: 'jam', amount: 80 }, { kind: 'bet', amount: 13 }].map(a => placeOf(sizes, a)), [0, 1, 5, -1]);
  assert.equal(head({ you: -1 }), 'best here: 75%');
  assert.equal(head({ you: -1, check: 9 }), 'a check is best: every size earns less');
  assert.deepEqual(sizesOf(decision({ you: -1 }), QJ).sums, [['best', '75%']]);
  assert.ok(sizesOf(decision({ you: -1 }), QJ).cols.every(c => !c.you));
}

// ----- what the other player does -----
{
  const m = sizesOf(decision(), QJ);
  assert.deepEqual(m.all[0], [0.5, 0.5, 0]);
  assert.deepEqual(m.kinds.map(k => k.name), ['No made hand', 'The same hand', 'Trips']);
  near(m.kinds[0].share, 0.6);
  near(m.kinds[2].does[0][1], 0.9);
  near(m.kinds[2].does[0][2], 0.1);   // what neither folds nor calls raises
  // more kinds than there are rows: the small ones that always call stay
  const names = ['sf', 'quads', 'boat', 'flush', 'straight', 'two_pair', 'top_pair', 'second_pair', 'third_pair', 'no_made'];
  const many = names.flatMap((n, i) => [kind(n), n === 'boat' ? 91 : 1101, ...Array.from({ length: 5 }, () => (n === 'boat' ? [0, 1000] : [1000, 0])).flat()]);
  const r = sizesOf(decision({ rows: { kinds: many } }), QJ).kinds;
  assert.equal(r.length, KIND_ROWS + 1);
  assert.ok(r.some(k => k.name === 'Full houses'), 'the only kind that calls has a row');
  assert.equal(r.at(-1).name, '2 more kinds');
  near(r.reduce((s, k) => s + k.share, 0), 1, 1e-9);
  // a kind that is hardly there and brings nothing has none
  const few = [...decision().sizes.kinds, kind('flush'), 20, ...Array(5).fill([1000, 0]).flat()];
  assert.deepEqual(sizesOf(decision({ rows: { kinds: few } }), QJ).kinds.map(k => k.name), ['No made hand', 'The same hand', 'Trips']);
}

// ----- which hands like which size -----
{
  const labels = ['Check', '25%', '50%', '75%', '100%', 'All-in'];
  assert.equal(sizeWords([1, 0, 0, 0, 0, 0], labels), 'check');
  assert.equal(sizeWords([0.85, 0, 0.15, 0, 0, 0], labels), 'check');
  assert.equal(sizeWords([0.1, 0, 0.9, 0, 0, 0], labels), 'bet 50%');
  assert.equal(sizeWords([0.5, 0, 0, 0, 0, 0.5], labels), 'check or all-in');
  assert.equal(sizeWords([0, 0.05, 0.3, 0.3, 0.3, 0.05], labels), 'bet 50 to 100%');
  assert.equal(sizeWords([0, 0, 0, 0.5, 0, 0.5], labels), 'bet 75% to all-in');
  const c = sizesOf(decision(), QJ).chart;
  assert.equal(c.cells.length, 169);
  assert.deepEqual(c.cells.filter(x => x.mix).map(x => x.label), ['AA', 'QJs']);
  assert.deepEqual(c.cells.filter(x => x.me).map(x => x.label), ['QJs']);
  assert.deepEqual(c.cells.find(x => x.label === 'AA').mix, [1, 0, 0, 0, 0, 0]);
  assert.deepEqual(c.rows.map(r => [r.name, r.words, r.me]), [['Full houses', 'check', false], ['No made hand', 'bet 50% to all-in', true]]);
}

// ----- nothing to compare -----
for (const sizes of [undefined, null, { none: 'one' }, { none: 'failed', why: 'x' }]) assert.equal(sizesOf({ ...decision(), sizes }, QJ), null);
assert.equal(sizesOf(null, QJ), null);
// a hand checked before the sizes were compared: only a river with a bet to make
assert.equal(lacksSizes({ ...decision(), sizes: undefined }), true);
assert.equal(lacksSizes({ ...decision(), sizes: null }), false);
assert.equal(lacksSizes(decision()), false);
assert.equal(lacksSizes({ ...decision(), sizes: undefined, street: 1 }), false);
assert.equal(lacksSizes({ ...decision(), sizes: undefined, actions: [{ kind: 'fold' }, { kind: 'call' }] }), false);
// on a flop that three players saw such a check kept null, and with all three still in it stays null
assert.deepEqual([2, 3].map(players => lacksSizes({ ...decision(), sizes: null, players })), [true, false]);
assert.equal(lacksSizes({ ...decision(), sizes: null, players: 2, actions: [{ kind: 'fold' }, { kind: 'call' }] }), false);
for (const sizes of [decision().sizes, { none: 'one' }]) assert.equal(lacksSizes({ ...decision(), sizes, players: 2 }), false);
assert.deepEqual([undefined, 2].map(players => sizesLevel({ ...decision(), players })), [SIZES_LEVEL, THREE_SIZES_LEVEL]);
assert.ok(NEEDS_SERVER_LEVEL >= THREE_SIZES_LEVEL);

console.log('hand sizes: ok');
