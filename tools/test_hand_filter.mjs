// The filters of the My Hands list: node tools/test_hand_filter.mjs
import assert from 'node:assert/strict';
import {
  emptyFilter, keeps, spotOf, cardsOf, isOn, anyOn, toggle, toggleShape, SHAPES, gridClass, cardsText, kindText,
  seatsOf, daysOf, dayBefore, pickCounts, LOSSES, PARTS, POTS, FLOPS,
} from '../web/js/hand_filter.js';
import { NOISE_BB } from '../web/js/hand_check.js';

// six seats in the order they act before the flop; the user is `hero`
const POS = ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'];
const hand = (hero, cards, pre, { board = [], date = '2026-12-06 20:15:09', id = 'h' } = {}) => ({
  id, date, bb: 1, n: 6, hero, cards, ante: 0, posts: [0, 0, 0, 0, 0.5, 1],
  seats: POS.map(pos => ({ pos, stack: 100 })),
  pre: pre.map(([p, a, to]) => ({ p, a, ...(to == null ? {} : { to }) })),
  flop: [], turn: [], river: [], board,
});
const F = ['Qh', '8s', '4d'];

// --- the kind of spot ---
// the user opens the button, the big blind calls: single-raised, the last raise is theirs, two see the flop
let h = hand(3, ['As', 'Kd'], [[0, 'fold'], [1, 'fold'], [2, 'fold'], [3, 'raise', 2.5], [4, 'fold'], [5, 'call', 2.5]], { board: F });
assert.deepEqual(spotOf(h), { pot: 'raised', part: 'raiser', flop: 'two' });
// the user calls an open in the big blind, and so does the small blind: three on the flop
h = hand(5, ['7h', '7c'], [[0, 'fold'], [1, 'fold'], [2, 'raise', 2.5], [3, 'fold'], [4, 'call', 2.5], [5, 'call', 2.5]], { board: F });
assert.deepEqual(spotOf(h), { pot: 'raised', part: 'caller', flop: 'multi' });
// the user opens, is 3-bet and calls: a 3-bet pot they called in
h = hand(2, ['Ah', 'Qh'], [[0, 'fold'], [1, 'fold'], [2, 'raise', 2.5], [3, 'raise', 8], [4, 'fold'], [5, 'fold'], [2, 'call', 8]], { board: F });
assert.deepEqual(spotOf(h), { pot: '3bet', part: 'caller', flop: 'two' });
// the user opens, is 3-bet and folds: no flop for them, whatever the board
h = hand(2, ['Kh', 'Jd'], [[0, 'fold'], [1, 'fold'], [2, 'raise', 2.5], [3, 'raise', 8], [4, 'fold'], [5, 'fold'], [2, 'fold']]);
assert.deepEqual(spotOf(h), { pot: '3bet', part: 'folded', flop: 'none' });
// a 5-bet pot counts with the 4-bets; the user made the last raise and everyone folded
h = hand(3, ['Ac', 'Ad'], [[0, 'raise', 2.5], [1, 'fold'], [2, 'fold'], [3, 'raise', 8], [4, 'fold'], [5, 'fold'], [0, 'raise', 20], [3, 'raise', 100], [0, 'fold']]);
assert.deepEqual(spotOf(h), { pot: '4bet', part: 'raiser', flop: 'none' });
// a limped pot the big blind checks
h = hand(5, ['9s', '4d'], [[0, 'fold'], [1, 'fold'], [2, 'fold'], [3, 'call', 1], [4, 'call', 1], [5, 'check']], { board: F });
assert.deepEqual(spotOf(h), { pot: 'unraised', part: 'caller', flop: 'multi' });
// everyone folds to the big blind: the user never acted
h = hand(5, ['9s', '4d'], [[0, 'fold'], [1, 'fold'], [2, 'fold'], [3, 'fold'], [4, 'fold']]);
assert.deepEqual(spotOf(h), { pot: 'unraised', part: 'none', flop: 'none' });
// others see a flop the user folded before
h = hand(0, ['9s', '4d'], [[0, 'fold'], [1, 'fold'], [2, 'raise', 2.5], [3, 'fold'], [4, 'fold'], [5, 'call', 2.5]], { board: F });
assert.equal(spotOf(h).flop, 'none');
assert.equal(spotOf(h), spotOf(h), 'worked out once per hand');

