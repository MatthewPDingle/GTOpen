// My Hands, WHY for one of the user's decisions (web/js/hand_why.js): the
// rows and words made from what the hands worker keeps on a decision.
import assert from 'node:assert/strict';
import { PARTS, WHYS_SHOWN, decisionWhy, decisionWhys, whyNote, lacksWhy, namesOld, staleBluff, bluffNote, BLUFF_RULES } from '../web/js/hand_why.js';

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
assert.equal(PARTS.length, 9);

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
    'loses to top pair and sets', 'ahead of air now, loses to them later',
  ]);
  assert.equal(fold.foot, 'The costs are bigger than the gains: folding earns this hand more.');
  assert.equal(fold.type, '', 'a call that loses is not called a bluff-catcher');
  assert.equal(fold.verbs.act, 'call');
  // the raise the user did not make follows, as before
  assert.equal(raise.best, undefined);
  assert.equal(raise.head, 'Raise 9.00 compared with your call');
  assert.equal(raise.rows[0].label, 'Bluff');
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
  assert.equal(namesOld(d, ['As', 'Kh']), true, 'the WHY button under the hand checks it again');
  // the same decision from a server that tells the same hand apart
  const same = 255;
  d.whys = [
    { ...oldCall, parts: [7.91, 0, 0, 0, 0, -6.14, 0, 0, 0.4], who: [...oldCall.who.slice(0, 3), [], ...oldCall.who.slice(4), [[same, 0.4]]] },
    { ...oldRaise, parts: [...oldRaise.parts, 0], who: [[], oldRaise.who[1], [[same, 1.2], [13, 0.62]], [], [], [], [], oldRaise.who[7], []] },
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
  assert.equal(namesOld(d, ['As', 'Kh']), false);
  // an older check that names no hand of the user's own kind as better needs no second look
  d.whys = [{ ...oldCall, who: [oldCall.who[0], [], [], [[9, 0.4]], [], oldCall.who[5], [], []] }];
  assert.equal(namesOld(d, ['As', 'Kh']), false);
  // "loses to better top pair" can be true: no reason to check again
  d.whys = [{ ...oldCall, parts: [7.91, 0, 0, 0, 0, -6.14, 0, 0], who: [oldCall.who[0], [], [], [], [], [[18, -6.14]], [], []] }];
  assert.equal(namesOld(d, ['As', 'Kh']), false);
  assert.equal(namesOld({ street: 0, actions: FCR, why: { none: 'fold' } }, ['As', 'Kh']), false);
  assert.equal(namesOld(null, ['As', 'Kh']), false);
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
  assert.equal(ws[0].foot, 'The costs are bigger than the gains: folding earns this hand more.');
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
  assert.equal(w.foot, 'The gains are bigger than the costs: calling earns this hand more.');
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
  assert.equal(w.foot, 'The gains are bigger than the costs: raising earns this hand more.');
}

