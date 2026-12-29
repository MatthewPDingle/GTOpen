// The opponents of My Hands: node tools/test_hand_pool.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { NUMBERS, USUAL, LEAN, SIZES, countHand, emptyCounts, foldsOf, leaned, median, modelOf, poolOf } from '../web/js/hand_pool.js';
import { USUAL_BET } from '../web/js/postflop_context.js';
import { readHistory } from '../web/js/hand_history.js';

// six seats in the order they act before the flop; the user is `hero`
const POS = ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'];
const steps = list => (list || []).map(([p, a, to]) => ({ p, a, ...(to == null ? {} : { to }) }));
const BOARD = ['Qh', '8s', '4d', '2c', 'Ks'];
const hand = (hero, pre, { flop, turn, river, ...more } = {}) => ({
  id: 'h', bb: 1, n: 6, hero, cards: ['As', 'Kd'], ante: 0, posts: [0, 0, 0, 0, 0.5, 1], odd: null,
  seats: POS.map(pos => ({ pos, stack: 100 })), pre: steps(pre), flop: steps(flop), turn: steps(turn), river: steps(river),
  board: BOARD.slice(0, river ? 5 : turn ? 4 : flop ? 3 : 0), ...more,
});
const folds = (...ps) => ps.map(p => [p, 'fold']);
const them = (...hands) => poolOf(hands).them;
const is = (c, key, did, n) => assert.deepEqual(c[key], { n, did }, key);

// every number has a counter, and an average player's value unless it is only for the page
for (const x of NUMBERS) assert.ok(emptyCounts()[x.key] && x.name && x.tip, x.key);
assert.deepEqual(Object.keys(USUAL).filter(k => !NUMBERS.some(x => x.key === k)), []);

// --- before the flop ---
// CO raises, the button 3-bets, the user (BB) folds, CO folds
let c = them(hand(5, [...folds(0, 1), [2, 'raise', 2.5], [3, 'raise', 8], ...folds(4, 5), [2, 'fold']]));
assert.equal(c.hands, 1);
assert.equal(c.seats, 5);
is(c, 'vpip', 2, 5);
is(c, 'pfr', 2, 5);
is(c, 'open', 1, 3);          // UTG and HJ fold first in, CO raises
is(c, 'limp', 0, 3);
is(c, 'threebet', 1, 1);      // the button; the small blind faces two raises, which is neither
is(c, 'foldOpen', 0, 1);
is(c, 'foldThree', 1, 1);
is(c, 'fourbet', 0, 1);
// the user's own part of the same hand
const mine = poolOf([hand(3, [...folds(0, 1), [2, 'raise', 2.5], [3, 'raise', 8], ...folds(4, 5), [2, 'fold']])]).you;
assert.equal(mine.seats, 1);
is(mine, 'threebet', 1, 1);
is(mine, 'open', 0, 0);

