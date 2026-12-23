// My Hands, WHY for one of the user's decisions (web/js/hand_why.js): the
// rows and words made from what the hands worker keeps on a decision.
import assert from 'node:assert/strict';
import { PARTS, WHYS_SHOWN, decisionWhy, decisionWhys, whyNote, lacksWhy, oldRules, oldNote, RULES } from '../web/js/hand_why.js';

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
assert.equal(PARTS.length, 11);

// ----- the user's own bet, a mistake -----
{
  const w = decisionWhy(turn(1), ['Qh', 'Qd']);
  assert.equal(w.mine, true);
  assert.equal(w.head, 'your bet compared with a check');
  assert.ok(Math.abs(w.net - parts.reduce((a, b) => a + b, 0)) < 1e-9);
  assert.ok(Math.abs(w.gains - (0.879 + 2.916 + 0.048)) < 1e-9);
  // gains first, then costs, each biggest first; the small bluff part is left out
  // (one line left over is shown itself, not as "The rest")
  assert.deepEqual(w.rows.map(r => r.part), ['denial', 'value', 'pays', 'raised', 'bloat', 'lost']);
  assert.deepEqual(w.rows.map(r => r.label), ['Equity denial', 'Value', 'Pays off', 'Gets raised', 'Bigger pot', 'Loses action']);
  assert.equal(w.rows[2].text, 'called by better: top pair and sets');
  assert.equal(w.rows[1].text, 'called by second pair');
  // the biggest part fills the bar
  assert.equal(w.rows.find(r => r.part === 'pays').width, 1);
  assert.equal(w.foot, 'Checking is better.');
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
  assert.equal(w.foot, 'Betting is better.');
}

// ----- a raise compared with a call, and a close one -----
{
  const acts = [{ kind: 'fold', label: 'Fold' }, { kind: 'call', label: 'Call' }, { kind: 'raise', label: 'Raise 30.00' }];
  const close = [1.0, 0, 0, 0, -0.98, 0, 0, 0];
  const d = { street: 2, board: ['9s', '5d', '4d', 'Ac', '2h'], actions: acts, chosen: 2, why: { base: 1, target: 2, river: true, gain: 0.02, parts: close, who: close.map(x => (x ? [[9, x]] : [])) } };
  const w = decisionWhy(d, ['9h', '9d']);
  assert.equal(w.head, 'your raise compared with a call');
  assert.equal(w.same, true);
  assert.equal(w.foot, 'Close: raising and calling earn about the same.');
  assert.equal(w.rows[1].text, 'folds out top pair, which pays more after a call');
}

