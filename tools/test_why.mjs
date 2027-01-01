// Browse's WHY view (web/js/why.js): from the server's split of "bet minus
// check" to the reason colours of a cell, one line per kind of hand, and the
// words. Plus the Browse side: which bet is explained and when there is none.
import assert from 'node:assert/strict';
import { GAINS, COSTS, GROUPS, WHY_COLORS, storyGroup, classLabel, readWhy, combine, sharesOf, mainOf,
  whoNames, listOf, partText, storyOf, handTypeRows, rangeStory, cellStory, popRows, popFoot, verbsOf,
  netOf, comboStories, rareLines, sideNote, howRarely, PLAYED, PART_LABELS, partLabel, sortOf, sortOfGroups, betType, typeLabel,
  rangeBet, rangeBetText, RANGE_BET, partCombos, comboSubset, subsetWords, comboKinds, gainsKey, keyPlaces, keyHtml, sideShares, factsText, SAME_HAND }
  from '../web/js/why.js';
import { classify } from '../web/js/classify.js';
import { cardFromString } from '../web/js/cards.js';
import { Browser } from '../web/js/browse.js';

const near = (a, b, msg) => assert.ok(Math.abs(a - b) < 1e-9, `${msg || ''}: ${a} vs ${b}`);
const G = key => GROUPS.findIndex(g => g[0] === key);
const cards = s => s.match(/../g).map(cardFromString);

// ----- every reason has a colour; red is never beside orange -----
assert.deepEqual(Object.keys(WHY_COLORS).sort(), [...GAINS, 'pot'].sort());
assert.ok(Math.abs(GAINS.indexOf('value') - GAINS.indexOf('denial')) > 1);

// ----- kinds of hand: the made hand, or the draw when there is nothing else -----
{
  const board = cards('9c2s7d');
  const group = hand => GROUPS[storyGroup(classify(board, ...cards(hand), 0.5))][0];
  assert.equal(group('AhAd'), 'overpair');
  assert.equal(group('9h9d'), 'set');
  assert.equal(group('Ah9h'), 'top_pair');
  assert.equal(group('3h3d'), 'underpair');
  assert.equal(group('AhKd'), 'ace_high');
  assert.equal(group('QhJd'), 'no_made');
  assert.equal(group('JhTd'), 'gutshot', 'nothing but a gutshot is a gutshot');
  assert.equal(group('Th8d'), 'oesd');
  assert.equal(group('AhTd'), 'ace_high', 'no straight draw here');
  // a pair with a draw stays a pair
  assert.equal(GROUPS[storyGroup(classify(cards('9c8c2d'), ...cards('Ac9d'), 0.7))][0], 'top_pair');
  assert.equal(GROUPS[storyGroup(classify(cards('9c8c2d'), ...cards('AcKc'), 0.5))][0], 'fd', 'the nut flush draw is a flush draw');
  assert.equal(storyGroup(null), G('no_made'));
  assert.equal(classLabel(...cards('AhKh')), 'AKs');
  assert.equal(classLabel(...cards('9dTc')), 'T9o');
  assert.equal(classLabel(...cards('QdQc')), 'QQ');
}

// ----- the server's reply -----
const PARTS = ['value', 'denial', 'bluff', 'draw', 'lost', 'pays', 'bloat', 'raised'];
const hand = (combo, reach, freq, parts, who = {}) => {
  const [c1, c2] = cards(combo);
  return {
    combo, c1, c2, reach, freq, base_freq: 1 - freq,
    gain: parts ? PARTS.reduce((s, n) => s + (parts[n] || 0), 0) : null,
    parts: parts ? PARTS.map(n => parts[n] || 0) : null,
    who: PARTS.map(n => who[n] || []),
  };
};
const reply = hands => ({ player: 1, base: 0, target: 1, actions: ['Check', 'Bet 3.38 (75%)'], parts: PARTS, hands, pieces: 9, river: false });
{
  const w = readWhy(reply([
    hand('KhKd', 1, 0.6, { value: 1.5, raised: -0.8, lost: -0.7 }, { value: [[G('top_pair'), 1.2], [G('gutshot'), 0.3]] }),
    hand('2h2d', 1, 0, null),
  ]));
  assert.equal(w.hands[0].parts.value, 1.5);
  assert.equal(w.hands[0].parts.raised, -0.8);
  assert.equal(w.hands[0].parts.bluff, 0);
  near(w.hands[0].bet, 0.6);
  assert.deepEqual(w.hands[0].who.value, [[G('top_pair'), 1.2], [G('gutshot'), 0.3]]);
  assert.equal(w.hands[1].parts, null, 'a hand nothing can be said about');
  assert.equal(w.base, 0);
  assert.equal(readWhy(null).hands.length, 0, 'an empty reply is not a crash');
}

// ----- several hands as one -----
{
  const w = readWhy(reply([
    hand('KhKd', 1, 1, { value: 2, lost: -1 }),
    hand('KhKc', 1, 0.5, { value: 1, lost: -1 }),
    hand('KdKc', 2, 0, { value: 0.2, pays: -3 }),     // checks: does not count in the bet's reasons
  ])).hands;
  const agg = combine(w);
  near(agg.combos, 4);
  near(agg.bet, 1.5 / 4);
  near(agg.parts.value, (1 * 2 + 0.5 * 1) / 1.5, 'weighted by how often each bets');
  near(agg.parts.pays, 0);
  // hands that never bet are averaged as they come, so their costs can be read
  const quiet = combine([w[2]]);
  near(quiet.bet, 0);
  near(quiet.parts.pays, -3);
  assert.equal(combine([]).any, false);
  const s = sharesOf({ value: 3, bluff: 1, denial: 0, draw: -0.2 });
  near(GAINS.reduce((t, n) => t + s[n], 0), 1);
  near(s.value, 0.75);
  near(s.draw, 0);
  assert.equal(mainOf({ value: 1, bluff: 2, denial: 0, draw: 0 }), 'bluff');
  assert.equal(mainOf({ value: 0, bluff: 0, denial: 0, draw: 0 }), null);
  const cell = cellStory(w.slice(0, 2));
  assert.equal(cell.main, 'value');
  near(cell.shares.value, 1);
}

// ----- who a part comes from -----
{
  const who = { value: new Map([[G('top_pair'), 1], [G('second_pair'), 0.5], [G('gutshot'), 0.1], [G('ace_high'), 0.05]]) };
  assert.deepEqual(whoNames(who, 'value'), ['top pair', 'second pair']);
  assert.deepEqual(whoNames(who, 'value', { n: 3 }), ['top pair', 'second pair'], 'a small third is left out');
  // ... but not while the named ones do not make up most of it
  const wide = { value: new Map([['overpair', 46], ['top_pair', 12], ['underpair', 13], ['trips', 9], ['set', 10], ['flush', 10]].map(([k, x]) => [G(k), x])) };
  assert.deepEqual(whoNames(wide, 'value', { n: 3 }), ['overpairs', 'underpairs', 'top pair']);
  // the same kind of hand as the hero's: weaker when it pays, better when it folds or calls ahead
  assert.deepEqual(whoNames(who, 'value', { own: G('top_pair') }), ['weaker top pair', 'second pair']);
  const b = { bluff: new Map([[G('ace_high'), 1]]), pays: new Map([[G('ace_high'), -1]]), raised: new Map([[G('ace_high'), -1]]) };
  assert.deepEqual(whoNames(b, 'bluff', { own: G('ace_high') }), ['better ace high']);
  assert.deepEqual(whoNames(b, 'pays', { own: G('ace_high') }), ['better ace high']);
  assert.deepEqual(whoNames(b, 'raised', { own: G('ace_high') }), ['ace high'], 'a raise can come from either side');
  assert.deepEqual(whoNames({ value: new Map([[G('no_made'), 1]]) }, 'value'), ['air']);
  // hands level with the hero's (AK against AK) are the same hand, never a
  // better or a weaker hand of its kind, whatever kind that is
  const same = { bluff: new Map([[SAME_HAND, 1.2], [G('underpair'), 0.6]]), value: new Map([[SAME_HAND, 0.3]]) };
  assert.deepEqual(whoNames(same, 'bluff', { own: G('ace_high') }), ['the same hand', 'underpairs']);
  assert.deepEqual(whoNames(same, 'value', { own: G('ace_high') }), ['the same hand']);
  assert.deepEqual(whoNames({ value: new Map() }, 'value'), []);
  assert.equal(listOf(['a']), 'a');
  assert.equal(listOf(['a', 'b']), 'a and b');
  assert.equal(listOf(['a', 'b', 'c']), 'a, b and c');
}