// ----- two bet sizes: told apart by their sizes; the choices in the solve's order -----
{
  const acts = [{ kind: 'check', label: 'Check' }, { kind: 'bet', label: 'Bet 1.75 (30%)' }, { kind: 'bet', label: 'Bet 4.38 (75%)' }];
  const p = [0.35, 0.51, 0, 0.08, 0, -0.04, 0, -0.88];
  const split = (base, target, gain) => ({ base, target, river: false, closes: false, gain, parts: p, who: p.map(x => (x ? [[13, x]] : [])) });
  const d = { street: 0, board: ['4d', '9h', '9c'], actions: acts, chosen: 1, evs: [1.0, 1.01, 0.9], freqs: [0.3, 0.6, 0.1], mine: [0.22, 0.77, 0.01], held: 1, loss: 0,
    why: split(0, 1, 0.01), whys: [split(1, 2, -0.11), split(0, 1, 0.01)] };
  const ws = decisionWhys(d, ['Ac', 'Js']);
  assert.deepEqual(ws.map(w => w.head), ['your bet compared with a check', 'Bet 4.38 (75%) compared with your bet']);
  assert.ok(ws.every(w => w.best === undefined), 'as the solve: no action is called best');
  // ace high with no draw: a better hand calls and the bet still gains because the hand can improve
  const improves = ws[0].rows.find(r => r.part === 'draw');
  assert.equal(improves.label, 'Improves');
  assert.equal(improves.text, 'called by underpairs, with a bigger pot for when it improves');
  // the bigger bet the user made, against the smaller one
  const big = decisionWhys({ ...d, chosen: 2, mine: [0.22, 0.77, 0.01], loss: 0.11 }, ['Ac', 'Js']).find(w => w.other === 1);
  assert.equal(big.head, 'Bet 1.75 (30%) is best: your bet compared with Bet 1.75 (30%)');
  assert.equal(big.best, 'Bet 1.75 (30%)');
  assert.equal(big.rows.find(r => r.part === 'raised').text, 'raised by underpairs');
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

// ----- a river Bluff line from before a raise was told from a fold -----
{
  // the user's hand of 19 Dec 2026: A♦T♦ bet half pot on 8♥J♥A♥Q♣5♣ after
  // two checked streets, and the Bluff line read "folds out straights, sets
  // and better top pair". Four fifths of it were straights and sets RAISING:
  // the bet folded and lost less than a check and a call would have.
  const HALF = [{ kind: 'check', label: 'Check', amount: 0 }, { kind: 'bet', label: 'Bet 7.42 (50%)', amount: 7.42 }];
  const river = (parts, who, v) => {
    const why = { base: 0, target: 1, river: true, closes: false, gain: parts.reduce((a, b) => a + b, 0), parts, who, ...(v ? { v } : {}) };
    return { street: 2, board: ['8h', 'Jh', 'Ah', 'Qc', '5c'], pot: 14.84, actions: HALF, freqs: [0.72, 0.28], mine: [1, 0], chosen: 1, evs: [7.64, 6.79], why, whys: [why] };
  };
  const before = river([0.993, 0, 0.052, 0.184, -0.95, -1.021, 0, -0.104],
    [[[9, 0.892]], [], [[4, 0.027], [5, 0.016], [9, 0.009]], [[7, 0.176]], [[13, -0.557]], [[9, -0.831]], [], [[13, -0.044]]]);
  const after = river([0.993, 0, 0.011, 0.225, -0.95, -1.021, 0, -0.104, 0],
    [[[9, 0.892]], [], [[9, 0.011]], [[7, 0.176], [4, 0.027], [5, 0.022]], [[13, -0.557]], [[9, -0.831]], [], [[13, -0.044]], []], BLUFF_RULES);
  const cards = ['Ad', 'Td'];
  const bluff = d => decisionWhy(d, cards).rows.find(r => r.part === 'bluff');
  assert.equal(bluff(before).text, 'folds out straights, sets and better top pair');
  assert.equal(staleBluff(before, cards), true);
  assert.match(bluffNote(before, cards, true), /before GTOpen 1\.56\.2/);
  assert.equal(bluffNote(before, cards, false), '', 'an older server cannot put it right');
  // worked out again: the raises are in the Block line, and no Bluff line is left
  assert.equal(bluff(after), undefined);
  assert.equal(decisionWhy(after, cards).rows.find(r => r.part === 'draw').text, 'loses less to two pair than after a check');
  assert.equal(staleBluff(after, cards), false);
  assert.equal(bluffNote(after, cards, true), '');
  // a Bluff line under the new rules is believed, and an old split without one says nothing
  const real = river([0, 0, 0.6, 0, -0.2, 0, 0, 0, 0], [[], [], [[9, 0.6]], [], [[13, -0.2]], [], [], [], []], BLUFF_RULES);
  // a hand checked on 1.56.1 (nine parts, no rules mark) is from before, too
  assert.equal(staleBluff(river([0.993, 0, 0.052, 0.184, -0.95, -1.021, 0, -0.104, 0], [...before.why.who, []]), cards), true);
  assert.equal(staleBluff(real, ['7c', '6c']), false);
  const none = river([0.993, 0, 0, 0.184, -0.95, -1.021, 0, -0.104], before.why.who);
  assert.equal(staleBluff(none, cards), false);
  // before the river a raise was never counted as a fold
  assert.equal(staleBluff({ ...turn(1), whys: [turn(1).why] }, ['Qh', 'Qd']), false);
  // a call compared with a fold has no reply to split by
  assert.equal(staleBluff({ ...before, whys: [{ ...before.why, closes: true }] }, cards), false);
}

console.log('hand_why: ok');