// ----- a call compared with a fold: the words of a call -----
const FCR = [{ kind: 'fold', label: 'Fold' }, { kind: 'call', label: 'Call' }, { kind: 'raise', label: 'Raise 9.00' }];
// ace high facing a turn bet (groups: 5 sets, 9 top pair, 18 ace high, 20 air)
const callParts = [0.9, 0, 0, 0.35, 0, -1.75, -0.1, 0];
const callWho = [[[20, 0.7], [18, 0.2]], [], [], [[9, 0.35]], [], [[5, -0.6], [9, -1.15]], [[20, -0.1]], []];
const raiseParts = [0.1, 0.2, 1.4, 0, -0.3, -0.9, 0, -0.2];
const facing = (chosen, evs = [0, -0.6, -0.3], freqs = [0.7, 0.2, 0.1], mine = [1, 0, 0]) => ({
  street: 1, board: ['9s', '7d', '4d', 'Tc'], actions: FCR, chosen, evs, freqs, mine, held: 1, loss: Math.max(...evs) - evs[chosen],
  why: chosen ? { base: 1, target: 2, river: false, gain: 0.3, parts: raiseParts, who: raiseParts.map(x => (x ? [[9, x]] : [])) } : { none: 'fold' },
  whys: [
    { base: 0, target: 1, river: false, closes: true, gain: -0.6, parts: callParts, who: callWho },
    { base: 0, target: 2, river: false, closes: false, gain: -0.3, parts: raiseParts, who: raiseParts.map(x => (x ? [[9, x]] : [])) },
    { base: 1, target: 2, river: false, closes: false, gain: 0.3, parts: raiseParts, who: raiseParts.map(x => (x ? [[9, x]] : [])) },
  ].filter(w => w.base === chosen || w.target === chosen),
});
{
  // the user called and the fold is best: the fold comes first and says so
  const ws = decisionWhys(facing(1), ['Ac', '2d']);
  assert.equal(ws.length, 2);
  const [fold, raise] = ws;
  assert.equal(fold.best, 'Fold');
  assert.equal(fold.mine, true);
  assert.equal(fold.other, 0);
  assert.equal(fold.head, 'Fold is best: your call compared with a fold');
  assert.deepEqual(fold.rows.map(r => r.label), ['Ahead', 'Catches up', 'Loses', 'Loses later']);
  assert.deepEqual(fold.rows.map(r => r.text), [
    'beats air and weaker ace high', 'behind top pair now, wins often enough later',
    'loses to top pair and sets', 'ahead of air now, loses to it later',
  ]);
  assert.equal(fold.foot, 'Folding is better.');
  assert.equal(fold.type, '', 'a call that loses is not called a bluff-catcher');
  assert.equal(fold.verbs.act, 'call');
  // the raise the user did not make follows, as before
  assert.equal(raise.best, undefined);
  assert.equal(raise.head, 'Raise 9.00 compared with your call');
  assert.equal(raise.rows[0].label, 'Bluff');
  // where the check kept what each kind of hand does, the last line says it
  const d = facing(1);
  d.whys[0].kinds = [[20, 1, [0, 0.4, 0]], [5, -1, [0, 0.2, 0]], [9, -1, [0, 0.4, 0]]];
  d.whys[1].kinds = [[20, 1, [0.4, 0, 0]], [5, -1, [0, 0.1, 0.1]], [9, -1, [0, 0.4, 0]]];
  assert.deepEqual(decisionWhys(d, ['Ac', '2d']).map(w => w.foot), [
    'Folding is better. You are ahead of 40% of their range here.',
    `${raise.foot} They fold 40%, call 50% and raise 10%. You are ahead of none of the hands that stay in.`,
  ]);
}
{
  // ace king facing a flop bet (the hand from the 21 Dec 2026 report): the
  // other ace kings are the same hand, which splits the pot. Checked before
  // the server told them apart they were "better ace high" it was "behind".
  const d = facing(1, [0, 2.16, 1.09], [0.3, 0.6, 0.1], [0, 1, 0]);
  Object.assign(d, { street: 0, board: ['5h', '4d', 'Js'] });
  const oldCall = { base: 0, target: 1, river: false, closes: true, gain: 2.17, parts: [7.91, 0, 0, 0.4, 0, -6.14, 0, 0],
    who: [[[18, 5.2], [20, 2.71]], [], [], [[18, 0.4]], [], [[9, -4], [8, -2.14]], [], []] };
  const oldRaise = { base: 1, target: 2, river: false, closes: false, gain: -1.07, parts: [0, 7.02, 1.82, 0, 0, 0, 0, -9.65],
    who: [[], [[19, 4], [20, 3.02]], [[18, 1.2], [13, 0.62]], [], [], [], [], [[9, -6], [8, -3.65]]] };
  d.whys = [oldCall, oldRaise];
  const before = decisionWhys(d, ['As', 'Kh']);
  assert.equal(before[0].rows[1].text, 'behind better ace high now, wins often enough later');
  assert.equal(before[1].rows[1].text, 'folds out better ace high and underpairs');
  assert.equal(oldRules(d), true, 'the WHY button under the hand checks it again');
  assert.match(oldNote(d, ['As', 'Kh']), /WHY has better rules/, 'its "Catches up" may be hands that fold later');
  // the same decision by the rules of now
  const same = 255;
  d.whys = [
    { ...oldCall, v: RULES, parts: [7.91, 0, 0, 0, 0, -6.14, 0, 0, 0.4], who: [...oldCall.who.slice(0, 3), [], ...oldCall.who.slice(4), [[same, 0.4]]] },
    { ...oldRaise, v: RULES, parts: [...oldRaise.parts, 0], who: [[], oldRaise.who[1], [[same, 1.2], [13, 0.62]], [], [], [], [], oldRaise.who[7], []] },
  ];
  const [call, raise] = decisionWhys(d, ['As', 'Kh']);
  assert.deepEqual(call.rows.map(r => [r.label, r.text]), [
    ['Ahead', 'beats weaker ace high and air'],
    ['Chops', 'splits the pot with the same hand'],
    ['Loses', 'loses to top pair and overpairs'],
  ]);
  assert.ok(Math.abs(call.net - 2.17) < 1e-9 && Math.abs(call.gains - 8.31) < 1e-9, 'the split pot counts as a gain');
  assert.equal(call.type, 'Bluff-catcher');
  assert.equal(raise.rows[1].text, 'folds out the same hand and underpairs');
  // since the same hand has a line of its own
  d.whys[1] = { ...d.whys[1], parts: [0, 7.02, 0.62, 0, 0, 0, 0, -9.65, 1.2], who: [[], oldRaise.who[1], [[13, 0.62]], [], [], [], [], oldRaise.who[7], [[same, 1.2]]] };
  const chop = decisionWhys(d, ['As', 'Kh'])[1].rows.find(r => r.part === 'split');
  assert.deepEqual([chop.label, chop.text], ['Takes the chop', 'folds out the same hand, which would split the pot']);
  assert.equal(oldRules(d), false);
  assert.equal(oldNote(d, ['As', 'Kh']), '');
  // an older check without a line that can mislead can be checked again, but says nothing
  d.whys = [{ ...oldCall, parts: [7.91, 0, 0, 0, 0, -6.14, 0, 0], who: [oldCall.who[0], [], [], [], [], [[18, -6.14]], [], []] }];
  assert.equal(oldRules(d), true);
  assert.equal(oldNote(d, ['As', 'Kh']), '');
  assert.equal(oldRules({ street: 0, actions: FCR, why: { none: 'fold' } }), false);
  assert.equal(oldRules(null), false);
}
{
  // the user folded, as the solve does: nothing is "best", the call is explained
  const ws = decisionWhys(facing(0), ['Ac', '2d']);
  // the call first: the range calls more than it raises
  assert.deepEqual(ws.map(w => w.other), [1, 2]);
  assert.equal(ws[1].head, 'Raise 9.00 compared with your fold');
  assert.equal(ws[0].best, undefined);
  assert.equal(ws[0].mine, false);
  assert.equal(ws[0].head, 'Call compared with your fold');
  assert.equal(ws[0].foot, 'Folding is better.');
}
{
  // the user folded a hand the solve calls: the call is best, and it has a kind
  const ws = decisionWhys(facing(0, [0, 0.7, 0.1], [0.3, 0.6, 0.1], [0, 1, 0]), ['Ac', '2d']);
  const good = [2.1, 0, 0, 0.1, 0, -1.4, -0.1, 0];
  const d = facing(0, [0, 0.7, 0.1], [0.3, 0.6, 0.1], [0, 1, 0]);
  d.whys = [{ base: 0, target: 1, river: false, closes: true, gain: 0.7, parts: good, who: callWho }];
  const [w] = decisionWhys(d, ['Ac', '2d']);
  assert.equal(ws[0].other, 1);
  assert.equal(w.best, 'Call');
  assert.equal(w.head, 'Call is best, compared with your fold');
  assert.equal(w.type, 'Bluff-catcher');
  assert.equal(w.foot, 'Calling is better.');
  d.whys[0].parts = [2.1, 0, 0, 0.1, 0, -0.2, 0, 0];
  assert.equal(decisionWhys(d, ['Ac', '2d'])[0].type, 'Value call');
  d.whys[0].parts = [0.3, 0, 0, 1.1, 0, -0.9, 0, 0];
  assert.equal(decisionWhys(d, ['Ac', '2d'])[0].type, 'Float', 'ace high that is behind and wins later');
  assert.equal(decisionWhys(d, ['Ad', '3d'])[0].type, 'Drawing call', 'the same with a flush draw');
}
{
  // a raise compared with a fold: the bet's words, and nothing is "lost by folding"
  const w = decisionWhys(facing(2), ['Ac', '2d']).find(x => x.other === 0);
  assert.equal(w.head, 'Fold is best: your raise compared with a fold');
  const d = facing(2);
  d.whys[0].parts = [0, 0, 1.4, 0.5, 0, -0.9, 0, 0];
  d.whys[0].who = d.whys[0].parts.map(x => (x ? [[9, x]] : []));
  const rows = decisionWhys(d, ['9h', '8h']).find(x => x.other === 0).rows;
  assert.equal(rows.find(r => r.part === 'draw').text, 'called by top pair, and still comes out ahead');
}