// limpers: UTG limps, HJ limps behind, CO raises over them, UTG folds, HJ calls
c = them(hand(3, [[0, 'call', 1], [1, 'call', 1], [2, 'raise', 5], ...folds(3, 4, 5), [0, 'fold'], [1, 'call', 5]]));
is(c, 'limp', 1, 1);
is(c, 'behind', 1, 2);
is(c, 'iso', 1, 2);
is(c, 'foldLimped', 1, 2);
is(c, 'foldOpen', 2, 2);      // the blinds: a raise, no call after it, nothing in but a blind
is(c, 'foldBig', 2, 2);
is(c, 'foldSmall', 0, 0);
is(c, 'vpip', 3, 5);
is(c, 'pfr', 1, 5);
// a free look in the big blind is no choice to put money in, a walk none at all
c = them(hand(0, [[0, 'call', 1], ...folds(1, 2, 3), [4, 'call', 1], [5, 'check']]));
is(c, 'vpip', 1, 5);
is(c, 'iso', 0, 4);           // HJ, CO, BTN and the small blind, not the big blind
is(c, 'behind', 1, 4);
c = them(hand(4, folds(0, 1, 2, 3, 4)));
is(c, 'vpip', 0, 4);
// a raise and a call: the big blind squeezes, the small blind folds; the opener then faces a 3-bet,
// the caller is no raiser and is not counted there
c = them(hand(0, [[0, 'fold'], [1, 'raise', 2.5], [2, 'call', 2.5], [3, 'fold'], [4, 'fold'], [5, 'raise', 12], [1, 'call', 12], [2, 'fold']]));
is(c, 'squeeze', 1, 3);
is(c, 'foldSqueeze', 2, 3);
is(c, 'foldThree', 0, 1);
is(c, 'threebet', 0, 1);      // CO called the open
// CO opens, the button 3-bets, CO 4-bets, the button folds: a 4-bet the button could still play
// against. One of a quarter of the stack or more, or with less than 80 bb in play, is not counted,
// nor is what anybody but the 3-bettor does
const four = (to, more) => them(hand(0, [...folds(0, 1), [2, 'raise', 2.5], [3, 'raise', 8], [4, 'fold'], [5, 'fold'], [2, 'raise', to], [3, 'fold']], more));
is(four(20), 'foldFour', 1, 1);
is(four(20), 'foldThree', 0, 1);
is(four(25), 'foldFour', 0, 0);
is(four(18, { seats: POS.map((pos, i) => ({ pos, stack: i === 2 ? 79 : 100 })) }), 'foldFour', 0, 0);
c = them(hand(0, [...folds(0, 1), [2, 'raise', 2.5], [3, 'raise', 8], [4, 'fold'], [5, 'raise', 20], [2, 'fold'], [3, 'call', 20]]));
is(c, 'foldFour', 0, 1);      // the button calls the big blind's cold 4-bet

// --- after it: CO raised, the big blind called ---
const call = [...folds(0, 1), [2, 'raise', 2.5], ...folds(3, 4), [5, 'call', 2.5]];
// CO bets 5.5 bb of pot with 2.2 (40%), is called, checks the turn back, and folds to a pot-size river bet
const line = {
  flop: [[5, 'check'], [2, 'bet', 2.2], [5, 'call', 2.2]],
  turn: [[5, 'check'], [2, 'check']],
  river: [[5, 'bet', 9.9], [2, 'fold']],
};
c = them(hand(0, call, line));
is(c, 'cbet0', 1, 1);
is(c, 'cbet1', 0, 1);
is(c, 'cbet2', 0, 0);
is(c, 'fold0', 0, 1);
is(c, 'fold2', 1, 1);
is(c, 'raiseBet', 0, 2);
is(c, 'lead', 0, 2);          // the big blind checks to the raiser on the flop and the turn
is(c, 'stab', 1, 1);          // the turn was checked through: the river bet runs into nobody
is(c, 'size_small', 0, 1);
is(c, 'size_big', 1, 1);
assert.deepEqual(c.bets.map(x => +x.toFixed(3)), [0.4, 1]);
assert.deepEqual(c.faced.map(([k, x, f]) => [k, +x.toFixed(3), f]), [[0, 0.4, 0], [2, 1, 1]]);
// the user in the big blind: only the cutoff is counted
assert.equal(them(hand(5, call, line)).faced.length, 1);
// a donk bet that is raised: the raise is measured against the pot it goes into, and is no bet to
// whoever has bet himself; to the models it counts as a bet a good quarter as big
c = them(hand(0, call, { flop: [[5, 'bet', 2.75], [2, 'raise', 11], [5, 'fold']] }));
is(c, 'lead', 1, 1);
is(c, 'fold0', 0, 1);
is(c, 'foldRaise', 1, 1);
is(c, 'raiseBet', 1, 2);
is(c, 'size_half', 0, 1);     // the bet of half the pot; the raise is no first bet
assert.deepEqual(c.faced.map(([, x]) => +x.toFixed(3)), [0.5, +(11 / 8.25 * 0.27).toFixed(3)]);
// a bet for all the chips of whoever faces it: no more of it counts than they have, it counts as
// one half as big, and nobody could have raised it. CO has 12.5 bb, so 10 behind
const short = { seats: POS.map((pos, i) => ({ pos, stack: i === 2 ? 12.5 : 100 })) };
c = them(hand(0, call, { flop: [[5, 'bet', 40], [2, 'fold']], ...short }));
is(c, 'fold0', 1, 1);
is(c, 'raiseBet', 0, 0);
is(c, 'size_big', 1, 1);
assert.deepEqual(c.faced.map(([, x]) => +x.toFixed(3)), [+(10 / 5.5 * 0.5).toFixed(3)]);
// with a third player in the pot it is folded to as a bigger one, as a model in a spot for
// three does: 1.8 times on the flop, 2.5 on the turn, 2.8 on the river. Once one of the three
// has folded it is the bet it is
const three = [[0, 'fold'], [1, 'fold'], [2, 'raise', 2.5], [3, 'call', 2.5], [4, 'fold'], [5, 'call', 2.5]];
c = them(hand(0, three, { flop: [[5, 'bet', 4], [2, 'fold'], [3, 'call', 4]] }));
assert.deepEqual(c.faced.map(([, x, f]) => [+x.toFixed(3), f]), [[0.9, 1], [0.5, 0]]);
c = them(hand(0, three, {
  flop: [[5, 'check'], [2, 'check'], [3, 'check']],
  turn: [[5, 'bet', 4], [2, 'call', 4], [3, 'call', 4]],
  river: [[5, 'bet', 10], [2, 'call', 10], [3, 'fold']],
}));
assert.deepEqual(c.faced.map(([k, x, f]) => [k, +x.toFixed(3), f]), [[1, 1.25, 0], [1, 1.25, 0], [2, 1.4, 0], [2, 1.4, 1]]);
is(c, 'size_half', 1, 4);     // the rows of the table go by the bet as it was: half the pot
// the same after a bet on the flop: 7.8 behind on the turn, into a pot of 9.9
c = them(hand(0, call, { flop: [[5, 'bet', 2.2], [2, 'call', 2.2]], turn: [[5, 'bet', 30], [2, 'fold']], ...short }));
assert.deepEqual(c.faced.map(([k, x]) => [k, +x.toFixed(3)]), [[0, 0.4], [1, +(7.8 / 9.9 * 0.5).toFixed(3)]]);
// the raiser folded before the flop was over: nobody holds the lead any more
c = them(hand(0, [...folds(0), [1, 'raise', 2.5], [2, 'call', 2.5], ...folds(3, 4), [5, 'call', 2.5]], {
  flop: [[5, 'check'], [1, 'check'], [2, 'bet', 4], [5, 'call', 4], [1, 'fold']],
  turn: [[5, 'bet', 8], [2, 'call', 8]],
}));
is(c, 'stab', 1, 1);          // CO after the raiser checked
is(c, 'lead', 1, 2);          // the big blind into the raiser, then into CO's flop bet
is(c, 'cbet0', 0, 1);