// --- hole cards ---
assert.equal(cardsOf(hand(0, ['Kd', 'As'], [])), 'AKo');
assert.equal(cardsOf(hand(0, ['7h', '7c'], [])), '77');
assert.equal(cardsOf(hand(0, ['9h', 'Th'], [])), 'T9s');
assert.equal(cardsOf(hand(0, [], [])), '');
assert.equal(gridClass(0, 0), 'AA');
assert.equal(gridClass(0, 1), 'AKs', 'suited above the diagonal');
assert.equal(gridClass(1, 0), 'AKo');
assert.equal(gridClass(12, 12), '22');
assert.equal(SHAPES.pairs[1].length, 13);
assert.equal(SHAPES.suited[1].length, 78);
assert.equal(SHAPES.offsuit[1].length, 78);
assert.equal(SHAPES.aces[1].length, 12);
assert.equal(SHAPES.connectors[1].length, 12);
assert.deepEqual(SHAPES.connectors[1].slice(0, 2), ['AKs', 'KQs']);
assert.equal(SHAPES.broadway[1].length, 25, 'five pairs, ten suited, ten offsuit');

// --- the filter ---
// a seat the line does not name folds first
const full = pre => [...[0, 1, 2, 3, 4, 5].filter(p => !pre.some(s => s[0] === p)).map(p => [p, 'fold']), ...pre];
const row = (hnd, lost = 0, street = null, n = 0) => ({ n, hand: { ...hnd, pre: full(hnd.pre.map(s => [s.p, s.a, s.to])).map(([p, a, to]) => ({ p, a, to })) }, lost, worst: street == null ? null : { street }, any: true });
const rows = [
  row(hand(3, ['As', 'Kd'], [[3, 'raise', 2.5], [5, 'call', 2.5]], { board: F, date: '2026-03-03 10:00:00' }), 0, null, 0),
  row(hand(5, ['7h', '7c'], [[2, 'raise', 2.5], [5, 'call', 2.5]], { board: F, date: '2026-12-01 21:00:00' }), 0.4, 'pre', 1),
  row(hand(2, ['Ah', 'Qh'], [[2, 'raise', 2.5], [3, 'raise', 8], [2, 'call', 8]], { board: F, date: '2026-12-09 23:59:59' }), 6.2, 1, 2),
  row(hand(4, ['9s', '4d'], [[3, 'raise', 2.5], [4, 'fold']], { date: '2026-12-10 00:00:01' }), 0, null, 3),
  row(hand(0, ['Kh', 'Kc'], [[0, 'raise', 2.5], [5, 'call', 2.5]], { board: F, date: '' }), 12, 2, 4),
];
const pick = f => rows.filter(r => keeps(f, r)).map(r => r.n);
let f = emptyFilter();
assert.equal(anyOn(f), false);
assert.deepEqual(pick(f), [0, 1, 2, 3, 4], 'an empty filter keeps every hand');

f.from = '2026-12-01';
assert.deepEqual(pick(f), [1, 2, 3], 'a hand without a date is out once a day is asked for');
f.to = '2026-12-09';
assert.deepEqual(pick(f), [1, 2], 'both days are in');
assert.ok(isOn(f, 'date') && anyOn(f));
f = emptyFilter(); f.to = '2026-03-03';
assert.deepEqual(pick(f), [0]);

f = emptyFilter(); toggle(f, 'seats', 'BTN'); toggle(f, 'seats', 'SB');
assert.deepEqual(pick(f), [0, 3], 'picks of one kind are alternatives');
toggle(f, 'pots', 'raised');
assert.deepEqual(pick(f), [0, 3], 'kinds narrow each other');
toggle(f, 'parts', 'folded');
assert.deepEqual(pick(f), [3]);
toggle(f, 'parts', 'folded'); toggle(f, 'flops', 'two');
assert.deepEqual(pick(f), [0]);
toggle(f, 'seats', 'BTN');
assert.deepEqual(pick(f), []);
toggle(f, 'nonsense', 'x');