{
  // big gains and costs that leave a real difference: not "about the same"
  const d = facing(1);
  const big = [0.93, 12.14, 7.63, 0, 0, -0.83, 0, -18.66];
  d.whys[1] = { ...d.whys[1], gain: 1.21, parts: big, who: big.map(x => (x ? [[9, x]] : [])) };
  const w = decisionWhys(d, ['Ac', '2d']).find(x => x.other === 2);
  assert.equal(w.same, false);
  assert.equal(w.foot, 'Raising is better.');
}

{
  // the solve all but always calls, and the raise seems a little better:
  // that is what the solve is still off by, not a better action
  const small = [0.8, 0, 0, 0, 0, -0.6, 0, 0];
  const d = { street: 1, board: ['9s', '7d', '4d', 'Tc'], pot: 20, actions: FCR, chosen: 1, mine: [0, 1, 0], evs: [0, 1, 1.2],
    why: { base: 1, target: 2, river: false, gain: 0.2, parts: small, who: small.map(x => (x ? [[9, x]] : [])) } };
  assert.equal(decisionWhy(d, ['9h', '9d']).foot, 'Close: raising and calling earn about the same.');
  assert.equal(decisionWhy({ ...d, mine: [0, 0.6, 0.4] }, ['9h', '9d']).foot, 'Raising is better.');
  assert.equal(decisionWhy({ ...d, pot: 5 }, ['9h', '9d']).foot, 'Raising is better.', 'too big to be that');
}
{
  // ahead of most of what bets, and still a fold
  const d = facing(1);
  d.whys[0].kinds = [[20, 1, [0, 0.54, 0]], [5, -1, [0, 0.46, 0]]];
  assert.equal(decisionWhys(d, ['Ac', '2d'])[0].foot, 'Folding is better, though you are ahead of 54% of their range here.');
}