// ----- the words -----
assert.equal(partText('value', ['top pair', 'second pair']), 'called by top pair and second pair');
assert.equal(partText('denial', ['air']), 'folds out air before a free card');
assert.equal(partText('denial', ['air'], { river: true }), 'folds out air before they can bluff', 'no card comes on the river');
assert.equal(partText('lost', ['air']), 'folds out air, which pay more after a check');
assert.equal(partText('lost', ['air'], { base: 'call' }), 'folds out air, which pay more after a call');
assert.equal(partText('pays', ['sets']), 'called by better: sets');
assert.equal(partText('bloat', ['gutshots']), 'called by gutshots, and the bigger pot costs it later');
// the same hand: it splits a call's pot, and the words stay grammatical
assert.equal(partText('split', ['the same hand'], { closes: true, base: 'fold' }), 'splits the pot with the same hand');
assert.equal(partLabel('split', { closes: true }), 'Chops');
assert.equal(partText('bluff', ['the same hand', 'underpairs']), 'folds out the same hand and underpairs');
assert.equal(partText('lost', ['the same hand']), 'folds out the same hand, which pays more after a check');
assert.equal(partText('lost', ['the same hand', 'air']), 'folds out the same hand and air, which pay more after a check');
// a fold of the same hand is no bluff: it only gives up its half of the pot
assert.equal(partText('split', ['the same hand']), 'folds out the same hand, which would split the pot');
assert.equal(partLabel('split'), 'Takes the chop');
// one kind alone that reads as one hand: "air pays", "flushes pay"
{
  const alone = (part, key, o) => partText(part, [{ g: G(key), side: null, some: '' }], o);
  assert.equal(alone('lost', 'no_made'), 'folds out air, which pays more after a check');
  assert.equal(alone('lost', 'two_pair'), 'folds out two pair, which pay more after a check');
  assert.equal(alone('later', 'second_pair'), 'called by second pair, which folds to a later bet');
  assert.equal(alone('later', 'ace_high', { closes: true, base: 'fold' }), 'behind ace high now, but it folds to a later bet often enough');
  assert.equal(alone('denial', 'king_high', { river: true }), 'folds out king high before it can bluff');
  assert.equal(alone('denial', 'gutshot', { river: true }), 'folds out gutshots before they can bluff');
}
assert.equal(partText('bloat', ['the same hand']), 'called by the same hand, and the bigger pot costs it later');
assert.equal(partText('bloat', ['the same hand'], { river: true }), 'called by the same hand: the split pot pays more rake');
{
  // a call against a fold: the split pot is a gain of its own, in the sums and the rows
  const parts = { value: 7.9, denial: 0, bluff: 0, draw: 0, lost: 0, pays: -6.1, bloat: 0, raised: 0, split: 0.4 };
  const who = { value: [[G('ace_high'), 5], [G('no_made'), 2.9]], pays: [[G('top_pair'), -4], [G('overpair'), -2.1]], split: [[SAME_HAND, 0.4]] };
  for (const n of Object.keys(parts)) who[n] ??= [];
  const net = netOf(parts);
  near(net.gains, 8.3); near(net.net, 2.2);
  const rows = popRows({ parts, who }, { own: G('ace_high'), base: 'fold', closes: true });
  assert.deepEqual(rows.map(r => [r.label, r.text]), [
    ['Ahead', 'beats weaker ace high and air'],
    ['Chops', 'splits the pot with the same hand'],
    ['Loses', 'loses to top pair and overpairs'],
  ]);
  assert.ok(WHY_COLORS[rows[1].part], 'its bar has a colour');
  // a split without the part (a bet's reasons, a report, an older check) reads as before
  const { split, ...eight } = parts;
  assert.deepEqual(popRows({ parts: eight, who }, { own: G('ace_high'), base: 'fold', closes: true }).map(r => r.label), ['Ahead', 'Loses']);
  near(netOf(eight).net, 1.8);
}
// on the river a worse hand that folds had no card to come, only a bluff
assert.equal(partLabel('denial', { river: true }), 'Stops bluffs');
// a better hand calls and the bet still gains: three reasons, told apart by
// how the pot ends (`how`: wins, takes, splits, folds, loses)
assert.equal(PART_LABELS.denial, 'Equity denial');
assert.equal(sortOf(G('top_pair')), 'made');
assert.equal(sortOf(G('fd')), 'draw');
assert.equal(sortOf(G('ace_high')), 'nothing');
assert.equal(sortOf(null), null);
// a hand whose combos fall in two groups (KQs with one flush draw among its
// king highs) still has one sort, unless made and unmade hands are mixed
assert.equal(sortOfGroups([G('fd'), G('king_high')]), 'nothing');
assert.equal(sortOfGroups([G('fd'), G('gutshot')]), 'draw');
assert.equal(sortOfGroups([G('set'), G('top_pair')]), 'made');
assert.equal(sortOfGroups([G('top_pair'), G('fd')]), null);
assert.equal(partLabel('draw', { sort: sortOfGroups([G('fd'), G('king_high')]) }), 'Improves');
assert.equal(partLabel('draw', { sort: sortOfGroups([G('top_pair'), G('fd')]) }), 'Improves');
assert.equal(partLabel('draw', { own: G('fd') }), 'Draw');
assert.equal(partLabel('draw', { own: G('ace_high') }), 'Improves');
assert.equal(partLabel('draw', { own: G('second_pair') }), 'Improves', 'a pair that is behind can make two pair');
assert.equal(partLabel('draw'), 'Improves', 'hands of both sorts together');
assert.equal(partLabel('later'), 'Bluffs later');
assert.equal(partLabel('block'), 'Loses less');
assert.equal(partLabel('denial', { own: G('fd') }), 'Equity denial');
assert.equal(partText('draw', ['top pair'], { own: G('fd') }), 'called by top pair, with a bigger pot for when it hits');
assert.equal(partText('draw', ['top pair'], { own: G('ace_high') }), 'called by top pair, with a bigger pot for when it improves');
assert.equal(partText('later', ['ace high', 'underpairs']), 'called by ace high and underpairs, which fold to a later bet');
assert.equal(partText('later', ['the same hand']), 'called by the same hand, which folds to a later bet');
assert.equal(partText('later', ['two pair'], { river: true }), 'raised by two pair, which fold to a raise back', 'no later bet on the river');
// the better hand may have raised and the hand folded: no "called by"
assert.equal(partText('block', ['sets'], { base: 'call' }), 'loses less to sets than after a call');
assert.equal(partText('block', ['sets'], { base: 'fold' }), 'called by sets, and still comes out ahead');
// a server or a kept check from before the three were told apart: words that are true of all of them
{
  const old = { told: false };
  assert.equal(partLabel('draw', { ...old, own: G('ace_high') }), 'Draw / block');
  assert.equal(partText('draw', ['quads'], { ...old, own: G('ace_high') }), 'called by quads, and still does better than after a check');
  assert.equal(partText('draw', ['ace high'], { ...old, closes: true, base: 'fold' }), 'behind ace high now, wins often enough later');
}
// a call against a fold
assert.equal(partText('draw', ['top pair'], { closes: true, base: 'fold' }), 'behind top pair now, catches up often enough');
assert.equal(partText('later', ['ace high'], { closes: true, base: 'fold' }), 'behind ace high now, but they fold to a later bet often enough');
assert.equal(partLabel('later', { closes: true }), 'Bluffs later');
// how a cost comes about: the hand gives up later, or loses the showdown
{
  const folds = [-0.1, 0, 0, -0.6, -0.2], loses = [-0.1, 0, 0, -0.2, -0.6];
  assert.equal(partText('raised', ['sets'], { how: folds }), 'raised by sets, and has to fold');
  assert.equal(partText('raised', ['sets'], { how: loses }), 'raised by sets');
  assert.equal(partText('raised', ['sets']), 'raised by sets', 'nothing said about how');
  // by how often the hand gives up to the raise, where that was kept (the
  // last two: how often the hands of the line meet, and end in its fold)
  const gives = x => [...loses, 0, 0.1, 0.1 * x];
  assert.equal(partText('raised', ['sets'], { how: gives(1) }), 'raised by sets, and has to fold');
  assert.equal(partText('raised', ['sets'], { how: gives(0.5) }), 'raised by sets, and sometimes has to fold');
  assert.equal(partText('raised', ['sets'], { how: gives(0.1) }), 'raised by sets');
  assert.equal(partText('raised', [{ g: G('fd'), side: null, some: '', sure: 1 }], { how: gives(1) }), 'raised by worse: flush draws, and has to fold');
  assert.equal(partText('raised', [{ g: G('fd'), side: null, some: '', sure: 1 }, { g: G('set'), side: null, some: '', sure: -1 }], { how: gives(0) }), 'raised by flush draws and sets');
  assert.equal(partText('bloat', ['gutshots'], { how: folds }), 'called by gutshots, and has to fold a bigger pot later');
  assert.equal(partText('bloat', ['gutshots'], { how: loses }), 'called by gutshots, and loses a bigger pot when they get there');
  assert.equal(partText('bloat', [{ g: SAME_HAND, side: null, some: '' }], { how: loses }), 'called by the same hand, and the bigger pot costs it later');
  assert.equal(partText('bloat', ['gutshots'], { how: folds, closes: true }), 'ahead of gutshots now, has to fold to them later');
  // worse hands that pay more after a check: the pot is not what costs
  const less = [-0.6, 0.1, 0, -0.1, -0.1, 0];
  assert.equal(partText('bloat', ['top pair'], { how: less }), 'called by top pair, which pay more after a check');
  assert.equal(partLabel('bloat', { how: less }), 'Wins less');
  assert.equal(partLabel('bloat', { how: loses }), 'Bigger pot');
  // a gain from better hands that is as much getting there as them folding
  const both = [0.5, 0.5, 0, 0, 0, 0];
  assert.equal(partLabel('later', { how: both }), 'Wins later');
  assert.equal(partLabel('draw', { how: both, own: G('fd') }), 'Wins later');
  assert.equal(partLabel('later', { how: [0.2, 0.8, 0, 0, 0, 0] }), 'Bluffs later');
  assert.equal(partText('later', ['top pair'], { how: both }), 'called by top pair, and wins a bigger pot when it improves or they fold later');
  assert.equal(partText('draw', ['top pair'], { how: both, own: G('fd') }), 'called by top pair, and wins a bigger pot when it hits or they fold later');
  assert.equal(partText('draw', ['top pair'], { how: both, closes: true, base: 'fold' }), 'behind top pair now, but catches up or makes them fold often enough');
  // a call: the same hand is not ahead of it, only level
  const hands = (...keys) => keys.map(k => ({ g: k === 'same' ? SAME_HAND : G(k), side: null, some: '' }));
  assert.equal(partText('later', hands('ace_high', 'same'), { closes: true, base: 'fold' }), 'behind or level with ace high and the same hand now, but they fold to a later bet often enough');
  assert.equal(partText('later', hands('same'), { closes: true, base: 'fold' }), 'level with the same hand now, but it folds to a later bet often enough');
  // the same hand folds: it gives up half the pot, or a bluff to come
  assert.equal(partText('split', hands('same'), { how: [0, 0, 1, 0.2, 0, 0] }), 'folds out the same hand, which would split the pot');
  assert.equal(partText('split', hands('same'), { how: [0, 0, 0.3, 1.3, 0, 0] }), 'folds out the same hand before it can bluff or split the pot');
  // whether the hands of a gain call or raise (a worse hand that raises)
  const raise = x => [0.8, 0.2, 0, 0, 0, x];
  assert.equal(partText('value', ['ace high'], { how: raise(0.1) }), 'called by ace high');
  assert.equal(partText('value', ['ace high'], { how: raise(0.5) }), 'called or raised by ace high');
  assert.equal(partText('value', ['ace high'], { how: raise(0.9) }), 'raised by worse: ace high');
  assert.equal(partText('draw', ['ace high'], { how: raise(0.9), own: G('fd') }), 'raised by ace high, with a bigger pot for when it hits');
  assert.equal(partText('later', ['overpairs'], { how: raise(0.9) }), 'raised by overpairs, which fold to a raise back');
  // a block: what it costs against the hands that call it, or raise it
  const block = x => [0, 0, 0, 0.1, 0.9, x];
  assert.equal(partText('block', ['sets'], { how: block(0) }), 'called by sets, and loses less than after a check');
  assert.equal(partText('block', ['sets'], { how: block(1) }), 'raised by sets, and loses less than after a check');
  assert.equal(partText('block', ['sets'], { how: block(0.5) }), 'called or raised by sets, and loses less than after a check');
  // what a folded hand would have done: bluffed, or caught up
  assert.equal(partText('denial', ['air'], { how: [-1, 0, 0, 1.5, 0.2, 0] }), 'folds out air before they can bluff or catch up');
  assert.equal(partText('denial', ['air'], { how: [-1, 0, 0, 1.5, 0, 0], river: true }), 'folds out air before they can bluff');
  assert.equal(partText('denial', ['air'], { how: [-1, 0, 0, 0.2, 1.5, 0] }), 'folds out air before a free card');
}
// a kind of hand that is on both sides says which: some flush draws are
// ahead of a king high now and some behind it
{
  const none = () => Object.fromEntries([...GAINS, ...COSTS].map(n => [n, []]));
  const parts = { value: 0.5, later: 0.5 };
  const who = { ...none(), value: [[G('fd'), 0.5]], later: [[G('fd'), 0.4], [G('ace_high'), 0.1]] };
  const text = (p, w) => popRows({ parts: p, who: w }, { own: G('king_high') }).map(r => r.text);
  assert.deepEqual(text(parts, who), ['called by weaker flush draws', 'called by better flush draws and ace high, which fold to a later bet']);
  assert.deepEqual(text({ value: 0.5 }, who), ['called by flush draws'], 'on one side only: the name will do');
  // a raise, or a fold that costs, can be either side's
  assert.deepEqual(text({ raised: -0.5 }, { ...none(), raised: [[G('king_high'), -0.5]] }), ['raised by king high']);
}
// a kind that folds on one line and stays in on another says how much of it
// does which; what each kind does also tells which side a raise is from
{
  const none = () => Object.fromEntries([...GAINS, ...COSTS].map(n => [n, []]));
  const up = G('underpair'), tp = G('top_pair'), kh = G('king_high');
  const rows = (parts, who, kinds, o = {}) => popRows({ parts, who: { ...none(), ...who }, kinds }, { own: kh, ...o }).map(r => r.text);
  const parts = { bluff: 1, pays: -1 }, who = { bluff: [[up, 1]], pays: [[tp, -0.6], [up, -0.4]] };
  const kinds = fold => [[up, -1, [0.4 * fold, 0.4 * (1 - fold), 0]], [tp, -1, [0, 0.2, 0]], [G('no_made'), 1, [0.4, 0, 0]]];
  assert.deepEqual(rows(parts, who, kinds(0.8)), ['folds out most underpairs', 'called by better: top pair and some underpairs']);
  assert.deepEqual(rows(parts, who, kinds(0.5)), ['folds out half the underpairs', 'called by better: top pair and half the underpairs']);
  assert.deepEqual(rows(parts, who, kinds(0.98)), ['folds out underpairs', 'called by better: top pair and some underpairs']);
  assert.deepEqual(rows(parts, { ...who, pays: [[tp, -1]] }, kinds(0.5)), ['folds out underpairs', 'called by better: top pair'], 'one line only: the name will do');
  assert.deepEqual(rows(parts, { ...who, pays: [[tp, -1]] }, kinds(0.2)), ['folds out some underpairs', 'called by better: top pair'], '... unless few of them do it');
  // one "some" for a whole list
  const few = [[up, -1, [0.05, 0.4, 0]], [tp, -1, [0.05, 0.4, 0]], [G('no_made'), 1, [0.1, 0, 0]]];
  assert.deepEqual(rows({ bluff: 1 }, { bluff: [[up, 1], [tp, 0.9]] }, few), ['folds out some underpairs and top pair']);
  // the hero's own kind, folding what is weaker and raised by what is better
  const own = [[kh, 1, [0.5, 0, 0]], [kh, -1, [0, 0.1, 0.4]]];
  assert.deepEqual(rows({ denial: 1, raised: -1 }, { denial: [[kh, 1]], raised: [[kh, -1]] }, own),
    ['folds out weaker king high before a free card', 'raised by better king high']);
}
// what the other player does, and where that leaves the hand
{
  const tp = G('top_pair'), air = G('no_made');
  const kinds = [[tp, -1, [0, 0.36, 0.04]], [air, 1, [0.47, 0.13, 0]]];
  assert.equal(factsText(kinds), 'They fold 47%, call 49% and raise 4%. You are ahead of 25% of the hands that stay in.');
  assert.equal(factsText(kinds, { they: 'BB', you: 'AKs' }), 'BB folds 47%, calls 49% and raises 4%. AKs is ahead of 25% of the hands that stay in.');
  assert.equal(factsText([[tp, -1, [0.5, 0.5, 0]]]), 'They fold 50% and call 50%. You are ahead of none of the hands that stay in.');
  assert.equal(factsText([[tp, -1, [1, 0, 0]]]), 'They always fold.');
  assert.equal(factsText([[tp, -1, [0, 0.8, 0]], [SAME_HAND, 0, [0, 0.2, 0]]]), 'They always call. You are ahead of none of the hands that stay in and level with 20%.');
  // a call against a fold: the hands are the ones that bet
  assert.equal(factsText([[tp, -1, [0, 0.29, 0]], [air, 1, [0, 0.71, 0]]], { closes: true }), 'You are ahead of 71% of their range here.');
  // a server that does not say
  assert.equal(factsText([]), '');
  assert.equal(factsText(undefined), '');
  // whole percents add up to 100
  assert.equal(factsText([[tp, -1, [1 / 3, 1 / 3, 1 / 3]]]).split('.')[0], 'They fold 34%, call 33% and raise 33%');
  near(sideShares(kinds, [1, 2]).ahead, 0.13 / 0.53);
  assert.equal(sideShares([[tp, -1, [1, 0, 0]]], [1, 2]), null);
}
// a raise against a fold wins the pot from whatever folds: one line
{
  const none = () => Object.fromEntries([...GAINS, ...COSTS].map(n => [n, []]));
  const agg = { parts: { denial: 1, bluff: 2, split: 0.7, pays: -3 }, who: { ...none(), denial: [[G('no_made'), 1]], bluff: [[G('ace_high'), 2]], split: [[SAME_HAND, 0.7]], pays: [[G('set'), -3]] } };
  const [pot, pays] = popRows(agg, { base: 'fold', own: G('king_high') });
  assert.deepEqual([pot.part, pot.label, pot.text], ['pot', 'Wins the pot', 'folds out ace high, air and the same hand']);
  near(pot.amount, 3.7);
  assert.equal(pays.part, 'pays');
  assert.equal(popRows(agg, { base: 'check', own: G('king_high') }).length, 4, 'against a check they are told apart');
}
// five lines, six when the next one weighs as much as one that is there;
// what is left out is one more, so the lines add up
{
  const none = () => Object.fromEntries([...GAINS, ...COSTS].map(n => [n, []]));
  const parts = { value: 1, bluff: 0.9, denial: 0.8, draw: 0.3, later: 0.2, lost: -0.7, pays: -0.6, bloat: 0, raised: -0.1 };
  const rows = popRows({ parts, who: none() }, { own: G('second_pair') });
  assert.deepEqual(rows.map(r => r.part), ['value', 'bluff', 'denial', 'lost', 'pays', 'rest']);
  const rest = rows[5];
  assert.equal(rest.label, 'The rest');
  near(rest.amount, 0.4);
  assert.deepEqual(rest.parts.map(p => p.label), ['Improves', 'Bluffs later', 'Gets raised']);
  near(rows.reduce((s, r) => s + r.amount, 0), netOf(parts).net);
  const six = popRows({ parts: { ...parts, draw: 0.5, later: 0.45 }, who: none() }, { own: G('second_pair') });
  assert.deepEqual(six.map(r => r.part), ['value', 'bluff', 'denial', 'draw', 'lost', 'pays', 'rest']);
  // small beside the biggest, but the lines would not add up without them
  const few = popRows({ parts: { value: 4.86, lost: -3.24, raised: -0.36, bloat: -0.3, pays: -0.25 }, who: none() }, { own: G('overpair') });
  assert.deepEqual(few.map(r => r.part), ['value', 'lost', 'raised', 'bloat', 'pays']);
  // small beside the pot: no line
  const tiny = { parts: { value: 0.3, pays: -0.2, denial: 0.04 }, who: none() };
  assert.equal(popRows(tiny, { pot: 2 }).length, 3);
  assert.equal(popRows(tiny, { pot: 10 }).length, 2);
  // small ones that cancel are not worth a line
  assert.ok(popRows({ parts: { value: 1, pays: -0.9, draw: 0.05, raised: -0.04 }, who: none() }).every(r => r.part !== 'rest'));
}
// the key of the colours: only what can be there
{
  const names = o => gainsKey(o).map(k => k.label);
  assert.deepEqual(names(), ['Value', 'Bluff', 'Bluffs later', 'Equity denial', 'Improves', 'Loses less', 'Takes the chop']);
  assert.deepEqual(names({ river: true }), ['Value', 'Bluff', 'Bluffs later', 'Stops bluffs', 'Loses less', 'Takes the chop']);
  assert.deepEqual(names({ told: false }), ['Value', 'Bluff', 'Equity denial', 'Draw / block'], 'an older server');
  assert.ok(gainsKey({ base: 'call' }).some(k => k.note === 'better hands call, for less than a call costs'));
  // its lines in two halves: down the first, then down the second
  const places = n => keyPlaces(n).map(p => `${p.second ? 'b' : 'a'}${p.line}`).join(' ');
  assert.equal(places(8), 'a1 a2 a3 a4 b1 b2 b3 b4');
  assert.equal(places(7), 'a1 a2 a3 a4 b1 b2 b3', 'the first half has the line more');
  assert.equal(places(3), 'a1 a2 b1');
  assert.equal(places(1), 'a1');
  // the key as the page shows it: the same in Browse and in the reports
  const html = keyHtml([{ part: 'value', label: 'Value', note: 'worse hands put money in' }, { part: 'bluff', label: 'A<b', note: 'x&y' }], { rest: 'checks' });
  assert.equal(html.match(/class="why-key[ "]/g).length, 3, 'a line per colour, and one for the hands that do not bet');
  assert.match(html, /^<div class="why-keybox"><div class="why-keys"><span class="why-key" style="--line:1"><i style="background:#c24346"><\/i><b>Value<\/b><span>worse hands put money in<\/span><\/span>/);
  assert.match(html, /<b>A&lt;b<\/b><span>x&amp;y<\/span>/, 'names and meanings are text');
  assert.match(html, /<span class="why-key why-key2" style="--line:1"><i class="rest" [^>]*><\/i><span class="why-rest">checks<\/span>/);
  assert.ok(!keyHtml(gainsKey()).includes('why-rest'), 'no such line where the view does not draw those hands');
  assert.match(keyHtml([{ part: 'folds', label: 'Both fold', note: 'the pot is won at once' }], { colors: { folds: '#123456' } }), /background:#123456/);
}