f = emptyFilter(); toggle(f, 'pots', '3bet');
assert.deepEqual(pick(f), [2]);
f = emptyFilter(); toggle(f, 'streets', 'pre'); toggle(f, 'streets', '2');
assert.deepEqual(pick(f), [1, 4], 'the worst decision: a hand without a mistake has none');
f = emptyFilter(); f.lost = NOISE_BB;
assert.deepEqual(pick(f), [1, 2, 4]);
f.lost = 5;
assert.deepEqual(pick(f), [2, 4]);
f.lost = 12;
assert.deepEqual(pick(f), [4], 'at least');

f = emptyFilter(); toggle(f, 'cards', 'AQs'); toggle(f, 'cards', '77');
assert.deepEqual(pick(f), [1, 2]);
f = emptyFilter(); toggleShape(f, 'pairs');
assert.deepEqual(pick(f), [1, 4]);
assert.equal(cardsText(f.cards), 'pairs');
toggleShape(f, 'suited');
assert.deepEqual(pick(f), [1, 2, 4]);
assert.equal(cardsText(f.cards), 'pairs and suited');
toggleShape(f, 'pairs');
assert.equal(cardsText(f.cards), 'suited', 'a group that is in goes out whole');
toggle(f, 'cards', 'AKs');
assert.equal(cardsText(f.cards), '77 of 169');
f = emptyFilter(); toggle(f, 'cards', 'AKs'); toggle(f, 'cards', 'KK'); toggle(f, 'cards', 'AA');
assert.equal(cardsText(f.cards), 'AA, AKs, KK', 'in the order of the grid');
assert.equal(cardsText(new Set()), 'all');

// --- the words on the buttons ---
f = emptyFilter();
for (const k of ['date', 'spot', 'seats', 'streets', 'cards', 'lost']) assert.equal(kindText(f, k), 'all');
f.from = '2026-12-01'; f.to = '2026-12-09';
assert.equal(kindText(f, 'date', (a, b) => `${a}>${b}`), '2026-12-01>2026-12-09');
f.to = '';
assert.equal(kindText(f, 'date', a => a), 'from 2026-12-01');
toggle(f, 'pots', '3bet');
assert.equal(kindText(f, 'spot'), '3-bet pot');
toggle(f, 'pots', '3bet'); toggle(f, 'flops', 'two');
assert.equal(kindText(f, 'spot'), 'two players on the flop');
toggle(f, 'parts', 'raiser');
assert.equal(kindText(f, 'spot'), '2 picked');
toggle(f, 'seats', 'BB'); toggle(f, 'seats', 'CO');
assert.equal(kindText(f, 'seats'), 'CO, BB', 'in table order');
toggle(f, 'streets', '1'); toggle(f, 'streets', 'pre');
assert.equal(kindText(f, 'streets'), 'preflop, turn');
f.lost = 5;
assert.equal(kindText(f, 'lost'), '5 bb or more');
f.lost = 2.5;
assert.equal(kindText(f, 'lost'), '2.5 bb or more');
assert.equal(LOSSES[1][0], NOISE_BB);
assert.ok(PARTS.length === 3 && POTS.length === 4 && FLOPS.length === 3);

// --- what a session holds ---
assert.deepEqual(seatsOf(rows), ['UTG', 'CO', 'BTN', 'SB', 'BB']);
assert.deepEqual(daysOf(rows), { first: '2026-03-03', last: '2026-12-10' });
assert.deepEqual(daysOf([]), { first: '', last: '' });
assert.equal(dayBefore('2026-12-10', 6), '2026-12-04');
assert.equal(dayBefore('2026-03-01', 1), '2026-02-28');
assert.equal(dayBefore('2027-01-01', 1), '2026-12-31');
assert.equal(dayBefore('', 3), '');
const n = pickCounts(rows);
assert.deepEqual(n.pots, { raised: 4, '3bet': 1 });
assert.deepEqual(n.parts, { raiser: 2, caller: 2, folded: 1 });
assert.deepEqual(n.flops, { two: 4, none: 1 });
assert.equal(n.seats.BTN, 1);
assert.deepEqual(n.streets, { pre: 1, 1: 1, 2: 1 });
assert.equal(n.cards.KK, 1);

console.log('hand filter: ok');
