// Browse's WHY view (web/js/why.js): from the server's split of "bet minus
// check" to the reason colours of a cell, one line per kind of hand, and the
// words. Plus the Browse side: which bet is explained and when there is none.
import assert from 'node:assert/strict';
import { GAINS, COSTS, GROUPS, WHY_COLORS, storyGroup, classLabel, readWhy, combine, sharesOf, mainOf,
  whoNames, listOf, partText, storyOf, handTypeRows, rangeStory, cellStory, popRows, popFoot, verbsOf,
  netOf, comboStories, roughNote }
  from '../web/js/why.js';
import { classify } from '../web/js/classify.js';
import { cardFromString } from '../web/js/cards.js';
import { Browser } from '../web/js/browse.js';

const near = (a, b, msg) => assert.ok(Math.abs(a - b) < 1e-9, `${msg || ''}: ${a} vs ${b}`);
const G = key => GROUPS.findIndex(g => g[0] === key);
const cards = s => s.match(/../g).map(cardFromString);

// ----- every reason has a colour; red is never beside orange -----
assert.deepEqual(Object.keys(WHY_COLORS).sort(), [...GAINS].sort());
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
  near(s.value + s.bluff + s.denial + s.draw, 1);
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
  // the same kind of hand as the hero's: weaker when it pays, better when it folds or calls ahead
  assert.deepEqual(whoNames(who, 'value', { own: G('top_pair') }), ['weaker top pair', 'second pair']);
  const b = { bluff: new Map([[G('ace_high'), 1]]), pays: new Map([[G('ace_high'), -1]]), raised: new Map([[G('ace_high'), -1]]) };
  assert.deepEqual(whoNames(b, 'bluff', { own: G('ace_high') }), ['better ace high']);
  assert.deepEqual(whoNames(b, 'pays', { own: G('ace_high') }), ['better ace high']);
  assert.deepEqual(whoNames(b, 'raised', { own: G('ace_high') }), ['ace high'], 'a raise can come from either side');
  assert.deepEqual(whoNames({ value: new Map([[G('no_made'), 1]]) }, 'value'), ['air']);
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
assert.equal(partText('draw', []), 'a bigger pot for when it hits');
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
  assert.deepEqual(over.gains, [{ part: 'value', text: 'called by top pair' }], 'a small second reason is not named');
  assert.deepEqual(over.cost, { part: 'raised', text: 'raised by sets' });
  assert.equal(under.quiet, true, 'mostly checks');
  assert.deepEqual(under.cost, { part: 'pays', text: 'called by better: top pair' });
  assert.deepEqual(nothing.gains.map(g => g.part), ['bluff', 'denial'], 'two reasons, the bigger first');
  assert.equal(nothing.gains[1].text, 'folds out weaker air before a free card');
  near(nothing.shares.value + nothing.shares.bluff + nothing.shares.denial + nothing.shares.draw, 1);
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
  assert.equal(popFoot(kk, 'KK', v), 'Gains and costs cancel: betting and checking earn KK the same, so it does both.');
  const tt = combine(readWhy(reply([hand('ThTd', 1, 1, { value: 2, raised: -0.5 })])).hands);
  assert.equal(popFoot(tt, 'TT', v), 'The gains are bigger than the costs, so TT always bets.');
  const low = combine(readWhy(reply([hand('3h3d', 1, 0, { value: 0.2, pays: -1 })])).hands);
  assert.equal(popFoot(low, '33', v), 'The costs are bigger than the gains, so 33 checks.');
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

// ----- a line the range hardly plays is marked as rough -----
{
  const v = verbsOf({ label: 'Bet 3.38 (75%)', kind: 'bet' }, { label: 'Check', kind: 'check' });
  const h = [hand('KhKd', 1, 1, { value: 1 })];
  // an older server does not say: nothing is marked
  const old = readWhy(reply(h));
  assert.equal(old.baseSolved, true); assert.equal(old.targetSolved, true);
  assert.equal(roughNote(old, 'BTN', v), null);
  assert.equal(roughNote(readWhy({ ...reply(h), base_share: 0.4, target_share: 0.6, base_solved: true, target_solved: true }), 'BTN', v), null);
  // a range bet: the check is hardly played
  const rb = roughNote(readWhy({ ...reply(h), base_share: 0.003, target_share: 0.997, base_solved: false, target_solved: true }), 'BTN', v);
  assert.equal(rb.short, 'rough: BTN hardly ever checks');
  assert.ok(rb.tip.startsWith('BTN checks only 0.3% of the time here, so the solve never worked out the play after a check.'), rb.tip);
  assert.ok(rb.tip.includes('give check 10%'), 'it says how to get exact numbers');
  assert.ok(!rb.tip.includes('"'), 'the tip goes into an attribute');
  // a size that is hardly used
  const rs = roughNote(readWhy({ ...reply(h), base_share: 0.7, target_share: 0.02, base_solved: true, target_solved: false }), 'BB', v);
  assert.equal(rs.short, 'rough: BB hardly ever bets this size');
  assert.ok(rs.tip.startsWith('BB bets this size only 2% of the time here'), rs.tip);
  assert.ok(rs.tip.includes('give this bet 10%'));
  const never = roughNote(readWhy({ ...reply(h), base_share: 0, target_share: 1, base_solved: false, target_solved: true }), 'BTN', v);
  assert.ok(never.tip.startsWith('BTN checks almost never here'), never.tip);
  // a raise compared with a call
  const r = verbsOf({ label: 'Raise 12 (60%)', kind: 'raise' }, { label: 'Call 4', kind: 'call' });
  assert.equal(roughNote(readWhy({ ...reply(h), base_share: 0.01, target_share: 0.5, base_solved: false, target_solved: true }), 'BB', r).short,
    'rough: BB hardly ever calls');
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
  assert.match(mk({ threeWay: true }).whyBlock(), /two-player/);
  assert.match(mk({ view: { node_type: 'chance', actions: [] } }).whyBlock(), /Nobody acts/);
  const facing = mk({ view: { node_type: 'action', player: 0, actions: [{ label: 'Fold', kind: 'fold' }, { label: 'Call', kind: 'call' }], players: [{ hands: [] }, { hands: [] }] } });
  assert.equal(facing.whyBlock(), 'BB cannot bet or raise here, so there is no bet to explain.');
  assert.equal(facing.effMode(), 'strategy');
  // an answer belongs to one decision and one bet
  b.why = { key: b.whyKey() };
  assert.equal(b.whyReady(), true);
  b.actionFilter = 2;
  assert.equal(b.whyReady(), false, 'another bet picked: not this answer');
  b.actionFilter = null;
  b.path = [];
  assert.equal(b.whyReady(), false, 'another decision');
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