// ----- the kind of bet a hand makes -----
{
  const v = verbsOf({ label: 'Bet 3.38 (75%)', kind: 'bet' }, { label: 'Check', kind: 'check' });
  const r = verbsOf({ label: 'Raise 12.5 (60%)', kind: 'raise' }, { label: 'Call', kind: 'call' });
  const P = (o = {}) => ({ value: 0, bluff: 0, denial: 0, draw: 0, ...o });
  const name = (parts, opts, verbs = v) => typeLabel(betType(P(parts), opts), verbs);
  assert.equal(name({ value: 2, denial: 0.3 }, { own: G('overpair') }), 'Value bet');
  assert.equal(name({ value: 2, denial: 0.3 }, { own: G('overpair') }, r), 'Value raise');
  assert.equal(name({ value: 2, denial: 1 }, { own: G('overpair') }), 'Value bet and equity denial', 'a second reason from 30% of the gain');
  assert.equal(name({ denial: 2, value: 1 }, { own: G('third_pair') }), 'Equity denial and value');
  assert.equal(name({ denial: 2, value: 0.5 }, { own: G('third_pair') }), 'Equity denial');
  // better hands fold: a bluff, or a semi-bluff when the hand can still get there
  assert.equal(name({ bluff: 1 }, { own: G('no_made') }), 'Bluff');
  assert.equal(name({ bluff: 1 }, { own: G('fd') }), 'Semi-bluff', 'a draw');
  assert.equal(name({ bluff: 1, draw: 0.4 }, { own: G('ace_high') }), 'Semi-bluff', 'or enough of the gain comes from calls');
  assert.equal(name({ bluff: 1, draw: 0.1 }, { own: G('ace_high') }), 'Bluff');
  assert.equal(name({ bluff: 1, draw: 0.5 }, { own: G('weak_pair') }), 'Semi-bluff', 'a pair can get there too');
  assert.equal(name({ bluff: 1, draw: 0.5 }, { own: G('weak_pair'), told: false }), 'Bluff and block', 'an older server: most of it is a block');
  assert.equal(name({ bluff: 1, draw: 0.2 }, { own: G('third_pair') }), 'Bluff');
  assert.equal(name({ bluff: 1, draw: 0.4 }), 'Semi-bluff', 'hands of several kinds together go by the money');
  assert.equal(name({ bluff: 1 }, { own: G('fd'), river: true }), 'Bluff', 'the river has no semi-bluff');
  assert.equal(name({ draw: 1, bluff: 0.6 }, { own: G('oesd') }), 'Semi-bluff', 'both reasons are one kind of bet');
  // better hands call and the bet still does better
  assert.equal(name({ block: 1, value: 0.2 }, { own: G('second_pair') }), 'Block bet');
  assert.equal(name({ draw: 1, value: 0.2 }, { own: G('second_pair'), told: false }), 'Block bet', 'an older server');
  assert.equal(name({ draw: 1 }, { own: G('gutshot') }), 'Semi-bluff');
  assert.equal(name({ block: 1 }, { own: G('gutshot'), river: true }), 'Block bet');
  assert.equal(name({ value: 1, block: 0.9 }, { own: G('second_pair'), size: 0.33 }), 'Value bet and block');
  // ... but only a small bet is a block bet, and only against a check
  assert.equal(name({ block: 1, value: 0.2 }, { own: G('second_pair'), size: 0.75 }), 'Value bet');
  assert.equal(name({ block: 1, bluff: 0.2 }, { own: G('second_pair'), base: 'call' }, r), 'Bluff');
  assert.equal(name({ block: 1 }, { own: G('second_pair'), size: 0.75 }), '', 'a big bet that only loses less has no name');
  // the river has no equity to deny; the same hand that folds is no bluff
  assert.equal(name({ denial: 1 }, { own: G('second_pair'), river: true }), 'Stops bluffs');
  assert.equal(name({ value: 1, denial: 0.9 }, { own: G('second_pair'), river: true }), 'Value bet, stops bluffs');
  assert.equal(name({ denial: 1, value: 0.9 }, { own: G('second_pair'), river: true }), 'Value bet, stops bluffs', 'what the bet does is said last');
  assert.equal(name({ split: 1 }, { own: G('ace_high') }), 'Takes the chop');
  assert.equal(name({ bluff: 1, split: 0.6 }, { own: G('ace_high') }), 'Bluff, takes the chop');
  // a raise against a fold goes by the hands that stay in
  assert.equal(name({ denial: 2, bluff: 3, value: 1, pays: -2 }, { own: G('ace_high'), base: 'fold' }, r), 'Bluff');
  assert.equal(name({ denial: 3, bluff: 2, value: 1, pays: -2 }, { own: G('ace_high'), base: 'fold' }, r), 'Equity denial', 'mostly worse hands fold');
  assert.equal(name({ denial: 3, bluff: 2, value: 1, pays: -2 }, { own: G('ace_high'), base: 'fold', river: true }, r), 'Bluff');
  assert.equal(name({ denial: 3, bluff: 2, value: 2, pays: -1 }, { own: G('ace_high'), base: 'fold' }, r), 'Value raise');
  // a call: a draw that lives off what it is ahead of now is no drawing call
  const call = { closes: true, base: 'fold' };
  assert.equal(name({ value: 2, draw: 0.1, pays: -1.5 }, { ...call, own: G('gutshot') }), 'Bluff-catcher');
  assert.equal(name({ value: 2, draw: 1, pays: -1.5 }, { ...call, own: G('gutshot') }), 'Drawing call');
  assert.equal(name({ value: 2, draw: 0.1, pays: -1.5 }, { ...call, own: G('fd') }), 'Drawing call');
  // by how much of what bets it is ahead of, where the server said
  const bets = ahead => [[G('no_made'), 1, [0, ahead, 0]], [G('set'), -1, [0, 1 - ahead, 0]]];
  assert.equal(name({ value: 2, pays: -1.5 }, { ...call, own: G('second_pair'), kinds: bets(0.6) }), 'Value call');
  assert.equal(name({ value: 2, pays: -0.1 }, { ...call, own: G('second_pair'), kinds: bets(0.4) }), 'Bluff-catcher');
  // folds now and folds later are one reason
  assert.equal(name({ bluff: 0.5, later: 0.5, value: 0.8 }, { own: G('no_made') }), 'Bluff and value');
  // nothing to gain: no kind of bet
  assert.equal(betType(P(), {}), null);
  assert.equal(typeLabel(null, v), '');
  assert.deepEqual(betType(P({ value: 1 }), {}), { main: 'value', second: null });
}
{
  const v = verbsOf({ label: 'Bet 3.38 (75%)', kind: 'bet' }, { label: 'Check', kind: 'check' });
  assert.equal(v.head, 'bets 3.38');
  assert.equal(v.basing, 'checking');
  assert.equal(v.count, 'BETS');
  const r = verbsOf({ label: 'Raise 12.5 (60%)', kind: 'raise' }, { label: 'Call', kind: 'call' });
  assert.equal(r.head, 'raises 12.5');
  assert.equal(r.base, 'call');
  assert.equal(r.quiet, 'Rarely raises.');
  assert.equal(verbsOf({ label: 'All-in 98', kind: 'bet' }, null).head, 'goes all-in');
}