// ----- two bet sizes: told apart by their sizes; the choices in the solve's order -----
{
  const acts = [{ kind: 'check', label: 'Check' }, { kind: 'bet', label: 'Bet 1.75 (30%)' }, { kind: 'bet', label: 'Bet 4.38 (75%)' }];
  const p = [0.35, 0.49, 0, 0.1, 0, -0.04, 0, -0.88];
  const split = (base, target, gain) => ({ v: RULES, base, target, river: false, closes: false, gain, parts: p, who: p.map(x => (x ? [[13, x]] : [])) });
  const d = { street: 0, board: ['4d', '9h', '9c'], actions: acts, chosen: 1, evs: [1.0, 1.01, 0.9], freqs: [0.3, 0.6, 0.1], mine: [0.22, 0.77, 0.01], held: 1, loss: 0,
    why: split(0, 1, 0.01), whys: [split(1, 2, -0.11), split(0, 1, 0.01)] };
  const ws = decisionWhys(d, ['Ac', 'Js']);
  assert.deepEqual(ws.map(w => w.head), ['your bet compared with a check', 'Bet 4.38 (75%) compared with your bet']);
  assert.ok(ws.every(w => w.best === undefined), 'as the solve: no action is called best');
  // ace high with no draw: a better hand calls and the bet still gains because the hand can improve
  const improves = ws[0].rows.find(r => r.part === 'draw');
  assert.equal(improves.label, 'Improves');
  assert.equal(improves.text, 'called by better underpairs, with a bigger pot for when it improves');
  // the bigger bet the user made, against the smaller one
  const big = decisionWhys({ ...d, chosen: 2, mine: [0.22, 0.77, 0.01], loss: 0.11 }, ['Ac', 'Js']).find(w => w.other === 1);
  assert.equal(big.head, 'Bet 1.75 (30%) is best: your bet compared with Bet 1.75 (30%)');
  assert.equal(big.best, 'Bet 1.75 (30%)');
  assert.equal(big.rows.find(r => r.part === 'raised').text, 'raised by underpairs');
  // two bets are called by their sizes in the last line too
  assert.equal(big.foot, 'Close: the two sizes earn about the same.');
  const less = split(1, 2, -0.6);
  less.parts = [0.35, 0, 0, 0, 0, -0.07, 0, -0.88];
  assert.equal(decisionWhys({ ...d, whys: [less] }, ['Ac', 'Js'])[0].foot, 'The smaller bet is better.');
  // a last line for the small ones has no hands to show
  const crowd = split(0, 1, 0);
  crowd.parts = [1, 0.8, 0.6, 0.3, -0.9, -0.7, 0, -0.25, 0, 0.2, 0.18];
  const rest = decisionWhys({ ...d, whys: [crowd] }, ['Ac', 'Js'])[0].rows.at(-1);
  assert.deepEqual([rest.label, rest.text, rest.from], ['The rest', 'smaller gains and costs', null]);
  // no more than three comparisons at a decision
  assert.equal(WHYS_SHOWN, 3);
  const many = { ...d, actions: [...acts, acts[2], acts[2]], whys: [split(0, 1, 0), split(1, 2, 0), split(1, 3, 0), split(1, 4, 0)] };
  assert.equal(decisionWhys(many, ['Ac', 'Js']).length, 3);
}