// --- what is left out ---
// (a file's hand with a straddle is `odd`; a typed one says who straddled)
const all = poolOf([hand(0, call, line), hand(0, call, { odd: 'a straddle' }), hand(0, call, { straddle: { seat: 0, to: 2 } }), hand(-1, call), hand(0, [])]);
assert.equal(all.left, 4);
assert.equal(all.them.hands, 1);
// and for what, in the words the reader has for it
assert.deepEqual(all.why, { 'a straddle': 2, 'your cards are not in the hand': 1, 'no play before the flop': 1 });
// a tournament and a cash game are never counted together
const mixed = [hand(0, call), hand(0, call), hand(0, call, { tour: '77' })];
assert.deepEqual(poolOf(mixed, false).why, { 'a tournament': 1 });
assert.deepEqual(poolOf(mixed, true).why, { 'a cash game': 2 });
for (const [file, hands, left, why] of [['hands_sample', 5, 0, {}], ['hands_coinpoker', 11, 3, { 'an extra blind was posted': 1, 'a straddle': 1, 'a splash pot': 1 }]]) {
  const read = readHistory(readFileSync(new URL(`fixtures/${file}.txt`, import.meta.url), 'utf8')).hands;
  const p = poolOf(read);
  assert.deepEqual([read.length, p.left, p.them.hands], [hands, left, hands - left], file);
  assert.deepEqual(p.why, why, file);
}