// ----- one line per kind of hand -----
{
  const tp = G('top_pair'), air = G('no_made'), sets = G('set');
  const hands = readWhy(reply([
    hand('AhAd', 3, 0.7, { value: 1.5, denial: 0.1, raised: -0.9 }, { value: [[tp, 1.5]], raised: [[sets, -0.9]] }),
    hand('AhAc', 3, 0.7, { value: 1.5, denial: 0.1, raised: -0.9 }, { value: [[tp, 1.5]], raised: [[sets, -0.9]] }),
    hand('QhJd', 6, 0.7, { bluff: 0.9, denial: 0.5, value: 0.05, pays: -1.4 }, { bluff: [[G('ace_high'), 0.9]], denial: [[air, 0.5]], pays: [[tp, -1.4]] }),
    hand('3h3d', 6, 0.03, { value: 0.2, pays: -1 }, { pays: [[tp, -1]] }),
    hand('9h9d', 1, 1, { value: 4 }, { value: [[tp, 4]] }),      // one combo: no line
    hand('KhQh', 5, 0.5, null),
  ])).hands;
  const own = [G('overpair'), G('overpair'), air, G('underpair'), sets, G('king_high')];
  const rows = handTypeRows(hands, (h, i) => own[i]);
  assert.deepEqual(rows.map(r => r.key), ['overpair', 'underpair', 'no_made'], 'in the story order, small groups left out');
  const [over, under, nothing] = rows;
  assert.equal(over.title, 'Overpairs');
  assert.deepEqual(over.examples, ['AA']);
  near(over.bet, 0.7);
  assert.equal(over.main, 'value');
  assert.deepEqual(over.type, { main: 'value', second: null });
  assert.equal(over.own, G('overpair'));
  assert.equal(under.type, null, 'hands that mostly check make no kind of bet');
  assert.deepEqual(nothing.type, { main: 'bluff', second: 'denial' });
  assert.deepEqual(over.gains, [{ part: 'value', text: 'called by top pair' }], 'a small second reason is not named');
  assert.deepEqual(over.cost, { part: 'raised', text: 'raised by sets' });
  assert.equal(under.quiet, true, 'mostly checks');
  assert.deepEqual(under.cost, { part: 'pays', text: 'called by better: top pair' });
  assert.deepEqual(nothing.gains.map(g => g.part), ['bluff', 'denial'], 'two reasons, the bigger first');
  assert.equal(nothing.gains[1].text, 'folds out weaker air before a free card');
  near(GAINS.reduce((t, n) => t + nothing.shares[n], 0), 1);
  // a cost that is small beside the gain is not named
  assert.equal(storyOf(combine([readWhy(reply([hand('AhAd', 1, 1, { value: 2, raised: -0.1 })])).hands[0]])).cost, null);
  // all the bets together
  const all = rangeStory(hands);
  assert.equal(all.order[0], 'value');
  near(GAINS.reduce((s, n) => s + all.shares[n], 0), 1);
  assert.equal(rangeStory([]).any, false);
}