// ----- nothing to show -----
assert.equal(decisionWhy(turn(1, { none: 'range' }), ['Qh', 'Qd']), null);
assert.equal(decisionWhy({ ...turn(1), why: undefined }, ['Qh', 'Qd']), null);
assert.equal(decisionWhy(null, ['Qh', 'Qd']), null);
assert.deepEqual(decisionWhys(null, ['Qh', 'Qd']), []);
assert.deepEqual(decisionWhys({ ...turn(1), why: undefined }, ['Qh', 'Qd']), []);
// the check kept every choice and found none solved: a range bet says so
const now = (chosen, why) => ({ ...turn(chosen, why), whys: [] });
assert.match(whyNote(now(1, { none: 'range' })), /bets its whole range here/);
assert.equal(whyNote(now(0, { none: 'quiet' })), '');
assert.equal(whyNote({ ...turn(1), whys: [turn(1).why] }), '');
assert.equal(lacksWhy(now(1, { none: 'range' })), false);

// ----- a hand checked before every choice was kept -----
// its one comparison is still shown, and the WHY button gets the rest
assert.equal(decisionWhys(turn(1), ['Qh', 'Qd']).length, 1);
assert.equal(lacksWhy(turn(1)), true);
assert.match(whyNote(turn(1), true), /compare your action with every other choice/);
assert.equal(whyNote(turn(1), false), '');
assert.match(whyNote(turn(1, { none: 'range' }), false), /bets its whole range here/);
// nothing was kept at all, or the user folded (a fold had no WHY then)
const old = { ...turn(1), why: undefined };
assert.equal(lacksWhy(old), true);
assert.match(whyNote(old, true), /WHY was not kept/);
assert.equal(whyNote(old, false), '');
assert.equal(lacksWhy({ street: 2, actions: FCR, chosen: 0, why: { none: 'fold' } }), true);
assert.match(whyNote({ street: 2, actions: FCR, chosen: 0, why: { none: 'fold' } }, true), /WHY was not kept/);
// before the flop, and where there was no choice, there is never one
assert.equal(lacksWhy({ ...old, street: 'pre' }), false);
assert.equal(lacksWhy({ street: 2, actions: [{ kind: 'check' }], chosen: 0 }), false);
assert.equal(whyNote({ ...old, street: 'pre' }), '');

