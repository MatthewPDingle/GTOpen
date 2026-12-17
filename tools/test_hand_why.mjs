// My Hands, WHY for one of the user's decisions (web/js/hand_why.js): the
// rows and words made from what the hands worker keeps on a decision.
import assert from 'node:assert/strict';
import { PARTS, decisionWhy, whyNote, lacksWhy } from '../web/js/hand_why.js';

const CHECK_BET = [{ kind: 'check', label: 'Check', amount: 0 }, { kind: 'bet', label: 'Bet 26.40 (100%)', amount: 26.4 }];
// queens on 9s 5d 4d Ac after betting the flop: a real split from a test
// solve (the kinds of hand are why.js GROUPS indexes: 5 sets, 9 top pair,
// 10 second pair, 13 underpairs, 15 flush draws, 16 open-enders)
const parts = [0.879, 2.916, 0.048, 0, -0.282, -3.478, -0.635, -1.772];
const who = [
  [[10, 0.866], [13, 0.013]], [[13, 1.993], [15, 0.282], [17, 0.392]], [[13, 0.048]], [],
  [[13, -0.282]], [[5, -1.18], [7, -0.417], [9, -1.881]], [[15, -0.248], [16, -0.265]], [[5, -0.665], [7, -0.383], [10, -0.299]],
];
const turn = (chosen, why = { base: 0, target: 1, river: false, gain: -2.325, parts, who }) => ({
  street: 1, board: ['9s', '5d', '4d', 'Ac'], pot: 26.4, actions: CHECK_BET, freqs: [0.8, 0.2], mine: [1, 0], chosen, evs: [11.83, 9.51], why,
});
assert.equal(PARTS.length, 8);

// ----- the user's own bet, a mistake -----
{
  const w = decisionWhy(turn(1), ['Qh', 'Qd']);
  assert.equal(w.mine, true);
  assert.equal(w.head, 'your bet compared with a check');
  assert.ok(Math.abs(w.net - parts.reduce((a, b) => a + b, 0)) < 1e-9);
  assert.ok(Math.abs(w.gains - (0.879 + 2.916 + 0.048)) < 1e-9);
  // gains first, then costs, each biggest first; the small bluff part is left out
  assert.deepEqual(w.rows.map(r => r.part), ['denial', 'value', 'pays', 'raised', 'bloat', 'lost']);
  assert.deepEqual(w.rows.map(r => r.label), ['Equity denial', 'Value', 'Pays off', 'Gets raised', 'Bigger pot', 'Loses action']);
  assert.equal(w.rows[2].text, 'called by better: top pair and sets');
  assert.equal(w.rows[1].text, 'called by second pair');
  // the biggest part fills the bar
  assert.equal(w.rows.find(r => r.part === 'pays').width, 1);
  assert.equal(w.foot, 'The costs are bigger than the gains: checking earns this hand more.');
  // a bet that loses is not called a value bet
  assert.equal(w.type, '');
}

// ----- the bet the user did not make -----
{
  const good = [6.33, 0.3, 0, 0, -3.03, -1.86, -0.35, -0.82];
  const w = decisionWhy(turn(0, { base: 0, target: 1, river: false, gain: 0.57, parts: good, who: good.map((x, k) => (x ? [[k === 0 ? 9 : 5, x]] : [])) }), ['Qh', 'Qd']);
  assert.equal(w.mine, false);
  assert.equal(w.head, 'Bet 26.40 (100%) compared with your check');
  assert.equal(w.type, 'Value bet');
  assert.equal(w.foot, 'The gains are bigger than the costs: betting earns this hand more.');
}

// ----- a raise compared with a call, and a close one -----
{
  const acts = [{ kind: 'fold', label: 'Fold' }, { kind: 'call', label: 'Call' }, { kind: 'raise', label: 'Raise 30.00' }];
  const close = [1.0, 0, 0, 0, -0.98, 0, 0, 0];
  const d = { street: 2, board: ['9s', '5d', '4d', 'Ac', '2h'], actions: acts, chosen: 2, why: { base: 1, target: 2, river: true, gain: 0.02, parts: close, who: close.map(x => (x ? [[9, x]] : [])) } };
  const w = decisionWhy(d, ['9h', '9d']);
  assert.equal(w.head, 'your raise compared with a call');
  assert.equal(w.same, true);
  assert.equal(w.foot, 'Raising and calling earn this hand about the same here.');
  assert.equal(w.rows[1].text, 'folds out top pair, which pay more after a call');
}

// ----- nothing to show -----
assert.equal(decisionWhy(turn(1, { none: 'range' }), ['Qh', 'Qd']), null);
assert.equal(decisionWhy({ ...turn(1), why: undefined }, ['Qh', 'Qd']), null);
assert.equal(decisionWhy(null, ['Qh', 'Qd']), null);
assert.match(whyNote(turn(1, { none: 'range' })), /bets its whole range here/);
assert.equal(whyNote(turn(0, { none: 'quiet' })), '');
assert.equal(whyNote(turn(1)), '');
// a hand checked before WHY was kept: the button gets it, when the server can
const old = { ...turn(1), why: undefined };
assert.equal(lacksWhy(old), true);
assert.match(whyNote(old, true), /Press WHY under the hand/);
assert.equal(whyNote(old, false), '');
assert.equal(lacksWhy(turn(1)), false);
assert.equal(lacksWhy({ ...old, street: 'pre' }), false);
// a fold, and a spot with nothing to bet, never had one
const FCR = [{ kind: 'fold' }, { kind: 'call' }, { kind: 'raise' }];
assert.equal(lacksWhy({ street: 2, actions: FCR, chosen: 0 }), false);
assert.equal(lacksWhy({ street: 2, actions: FCR, chosen: 1 }), true);
assert.equal(lacksWhy({ street: 2, actions: [{ kind: 'fold' }, { kind: 'call' }], chosen: 1 }), false);

console.log('hand_why: ok');