// ----- the one-hand popup -----
{
  const tp = G('top_pair');
  const kk = combine(readWhy(reply([hand('KhKd', 1, 0.63,
    { value: 1.52, raised: -0.78, lost: -0.62, pays: -0.13, bluff: 0.001 },
    { value: [[tp, 1], [G('gutshot'), 0.3], [G('second_pair'), 0.28]] })])).hands);
  const rows = popRows(kk);
  assert.deepEqual(rows.map(r => r.part), ['value', 'raised', 'lost', 'pays'], 'gains first, then costs, biggest first; crumbs left out');
  assert.equal(rows[0].text, 'called by top pair, gutshots and second pair');
  near(rows[0].width, 1);
  const v = verbsOf({ label: 'Bet 3.38 (75%)', kind: 'bet' }, { label: 'Check', kind: 'check' });
  // a hand that does both: balance decides how often
  assert.equal(popFoot(kk, 'KK', { ...v, other: 'BB' }), 'Betting and checking earn KK the same, so it does both. ' +
    'Balance sets how often: it bets just often enough that BB cannot gain by answering differently.');
  assert.ok(popFoot(kk, 'KK', v).includes('the other player cannot gain'));
  assert.equal(popFoot({ ...kk, bet: 1 }, 'KK', v), 'Betting and checking earn KK about the same.');
  assert.equal(rows[0].label, 'Value');
  const tt = combine(readWhy(reply([hand('ThTd', 1, 1, { value: 2, raised: -0.5 })])).hands);
  assert.equal(popFoot(tt, 'TT', v), 'Betting is better, so TT always bets.');
  const low = combine(readWhy(reply([hand('3h3d', 1, 0, { value: 0.2, pays: -1 })])).hands);
  assert.equal(popFoot(low, '33', v), 'Checking is better, so 33 checks.');
  assert.equal(popFoot({ ...low, fold: 1 }, '33', v), 'Folding is best, so 33 always folds. Checking is less bad than betting.');
  // what the other player does, where the server said
  const facts = [[tp, 1, [0.4, 0.5, 0.1]]];
  assert.equal(popFoot({ ...low, kinds: facts }, '33', { ...v, other: 'BB' }), 'Checking is better, so 33 checks. BB folds 40%, calls 50% and raises 10%. 33 is ahead of all of the hands that stay in.');
  assert.deepEqual(popRows(combine([])), []);
  assert.ok(COSTS.every(n => typeof partText(n, ['x']) === 'string'));
}