// ----- a check made by older rules -----
{
  // Matt's hand of 23 Dec 2026: A♦4♦ on T♦5♣5♠, checked, and the bet's
  // Improves line read "called by top pair, quads and better ace high, with
  // a bigger pot for when it improves": nothing beats quads.
  const BET = [{ kind: 'check', label: 'Check', amount: 0 }, { kind: 'bet', label: 'Bet 4.45 (33%)', amount: 4.45 }];
  const at = (street, why) => ({ street, board: ['Td', '5c', '5s', '2h', '9c'].slice(0, 3 + street), pot: 13.5, actions: BET, freqs: [0.6, 0.4], mine: [0.5, 0.5],
    chosen: 0, evs: [6.1, 6.11], why, whys: [why] });
  const cards = ['Ad', '4d'];
  const split = { base: 0, target: 1, river: false, closes: false, gain: 0.47 };
  const before = at(0, { ...split, v: 2, parts: [0, 0, 0, 0.47, 0, 0, 0, 0, 0], who: [[], [], [], [[9, 0.2], [1, 0.15], [18, 0.12]], [], [], [], [], []] });
  // the reason was not kept: only what is true of all of them is said
  const line = decisionWhy(before, cards).rows[0];
  assert.deepEqual([line.label, line.text], ['Draw / block', 'called by top pair, quads and better ace high, and still does better than after a check']);
  assert.equal(oldRules(before), true);
  assert.match(oldNote(before, cards, true), /Press WHY under the hand/);
  assert.equal(oldNote(before, cards, false), '', 'an older server cannot put it right');
  // worked out again: each kind of hand is on the line that is true of it
  const after = at(0, { ...split, v: RULES,
    parts: [0, 0, 0, 0.12, 0, 0, 0, 0, 0, 0.2, 0.15], who: [[], [], [], [[18, 0.12]], [], [], [], [], [], [[9, 0.2]], [[1, 0.15]]],
    how: [[], [], [], [0.2, 0.1, 0, -0.1, -0.08], [], [], [], [], [], [0, 0.4, 0, -0.1, -0.1], [0, 0, 0, 0.05, 0.1]] });
  assert.deepEqual(decisionWhy(after, cards).rows.map(r => [r.label, r.text]), [
    ['Bluffs later', 'called by top pair, which folds to a later bet'],
    ['Loses less', 'called by quads, and loses less than after a check'],
    ['Improves', 'called by better ace high, with a bigger pot for when it improves'],
  ]);
  assert.equal(oldRules(after), false);
  assert.equal(oldNote(after, cards, true), '');
  // a river Bluff line from before a raise was told from a fold (rules 2)
  const bluff = (v, river = true) => at(river ? 2 : 0, { ...split, river, v, parts: [0, 0, 0.47, 0, 0, 0, 0, 0, 0], who: [[], [], [[4, 0.47]], [], [], [], [], [], []] });
  assert.match(oldNote(bluff(undefined), cards), /better rules/);
  assert.equal(oldNote(bluff(2), cards), '', 'counted right since');
  assert.equal(oldNote(bluff(undefined, false), cards), '', 'before the river it always was');
}

console.log('hand_why: ok');