// --- the model ---
assert.equal(median([]), null);
assert.equal(median([3, 1, 2]), 2);
assert.equal(median([1, 2, 3, 10]), 2.5);
// nothing counted: the average player, and every number says so
let m = modelOf(emptyCounts());
assert.equal(m.few.length, Object.keys(USUAL).length);
assert.deepEqual([m.stats.vpip, m.stats.pfr, m.stats.cont_vs_raise, m.stats.fold_to_3bet, m.stats.fold_to_4bet],
  [USUAL.vpip, USUAL.pfr, 100 - USUAL.foldOpen, USUAL.foldThree, USUAL.foldFour]);
assert.deepEqual(m.postflop.fold_to_bet, [USUAL.fold0, USUAL.fold1, USUAL.fold2]);
assert.equal('fold_to_pot' in m.postflop, false, 'as most players do');
// the folds to bets of any size come back as the fold to the usual one and the pace: a player who
// folds 60, 50 and 40% to the usual bet and minds the size more than most
const odds = p => Math.log(p / (1 - p)), back = z => 1 / (1 + Math.exp(-z));
const met = (pace, times) => [0.6, 0.5, 0.4].flatMap((p, k) => [0.33, 0.5, 0.75, 1.2].flatMap(size => {
  const f = back(odds(p) + pace * Math.log(size / USUAL_BET[k]));
  return Array.from({ length: times }, (_, i) => [k, size, i < Math.round(f * times) ? 1 : 0]);
}));
let fit = foldsOf(met(1.5, 4000));
[60, 50, 40].forEach((p, k) => assert.ok(Math.abs(fit.folds[k] - p) < 0.5, `${fit.folds}`));
assert.ok(Math.abs(fit.sense - 1.5) < 0.05, `${fit.sense}`);
// few bets move the levels a little and the pace hardly
fit = foldsOf(met(0, 5));
assert.ok(fit.sense > 0.75 && fit.sense < 1, `${fit.sense}`);
assert.ok(fit.folds[0] > USUAL.fold0 && fit.folds[0] < 60);
// a player who never folds is no accident of the fit
fit = foldsOf(met(1, 200).map(([k, size]) => [k, size, 0]));
assert.ok(fit.folds.every(f => f > 0 && f < 10) && fit.sense >= 0, JSON.stringify(fit));
// a wild table: limped pots, and all-ins of many times the pot that most of them call
for (const [times, size, share] of [[40, 33, 1 / 3], [1000, 40, 0], [10000, 0.01, 1]]) {
  fit = foldsOf(Array.from({ length: times }, (_, i) => [i % 3, size, (i + 0.5) / times < share ? 1 : 0]));
  assert.ok(fit.folds.every(f => f > 5 && f < 95) && fit.sense >= 0 && fit.sense < 2, `${times} bets of ${size}: ${JSON.stringify(fit)}`);
}
c = emptyCounts();
c.faced = met(1.5, 4000);
m = modelOf(c);
assert.ok(Math.abs(m.postflop.fold_to_pot - 75.1) < 1, `${m.postflop.fold_to_pot}`);
// a number leans on the average player's by LEAN chances, and hardly at all after thousands
c = emptyCounts();
c.vpip = { n: LEAN, did: LEAN };
assert.equal(leaned(c, 'vpip'), (100 + USUAL.vpip) / 2);
Object.assign(c, { vpip: { n: 20000, did: 9000 }, pfr: { n: 20000, did: 2000 }, foldOpen: { n: 5000, did: 2500 }, threebet: { n: 5000, did: 100 } });
m = modelOf(c);
assert.deepEqual([m.stats.vpip, m.stats.pfr, m.stats.threebet, m.stats.cont_vs_raise], [45, 10, 2.1, 49.8]);
assert.equal(m.stats.flatten, 0.55, 'loose and passive: plays his cards');
assert.ok(!m.few.includes('vpip') && m.few.includes('fourbet'));
// what the engine refuses: raising more hands than go on, raising more than playing
Object.assign(c, { threebet: { n: 5000, did: 4000 }, pfr: { n: 20000, did: 15000 } });
m = modelOf(c);
assert.ok(m.stats.cont_vs_raise >= m.stats.threebet && m.stats.cont_vs_raise_bands.every(([, x]) => x >= m.stats.threebet));
assert.ok(m.stats.pfr <= m.stats.vpip);
assert.ok(SIZES.at(-1).to === Infinity);
console.log('Opponents: the numbers of the other players and the model made of them passed.');