// ----- combo by combo: nothing is averaged -----
{
  const tp = G('top_pair'), up = G('underpair');
  const hs = readWhy(reply([
    // always bets: a clear gain
    hand('QsJh', 1, 1, { value: 1.2, lost: -0.5, bloat: -0.1 }, { value: [[up, 1.2]] }),
    // mixes: gains and costs cancel
    hand('QcJs', 1, 0.6, { value: 0.9, lost: -0.7, bloat: -0.2 }, { value: [[G('ace_high'), 0.9]] }),
    // never bets: the bet would cost it
    hand('QcJh', 1, 0, { value: 0.3, pays: -0.8 }),
  ])).hands;
  const n = netOf(hs[0].parts);
  near(n.gains, 1.2); near(n.costs, -0.6); near(n.net, 0.6, 'what is left is bet minus check');
  near(netOf(hs[0].parts).net, hs[0].gain ?? 0.6);
  const cs = comboStories(hs, { ownOf: () => tp });
  assert.equal(cs.length, 3, 'one entry per combo');
  assert.deepEqual(cs.map(c => c.hand.combo), ['QsJh', 'QcJs', 'QcJh'], 'in the order given');
  near(cs[0].net, 0.6); near(cs[1].net, 0); near(cs[2].net, -0.5);
  near(cs[0].bet, 1); near(cs[1].bet, 0.6); near(cs[2].bet, 0);
  // each combo keeps its own numbers: the mixing combo does not pull the pure one to zero
  near(cs[0].gains, 1.2); near(cs[1].gains, 0.9); near(cs[2].gains, 0.3);
  near(cs[0].width, 1, 'the biggest gain or cost among the combos fills the bar');
  near(cs[2].width, 0.3 / 1.2);
  assert.equal(cs[0].main, 'value');
  assert.deepEqual(cs.map(c => typeLabel(c.type, { act: 'bet' })), ['Value bet', 'Value bet', ''], 'a combo that never bets makes no kind of bet');
  assert.equal(cs[0].rows[0].text, 'called by underpairs', "the words are the combo's own");
  assert.equal(cs[1].rows[0].text, 'called by ace high');
  near(cs[0].shares.value, 1);
  // a combo nothing can be said about is left out
  assert.equal(comboStories([{ parts: null, reach: 1, bet: 1 }, hs[0]]).length, 1);
  assert.deepEqual(comboStories([]), []);
  const v = verbsOf({ label: 'Bet 3.38 (75%)', kind: 'bet' }, { label: 'Check', kind: 'check' });
  assert.equal(`${v.act} − ${v.base}`, 'bet − check');
  const r = verbsOf({ label: 'Raise 12 (60%)', kind: 'raise' }, { label: 'Call 4', kind: 'call' });
  assert.equal(`${r.act} − ${r.base}`, 'raise − call');
}

// ----- a reason that is only some combos' says which -----
{
  const fl = G('flush'), nm = G('no_made'), tp = G('top_pair'), fd = G('fd'), kh = G('king_high');
  const v = verbsOf({ label: 'Bet 2.15 (33%)', kind: 'bet' }, { label: 'Check', kind: 'check' });
  // Q8s on As7s6s: the spade combo is a flush that bets for value, the other
  // three bet as bluffs
  const air = c => hand(c, 1, 0.67, { bluff: 0.42, denial: 0.1, draw: 0.06, pays: -0.2, bloat: -0.17, lost: -0.13, raised: -0.08 },
    { bluff: [[kh, 0.42]] });
  const hs = readWhy(reply([air('Qc8c'), air('Qd8d'), air('Qh8h'),
    hand('Qs8s', 1, 0.53, { value: 1.13, pays: -0.95, raised: -0.18 }, { value: [[fd, 0.6], [tp, 0.5]] })])).hands;
  const own = h => (h.combo === 'Qs8s' ? fl : nm);
  const rows = popRows(combine(hs), { hands: hs, sort: sortOfGroups(new Set(hs.map(own))) });
  const row = part => rows.find(r => r.part === part);
  assert.equal(subsetWords(row('value').only), 'Q♠8♠', 'value is the flush alone');
  assert.equal(row('value').text, 'called by flush draws and top pair');
  assert.equal(row('bluff').only, null, 'what most combos do needs no name');
  assert.equal(row('pays').only, null, 'every combo pays off something');
  assert.equal(row('lost').only, null);
  // without the combos, nothing is said (the HANDS tab's one-combo rows)
  assert.ok(popRows(combine(hs)).every(r => r.only === null));
  assert.equal(partCombos([hs[3]], 'value'), null, 'one combo is the whole hand');
  // the kind of bet: the three bluffs first, then the flush by name
  const k = comboKinds(hs, { ownOf: own });
  assert.equal(typeLabel(k.main.type, v), 'Bluff');
  assert.equal(k.main.hands.length, 3);
  assert.deepEqual(k.others.map(o => `${subsetWords(o.sub)}: ${typeLabel(o.type, v).toLowerCase()}`), ['Q♠8♠: value bet']);
  // combos that all make the same kind of bet: nothing to add
  assert.equal(comboKinds(hs.slice(0, 3), { ownOf: own }), null);
  assert.equal(comboKinds([hs[3]], { ownOf: own }), null);
  // a combo that does not bet makes no kind of bet
  const quiet = readWhy(reply([air('Qc8c'), hand('Qs8s', 1, 0, { value: 1.13, pays: -1.5 })])).hands;
  assert.equal(comboKinds(quiet, { ownOf: own }), null);
  // the same two reasons the other way round is no other kind
  const mixA = hand('Jc9c', 1, 1, { value: 0.5, bluff: 0.4 }), mixB = hand('Jd9d', 1, 1, { value: 0.4, bluff: 0.5 });
  assert.equal(comboKinds(readWhy(reply([mixA, mixB])).hands), null);

  // half the combos: both halves are named, by what tells them apart
  const ak = [];
  for (const a of 'cdhs') for (const b of 'cdhs') if (a !== b) {
    const spade = a === 's' || b === 's';
    ak.push(hand(`A${a}K${b}`, 1, 1, spade ? { value: 0.05, draw: 0.9, pays: -0.3 } : { value: 1, pays: -0.3 }));
  }
  const akh = readWhy(reply(ak)).hands;
  assert.equal(subsetWords(partCombos(akh, 'draw')), 'with a ♠');
  assert.equal(subsetWords(partCombos(akh, 'value')), 'without a ♠');
  assert.equal(partCombos(akh, 'pays'), null);
  // how a few combos are named
  const some = f => akh.filter(f);
  assert.equal(subsetWords(comboSubset(some(h => h.combo.startsWith('As')), akh)), 'with the A♠');
  assert.equal(subsetWords(comboSubset(some(h => !h.combo.startsWith('As')), akh)), 'without the A♠');
  assert.equal(subsetWords(comboSubset(some(h => ['AsKc', 'AhKd'].includes(h.combo)), akh)), 'A♥K♦ and A♠K♣', 'in the order the combos come');
  assert.equal(subsetWords(comboSubset(some(h => ['AsKc', 'AhKd', 'AcKd'].includes(h.combo)), akh)), '3 of 12 combos');
  assert.equal(comboSubset(akh, akh), null);
  assert.equal(comboSubset([], akh), null);
  assert.equal(subsetWords(null), '');
  assert.equal(subsetWords(comboSubset([akh[0]], akh), { card: c => `[${c}]` }), `[${akh[0].c1}][${akh[0].c2}]`, 'the page writes the cards its own way');
  // a combo that hardly gets here does not count as one of the hand's combos
  const thin = readWhy(reply([air('Qc8c'), air('Qd8d'), hand('Qh8h', 0.001, 0.67, { bluff: 0.42 }),
    hand('Qs8s', 1, 0.53, { value: 1.13, pays: -0.95 })])).hands;
  assert.equal(partCombos(thin, 'value').of, 3);
}

// ----- a line the range hardly plays: worked out on the side, unseen -----
{
  const v = verbsOf({ label: 'Bet 3.38 (75%)', kind: 'bet' }, { label: 'Check', kind: 'check' });
  // actions: check, bet, all-in
  const hs = [
    { combo: 'KhKd', reach: 1, strategy: [0.002, 0.99, 0.008] },
    { combo: 'AhKd', reach: 3, strategy: [0.004, 0.9, 0.096] },
    { combo: '7h2d', reach: 0, strategy: [1, 0, 0] },   // not in the range here: does not count
    { combo: 'AsAd', reach: 1, strategy: null },         // blocked by the board
  ];
  assert.equal(PLAYED, 0.05);
  // the check is hardly played, the bet is: only the check is rare
  const rare = rareLines(hs, [0, 1]);
  assert.equal(rare.length, 1);
  assert.equal(rare[0].action, 0);
  assert.ok(Math.abs(rare[0].share - 0.0035) < 1e-9, rare[0].share);
  // the same action twice is one line; an action that does not exist is none
  assert.equal(rareLines(hs, [1, 1, -1]).length, 0);
  // the all-in is used 7.4% of the time: solved
  assert.equal(rareLines(hs, [2]).length, 0);
  // nobody gets here: nothing is solved
  assert.deepEqual(rareLines([{ combo: 'KhKd', reach: 0, strategy: [0.5, 0.5] }], [0]), [{ action: 0, share: 0 }]);
  assert.equal(howRarely(0.0035), 'only 0.4% of the time');
  assert.equal(howRarely(0.02), 'only 2% of the time');
  assert.equal(howRarely(0), 'almost never');

  // what WHY says while the server works that line out: no lock, no button
  const note = sideNote(rare, 0, 'BTN', v);
  assert.equal(note.text, 'BTN checks only 0.4% of the time here, so first working out what a check would earn');
  assert.ok(note.tip.includes('Your solve and its strategy stay exactly as they are.'), note.tip);
  assert.ok(!/lock|10%|button/i.test(note.text + note.tip), 'nothing of the machinery shows');
  assert.ok(!note.tip.includes('"'), 'the tip goes into an attribute');
  assert.equal(sideNote([], 0, 'BTN', v), null);
  // a size that is hardly used
  assert.equal(sideNote([{ action: 1, share: 0.02 }], 0, 'BB', v).text,
    'BB bets this size only 2% of the time here, so first working out what this bet would earn');
  // a raise compared with a call: the call is the rare one; both rare: the base is named
  const r = verbsOf({ label: 'Raise 12 (60%)', kind: 'raise' }, { label: 'Call 4', kind: 'call' });
  assert.ok(sideNote([{ action: 1, share: 0 }], 1, 'BB', r).text.startsWith('BB calls almost never here, so first working out what a call would earn'));
  assert.ok(sideNote([{ action: 2, share: 0.01 }, { action: 0, share: 0.02 }], 0, 'BTN', v).text.startsWith('BTN checks only 2%'));
  // the reply says when its numbers were worked out on the side
  assert.equal(readWhy({ aside: true }).aside, true);
  assert.equal(readWhy({}).aside, false);
}

// ----- a range bet: said once, for the range as a whole -----
{
  const v = verbsOf({ label: 'Bet 3.38 (75%)', kind: 'bet' }, { label: 'Check', kind: 'check' });
  const h = (reach, net) => ({ reach, parts: { value: Math.max(net, 0) + 1, bluff: 0, denial: 0, draw: 0, lost: Math.min(net, 0) - 1, pays: 0, bloat: 0, raised: 0 } });
  const hands = [h(6, 1.2), h(3, 0.4), h(1, 0.001), { reach: 5, parts: null }, { reach: 0, parts: h(1, -5).parts }];
  assert.equal(RANGE_BET, 0.95);
  const rb = rangeBet(hands, 0.001, v, 0.01);
  assert.deepEqual([rb.checks, rb.more, rb.less].map(x => +x.toFixed(4)), [0.001, 0.9, 0]);
  assert.ok(Math.abs(rb.same - 0.1) < 1e-9);
  assert.equal(rangeBetText(rb, 'LJ', v), 'LJ checks only 0.1% of the time here. Betting earns 90% of its hands more than checking ' +
    'and about the same for the rest, so the whole range bets. Each hand still has its own reason, below.');
  assert.ok(rangeBetText(rangeBet([h(1, 1)], 0, v), 'LJ', v).includes('Betting earns every hand more than checking, so the whole range bets.'));
  assert.ok(rangeBetText(rangeBet([h(9, 1), h(1, -0.5)], 0.01, v), 'LJ', v).includes('about the same for 0% and a little less for 10%'));
  // the range checks often enough, or the bet is compared with a call: no range bet
  assert.equal(rangeBet(hands, 0.2, v), null);
  assert.equal(rangeBet(hands, null, v), null);
  assert.equal(rangeBet(hands, 0.001, verbsOf({ label: 'Raise 12', kind: 'raise' }, { label: 'Call 4', kind: 'call' })), null);
  assert.equal(rangeBetText(null, 'LJ', v), '');
}

// ----- Browse: which bet is explained, and when there is none -----
{
  const P = Browser.prototype;
  const hands = [{ reach: 1, strategy: [0.2, 0.3, 0.5, 0] }, { reach: 2, strategy: [0.5, 0.4, 0.1, 0] }];
  const mk = (over = {}) => ({
    view: {
      node_type: 'action', player: 1,
      actions: [{ label: 'Check', kind: 'check' }, { label: 'Bet 2 (33%)', kind: 'bet' }, { label: 'Bet 4 (75%)', kind: 'bet' }, { label: 'All-in 98', kind: 'bet' }],
      players: [{ hands: [] }, { hands }],
    },
    mode: 'why', player: 1, path: [{ type: 'action', index: 0 }], actionFilter: null, threeWay: false, why: null,
    posLabel: p => ['BB', 'CO'][p],
    whyBlock: P.whyBlock, whyShows: P.whyShows, whyTarget: P.whyTarget, whyKey: P.whyKey, whyReady: P.whyReady,
    whyBase: P.whyBase, whyRare: P.whyRare, whyQuiet: P.whyQuiet, ensureWhy: P.ensureWhy,
    whyProgressHtml: P.whyProgressHtml, loadWhy() { this.asked = (this.asked || 0) + 1; },
    effMode: P.effMode, dropWhy: P.dropWhy,
    ...over,
  });
  const b = mk();
  assert.equal(b.whyBlock(), null);
  assert.equal(b.whyTarget(), 1, 'the bet the range uses most: 1.1 combos against 0.7');
  assert.equal(mk({ actionFilter: 2 }).whyTarget(), 2, 'or the one picked on the tiles');
  assert.equal(mk({ actionFilter: 0 }).whyTarget(), 1, 'a picked check is not a bet');
  assert.equal(b.effMode(), 'why');
  assert.equal(mk({ player: 0 }).effMode(), 'strategy', "the other player's hands show as their range");
  assert.equal(mk({ mode: 'ev' }).effMode(), 'ev');
  // nothing to explain
  assert.equal(mk({ threeWay: true }).whyBlock(), null, 'three players have their own split (test_why_three.mjs)');
  assert.match(mk({ np: 4 }).whyBlock(), /two and three players only/);
  assert.match(mk({ view: { node_type: 'chance', actions: [] } }).whyBlock(), /Nobody acts/);
  const facing = mk({ view: { node_type: 'action', player: 0, actions: [{ label: 'Fold', kind: 'fold' }, { label: 'Call', kind: 'call' }], players: [{ hands: [] }, { hands: [] }] } });
  assert.equal(facing.whyBlock(), 'BB cannot bet or raise here, so there is no bet to explain.');
  assert.equal(facing.effMode(), 'strategy');
  // a lock changed and nothing was solved since: no reasons off the old solve
  assert.match(mk({ pendingLockEdits: 1 }).whyBlock(), /^A lock changed after this was solved.*Press RE-SOLVE first\.$/);
  assert.match(mk({ pendingLockEdits: 1, solveInfo: () => ({ label: 'RE-SOLVE', running: true }) }).whyBlock(), /^Solving again with your locks/);
  assert.equal(mk({ pendingLockEdits: 0 }).whyBlock(), null);
  // an answer belongs to one decision and one bet
  b.why = { key: b.whyKey() };
  assert.equal(b.whyReady(), true);
  b.actionFilter = 2;
  assert.equal(b.whyReady(), false, 'another bet picked: not this answer');
  b.actionFilter = null;
  b.path = [];
  assert.equal(b.whyReady(), false, 'another decision');
  // a range bet: the check is hardly played. The server is asked as ever (it
  // works the check out by itself) and the answer shows as ever
  {
    const rb = [{ combo: 'KhKd', reach: 1, strategy: [0.002, 0.9, 0.098, 0] }, { combo: 'AhKd', reach: 2, strategy: [0.01, 0.95, 0.04, 0] }];
    const view = { ...mk().view, players: [{ hands: [] }, { hands: rb }] };
    const r = mk({ view });
    assert.equal(r.whyBase(), 0);
    assert.deepEqual(r.whyRare().map(x => x.action), [0]);
    assert.equal(r.whyBlock(), null);
    // while it waits, the line under the grid says what is being worked out: no button
    r._whyAsk = { key: r.whyKey(), loading: true, done: 0, total: 0 };
    let html = r.whyProgressHtml();
    assert.ok(html.includes('CO checks only 0.7% of the time here, so first working out what a check would earn'), html);
    assert.ok(!/<button[^>]*class="btn/.test(html) && !/lock/i.test(html), html);
    r._whyAsk = { key: r.whyKey(), loading: true, done: 0, total: 40, line: true, rounds: 120 };
    assert.ok(r.whyProgressHtml().includes('120 rounds'));
    // then the split itself, with its bar
    r._whyAsk = { key: r.whyKey(), loading: true, done: 10, total: 40, line: false };
    html = r.whyProgressHtml();
    assert.ok(html.includes('Working out why CO bets 2') && html.includes('25%'), html);
    r._whyAsk = null;
    r.ensureWhy();
    assert.equal(r.asked, 1, 'the server is asked');
    r.why = { key: r.whyKey(), aside: true };
    assert.equal(r.whyReady(), true, 'and its answer is shown');
    // where both are played nothing is worked out on the side
    const ok = mk();
    assert.deepEqual(ok.whyRare(), []);
    ok._whyAsk = { key: ok.whyKey(), loading: true, done: 0, total: 0 };
    assert.ok(ok.whyProgressHtml().includes('Working out why CO bets 2'));
    // a bet the range hardly makes: nothing to explain, unless that size is picked
    const cb = [{ combo: 'KhKd', reach: 1, strategy: [0.97, 0.02, 0.01, 0] }, { combo: 'AhKd', reach: 2, strategy: [0.99, 0.01, 0, 0] }];
    const quiet = mk({ view: { ...mk().view, players: [{ hands: [] }, { hands: cb }] } });
    assert.equal(quiet.whyBlock(), 'CO bets only 1% of the time here, so there is no bet to explain. ' +
      "Click a bet's tile to see what it would gain and cost.");
    quiet.ensureWhy();
    assert.equal(quiet.asked, undefined);
    const picked = mk({ view: quiet.view, actionFilter: 1 });
    assert.equal(picked.whyBlock(), null);
    assert.deepEqual(picked.whyRare().map(x => x.action), [1]);
    picked.ensureWhy();
    assert.equal(picked.asked, 1);
  }
  // a refresh drops a finished answer and a failed request, not one in flight
  b._whyAsk = { key: 'x', loading: true };
  b.dropWhy();
  assert.equal(b.why, null);
  assert.ok(b._whyAsk, 'the server ends it by itself if anything changed');
  b._whyAsk = { key: 'x', loading: false, error: 'no' };
  b.dropWhy();
  assert.equal(b._whyAsk, null);
}

console.log('ok: WHY view');
