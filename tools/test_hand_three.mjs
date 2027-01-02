// My Hands, a flop that three players saw (web/js/hand_three.js): the job for
// the hands worker, what the list says about such a hand with the choice on
// and off, its odds and its WHY.
import assert from 'node:assert/strict';
import { readHand } from '../web/js/hand_history.js';
import { threeAt, threeOnFlop, threeJob, browseThree, spotOf, THREE_MENUS, THREE_LEVEL } from '../web/js/hand_three.js';
import { rowsOf, summaryOf } from '../web/js/my_hands.js';
import { moneyAt, mdfOf, bluffsOf, oddsOf, bareOdds } from '../web/js/hand_odds.js';
import { lacksWhy, oldRules, whyNote, leftOutNote, decisionWhys } from '../web/js/hand_why.js';
import { handPanel, whyLevel, WHY_LEVEL, THREE_WHY_LEVEL } from '../web/js/hand_panel.js';
import { timeline } from '../web/js/hand_words.js';
import { replayFrames } from '../web/js/hand_replay.js';
import { graded } from '../web/js/practice_deck.js';
import { GROUPS } from '../web/js/why.js';
import { waysHtml } from '../web/js/why_three.js';
import { NEEDS_SERVER_LEVEL } from '../web/js/version.js';

const near = (a, b, eps = 1e-9) => assert.ok(Math.abs(a - b) < eps, `${a} vs ${b}`);

// The button opens to 2.5, the small blind makes it 11, the big blind (the
// user) and the button call: 33 in the pot on 9♦8♦4♠. The small blind bets 12,
// both call; the turn is checked to the button, who bets 30, the small blind
// folds and the user calls; on the river the user checks and folds to a shove.
const POS = ['CO', 'BTN', 'SB', 'BB'];
const hand = (extra = {}) => ({
  id: 'h3', bb: 1, n: 4, hero: 3, cards: ['Td', '9s'], ante: 0, posts: [0, 0, 0.5, 1],
  seats: POS.map((pos, i) => ({ pos, stack: [100, 120, 100, 111][i] })),
  pre: [{ p: 0, a: 'fold' }, { p: 1, a: 'raise', to: 2.5 }, { p: 2, a: 'raise', to: 11 }, { p: 3, a: 'call', to: 11 }, { p: 1, a: 'call', to: 11 }],
  flop: [{ p: 2, a: 'bet', to: 12 }, { p: 3, a: 'call', to: 12 }, { p: 1, a: 'call', to: 12 }],
  turn: [{ p: 2, a: 'check' }, { p: 3, a: 'check' }, { p: 1, a: 'bet', to: 30 }, { p: 2, a: 'fold' }, { p: 3, a: 'call', to: 30 }],
  river: [{ p: 3, a: 'check' }, { p: 1, a: 'bet', to: 67, allin: true }, { p: 3, a: 'fold' }],
  board: ['9d', '8d', '4s', '2c', 'Kh'], ...extra,
});
const exp3 = { ranges: ['QQ+', 'TT-99,T9s', '99-22,AJs'], rake_pct: 5, rake_cap: 3 };
const preChecked = { decisions: [], cut: null, end: { kind: 'flop', three: true, held: [0, 0.2, 0.3, 0.4] } };

// ----- which hands have one -----
{
  const at = threeAt(hand());
  assert.deepEqual(at.seats, [2, 3, 1]);                    // first to act first
  near(at.flop.pot, 33);
  assert.equal(threeOnFlop(hand(), preChecked), true);
  assert.equal(threeOnFlop(hand(), null), false);
  assert.equal(threeOnFlop(hand(), { ...preChecked, cut: { street: 'pre' } }), false);
  assert.equal(threeOnFlop(hand(), { ...preChecked, end: { two: true } }), false);
  // no flop, a flop of two, the user not on it, somebody all-in before it
  assert.equal(threeAt(hand({ board: [] })), null);
  const two = hand(); two.pre[3] = { p: 3, a: 'fold' };
  assert.equal(threeAt(two), null);
  assert.equal(threeAt(hand({ hero: 0 })), null);
  assert.equal(threeAt(hand({ seats: POS.map(pos => ({ pos, stack: pos === 'SB' ? 11 : 100 })) })), null);
  // nothing for the user to decide after it
  assert.equal(threeOnFlop(hand({ flop: [{ p: 2, a: 'bet', to: 89, allin: true }], turn: [], river: [] }), preChecked), false);
}

// ----- the job -----
{
  const job = threeJob(hand(), exp3, { held: preChecked.end.held });
  assert.equal(job.id, 'h3');
  assert.equal(job.hero, 1);
  assert.equal(job.combo, 'Td9s');
  assert.equal(job.added, false);
  const { spot, menus } = job.three;
  assert.equal(spot.board, '9d8d4s');
  assert.deepEqual(spot.ranges, exp3.ranges);
  assert.equal(spot.starting_pot, 33);
  assert.deepEqual(spot.stacks, [89, 100, 109]);
  assert.deepEqual(spot.seats, ['SB', 'BB', 'BTN']);
  assert.equal(spot.rake_pct, 5);
  assert.equal(spot.allin_threshold, 67);
  assert.equal('icm' in spot, false);
  // the steps, up to the user's last decision
  assert.deepEqual(job.steps.slice(0, 4), [
    { kind: 'action', who: 0, action: 'bet', to: 12 }, { kind: 'action', who: 1, action: 'call' },
    { kind: 'action', who: 2, action: 'call' }, { kind: 'card', card: '2c' },
  ]);
  assert.deepEqual(job.steps.at(-1), { kind: 'action', who: 1, action: 'fold' });
  // a real size takes the nearest one's place, for the player who bet it
  assert.ok(menus.length > 3);
  for (const m of menus) assert.equal(m.sizes.length, 3);
  assert.equal(menus[0].sizes[0][0].bet, '36 75');       // the small blind's 12 into 33
  assert.equal(menus[0].sizes[1][0].bet, '33 75');
  assert.equal(menus[0].sizes[2][1].bet, '43');          // the button's 30 into 69
  assert.equal(menus[0].max_raises, 2);
  assert.equal(menus.at(-1).max_raises, 1);
  assert.equal(new Set(menus.map(m => JSON.stringify(m))).size, menus.length);
  // the ranges lack the user's cards: they are added
  const out = threeJob(hand(), exp3, { held: [0, 0, 0, 0.001] });
  assert.equal(out.added, true);
  assert.equal(out.three.spot.ranges[1], 'TT-99,T9s,Td9s:0.05');
  assert.equal(out.three.spot.ranges[0], 'QQ+');
  // (the seat the game has it at, when the game has more seats than the hand)
  assert.equal(threeJob(hand(), exp3, { held: [0, 0, 0, 0, 0, 0.4], offset: 2 }).added, false);
  // no decision after the flop: no job
  assert.equal(threeJob(hand({ flop: [{ p: 2, a: 'bet', to: 11 }], turn: [], river: [] }), exp3), null);

  assert.equal(spotOf(job), spot);
  const plain = { board: 'x' };
  assert.equal(spotOf({ spot: plain }), plain);
  assert.equal(spotOf(undefined), undefined);

  // OPEN IN BROWSE: one list a street, the three players' together, no wider than the check's
  const all = browseThree(job), used = browseThree(job, 2);
  assert.equal(all.length, menus.length);
  assert.equal(used.length, menus.length - 2);
  assert.equal(all[0].sizes[0].bet, '33 36 75');
  assert.equal(all[0].sizes[1].bet, '43 75');
  assert.equal(browseThree(job, 99).length, 1);
}

// ----- three-way ICM uses the played hand's stacks, including its antes -----
{
  const h = readHand(`PokerStars Hand #731: Tournament #12, Hold'em No Limit - Level I (500/1000)
Table '12 1' 3-max Seat #1 is the button
Seat 1: Button (12000 in chips)
Seat 2: Small (9990 in chips)
Seat 3: Big (9991 in chips)
Button: posts the ante 125
Small: posts the ante 125
Big: posts the ante 125
Small: posts small blind 500
Big: posts big blind 1000
*** HOLE CARDS ***
Dealt to Big [Td 9s]
Button: raises 1000 to 2000
Small: calls 1500
Big: calls 1000
*** FLOP *** [9d 8d 4s]
Small: checks
Big: checks
Button: checks`.split('\n'));
  assert.equal(h.odd, null);
  const icm = { payouts: [100, 60, 20], before_hand: [10.1, 10, 12] };
  const exp = { ranges: exp3.ranges, icm };
  const { spot } = threeJob(h, exp).three;
  assert.deepEqual(spot.seats, ['SB', 'BB', 'BTN']);
  assert.deepEqual(spot.icm.before_hand, [9.99, 9.991, 12]); // BB started one chip ahead of SB
  assert.deepEqual(icm.before_hand, [10.1, 10, 12]);
  assert.equal(spot.icm.behind, undefined);
  assert.equal(spot.starting_pot, 6.375);
  spot.stacks.forEach((s, i) => near(s, spot.icm.before_hand[i] - 2.125));

  // Rounding the pot and each stack separately could put more into the
  // pot than it contains, making the worker refuse the hand.
  for (const move of h.pre) move.to = 2.00006;
  const precise = threeJob(h, exp).three.spot;
  const put = precise.stacks.reduce((sum, s, i) => sum + precise.icm.before_hand[i] - s, 0);
  near(precise.starting_pot, 6.37518);
  near(put, precise.starting_pot);
  const legacy = threeJob(h, { ...exp, icm: { payouts: icm.payouts } }).three.spot;
  assert.equal(legacy.icm.before_hand, undefined);
  assert.equal(legacy.starting_pot, 6.3752);
}

// ----- a real raise takes the place of the raises of whoever made it -----
{
  const h = hand({ flop: [{ p: 2, a: 'bet', to: 11 }, { p: 3, a: 'raise', to: 33 }, { p: 1, a: 'fold' }, { p: 2, a: 'raise', to: 80 }, { p: 3, a: 'fold' }], turn: [], river: [], board: ['9d', '8d', '4s'] });
  const job = threeJob(h, exp3, { held: preChecked.end.held });
  for (const m of job.three.menus) {
    assert.equal(m.sizes[1][0].raise, '3.00x');
    assert.equal(m.sizes[0][0].raise, '2.42x');
    assert.ok(m.max_raises >= 2);
  }
  // 80 of the 89 that can be won, not all-in: the rule that would shove it is off
  assert.equal(job.three.spot.allin_threshold, 100);
}

// ----- the last menu is the one that costs the least -----
{
  const count = m => m.bet.join(' ').split(' ').length;
  THREE_MENUS.forEach((m, i) => { if (i) assert.ok(count(m) <= count(THREE_MENUS[i - 1]) && m.raises <= THREE_MENUS[i - 1].raises); });
  assert.ok(NEEDS_SERVER_LEVEL >= THREE_LEVEL);
}

// ----- the list: solved with the others, left to the button, or not at all -----
const FCR = [{ kind: 'fold', label: 'Fold', amount: 0 }, { kind: 'call', label: 'Call', amount: 12 }, { kind: 'raise', label: 'Raise 36.00', amount: 36 }];
const flopCall = (extra = {}) => ({
  street: 0, board: ['9d', '8d', '4s'], pot: 45, players: 3, actions: FCR, freqs: [0.4, 0.5, 0.1], mine: [0.1, 0.9, 0], chosen: 1,
  evs: [0, 2.2, 0.5], loss: 0, eq: 0.31, folds: [null, null, 0.3], whys: [], path: [0], ...extra,
});
const result = (extra = {}) => ({ ok: true, players: 3, menu: 0, decisions: [flopCall()], cut: null, ...extra });
{
  const job = threeJob(hand(), exp3, { held: preChecked.end.held });
  const doc = (jobs = { h3: job }, skips = {}) => ({ hands: [hand()], pre: { h3: preChecked }, jobs, skips });
  const row = (d, results, running, three) => rowsOf(d, results, running, three)[0];

  const on = row(doc(), {}, false, 'on');
  assert.equal(on.tag, 'flop not solved yet');
  assert.equal(on.waits, true);
  assert.equal(on.of3, true);
  assert.equal(row(doc(), {}, true, 'on').tag, 'flop being solved');
  assert.equal(summaryOf(doc(), rowsOf(doc(), {}, false, 'on')).waiting, 1);

  const off = row(doc(), {}, false, 'off');
  assert.equal(off.tag, 'preflop only');
  assert.match(off.why, /CHECK THIS FLOP/);
  assert.equal(off.waits, false);
  assert.equal(summaryOf(doc(), rowsOf(doc(), {}, false, 'off')).waiting, 0);
  // the button solves this one: it says so, another hand's run does not
  assert.equal(row(doc(), {}, 'h3', 'off').tag, 'flop being solved');
  assert.equal(row(doc(), {}, 'h9', 'off').tag, 'preflop only');

  // a session checked before flops of three were solved has no job for it
  const before = doc({}, { h3: '3 players saw the flop' });
  assert.equal(row(before, {}, false, 'on').waits, true);
  assert.equal(row(before, {}, false, 'on').tag, 'flop not solved yet');
  assert.equal(row(before, {}, false, 'off').tag, 'preflop only');
  // an older GTOpen program cannot solve it
  const old = row(before, {}, false, null);
  assert.equal(old.tag, 'preflop only');
  assert.equal(old.waits, false);
  assert.doesNotMatch(old.why, /CHECK THIS FLOP/);

  // solved: its decisions are graded whatever the choice says
  for (const three of ['on', 'off', null]) {
    const r = row(doc(), { h3: result() }, false, three);
    assert.equal(r.waits, false);
    assert.equal(r.tag, null);
    assert.equal(r.entries[1].d.players, 3);
  }
  // the bet the check stopped at is named by the seat that made it
  const cut = row(doc(), { h3: result({ cut: { street: 2, who: 'other', seat: 2, action: 'bet', freq: 0.01, size: 1, eq: 0.2 } }) }, false, 'on');
  assert.equal(cut.flop.cut.pos, 'BTN');
  assert.match(cut.why, /BTN/);
}

// ----- the odds with two players to beat -----
{
  const h = hand(), d = flopCall();
  const m = moneyAt(h, 1);
  assert.equal(m.players, 3);
  assert.equal(m.who, 2);
  assert.deepEqual(m.others, [1, 2]);
  near(m.call, 12); near(m.pot, 45);
  // a third player can defend too: no MDF
  assert.equal(mdfOf(d, m), null);
  const text = JSON.stringify(oddsOf(h, 1, d));
  assert.doesNotMatch(text, /MDF/);
  assert.match(text, /what SB bets with and what BTN has/);
  assert.doesNotMatch(text, /no betting left/);
  // (the button still has to answer the bet when the user has called it)
  assert.equal(m.behind, true);
  assert.equal(moneyAt(h, 3).behind, false);
  // on the turn the small blind has folded when the user calls: two are left
  const t = moneyAt(h, 3);
  assert.equal(t.players, 2);
  assert.equal(t.who, 1);
  assert.deepEqual(t.others, [1]);

  // the button bet into both of them, so there is no MDF for the user alone; a
  // bet on the river, with the small blind gone before it, has one
  assert.equal(t.into, 2);
  assert.equal(mdfOf(flopCall({ street: 1 }), t), null);
  assert.equal(moneyAt(h, 5).into, 1);
  near(mdfOf(flopCall({ street: 2 }), moneyAt(h, 5)).mdf, 129 / (129 + 58));

  // a bet of the user's own: with no pair it is a bluff under an even share of
  // the pot, a third here, and it has to get two folds
  const b = hand({ cards: ['Qc', 'Jh'], flop: [{ p: 2, a: 'check' }, { p: 3, a: 'bet', to: 11 }, { p: 1, a: 'fold' }, { p: 2, a: 'fold' }], turn: [], river: [], board: ['9d', '8d', '4s'] });
  const bet = eq => flopCall({ actions: [{ kind: 'check', label: 'Check', amount: 0 }, { kind: 'bet', label: 'Bet 11.00', amount: 11 }], freqs: [0.5, 0.5], mine: [0.5, 0.5], evs: [1, 1], pot: 33, eq, folds: [null, 0.3] });
  assert.equal(bluffsOf(bet(0.25), moneyAt(b, 1), b.cards).length, 1);
  assert.equal(bluffsOf(bet(0.4), moneyAt(b, 1), b.cards).length, 0);
  const said = JSON.stringify(oddsOf(b, 1, bet(0.25)));
  assert.match(said, /BTN and SB both fold 30%/);
  // (with nothing to call the cards' equity against both comes first, the
  // player behind named with the one who checked)
  assert.match(said, /"head":"SB checks to you, pot 33"/);
  assert.match(said, /against every hand BTN and SB have here/);
  // a hand checked before the equity was kept has the bluff alone, under its own heading
  const { eq: gone, ...older } = bet(0.25);
  assert.match(oddsOf(b, 1, older).head, /has to get folds from BTN and SB/);

  // on the river the last to answer closes the betting: less rake, all of the equity
  const end = hand({ hero: 1, cards: ['Td', '9s'], flop: ['check', 'check', 'check'].map((a, i) => ({ p: [2, 3, 1][i], a })), turn: ['check', 'check', 'check'].map((a, i) => ({ p: [2, 3, 1][i], a })),
    river: [{ p: 2, a: 'bet', to: 12 }, { p: 3, a: 'call', to: 12 }, { p: 1, a: 'call', to: 12 }] });
  const last = JSON.stringify(oddsOf(end, 4, { ...flopCall(), street: 2, pot: 57, evs: [0, 0.4 * 69 * 0.96 - 12, 0], eq: 0.4 }, { rake_pct: 5 }));
  assert.match(last, /after rake/);
  // The big blind has only six left. The button closes the action but plays
  // for the last twelve chips against the small blind alone.
  const short = structuredClone(end);
  short.seats[3].stack = 17;
  short.river[1] = { p: 3, a: 'call', to: 6, allin: true };
  const side = JSON.stringify(oddsOf(short, 4, { ...flopCall(), street: 2, pot: 51, evs: [0, 9, 0], eq: 0.4 }, { rake_pct: 5 }));
  assert.match(side, /side pot/);
  assert.doesNotMatch(side, /after rake|all of your equity/);
  // the same all-in on the flop: the betting still to come is what the tip is about
  const early = { ...short, flop: short.river, turn: [], river: [], board: short.board.slice(0, 3) };
  assert.equal(moneyAt(early, 2).sidePot, true);
  const flop = JSON.stringify(oddsOf(early, 2, { ...flopCall(), pot: 51, evs: [0, 9, 0], eq: 0.4 }, { rake_pct: 5 }));
  assert.match(flop, /betting still to come/);
  assert.doesNotMatch(flop, /side pot/);

  // a bet the solve hardly makes: the odds against everything both have there
  const e = rowsOf({ hands: [h], pre: { h3: preChecked }, jobs: { h3: threeJob(h, exp3, { held: preChecked.end.held }) }, skips: {} },
    { h3: { ok: true, players: 3, decisions: [], cut: { street: 0, who: 'other', seat: 0, action: 'bet', freq: 0.01, size: 0, eq: 0.27 } } }, false, 'on')[0].entries[1];
  const bare = JSON.stringify(bareOdds(h, 1, e));
  assert.match(bare, /27/);
  assert.match(bare, /BTN and SB have here/);
  assert.doesNotMatch(bare, /MDF/);
}

// ----- a flop checked before WHY was kept with three players: the button -----
{
  const d = flopCall();
  assert.equal(lacksWhy(d), true);
  assert.equal(whyLevel(d), THREE_WHY_LEVEL);
  assert.equal(whyLevel({ ...d, players: undefined }), WHY_LEVEL);
  assert.ok(NEEDS_SERVER_LEVEL >= THREE_WHY_LEVEL && THREE_WHY_LEVEL > THREE_LEVEL);
  assert.deepEqual(decisionWhys(d, hand().cards), []);
  assert.match(whyNote(d, true), /Press WHY under the hand to work it out/);
  assert.equal(whyNote(d, false), '', 'nothing is offered that the running server cannot do');
  assert.equal(leftOutNote(d), '');
}

// ----- WHY as the check keeps it: what the two others do, for the user's cards -----
// the seats by the solve's order: SB, BB (the user), BTN
const nameOf = p => ['SB', 'BB', 'BTN'][p];
const G = key => GROUPS.findIndex(g => g[0] === key);
const goes = (often, ev, base_ev, over = {}) =>
  ({ often, ev, base_ev, gain: often * (ev - base_ev), raised: 0, ahead: 0, ties: 0, folds_better: 0, kinds: [], ...over });
// (`reach` 0: the solve would not be here with these cards)
const split = (base, target, groups, parts) =>
  ({ base, target, groups, hands: [{ combo: 'Td9s', c1: 33, c2: 31, reach: 0, freq: 0.5, base_freq: 0.5, gain: parts.reduce((s, g) => s + g.gain, 0), groups: parts }] });
const FOUR = [{ folds: [0, 2], stays: [] }, { folds: [0], stays: [2] }, { folds: [2], stays: [0] }, { folds: [], stays: [0, 2] }];
const bets = split(0, 1, FOUR, [
  goes(0.5, 7, 5, { folds_better: 0.1, kinds: [[0, G('underpair'), 1], [2, G('ace_high'), 1]] }),
  goes(0.3, 4, 3, { ahead: 0.7, raised: 0.1, kinds: [[0, G('underpair'), 1], [2, G('top_pair'), 1]] }),
  goes(0.15, 3, 4, { ahead: 0.6, kinds: [[0, G('fd'), 1], [2, G('ace_high'), 1]] }),
  goes(0.05, 1, 2, { ahead: 0.4, kinds: [[0, G('fd'), 1], [2, G('top_pair'), 1]] }),
]);
const LEFT = [{ folds: [2], stays: [] }, { folds: [], stays: [2] }];
const raises = split(1, 2, LEFT, [goes(0.4, 10, 6), goes(0.6, 0, 6, { ahead: 0.3, kinds: [[2, G('set'), 1]] })]);
const overFold = split(0, 2, LEFT, [goes(0.4, 10, 0), goes(0.6, 0, 0, { ahead: 0.3 })]);
const CB = [{ kind: 'check', label: 'Check', amount: 0 }, { kind: 'bet', label: 'Bet 25.00', amount: 25 }];
const checked = flopCall({ pot: 33, actions: CB, freqs: [0.8, 0.2], mine: null, chosen: 0, evs: [4, 5.1], loss: 1.1, folds: [null, 0.5], why: null, whys: [bets] });
const raised = flopCall({ players: 2, freqs: [0.3, 0.5, 0.2], mine: [0, 1, 0], chosen: 2, evs: [0, 6, 4], loss: 2, why: null, whys: [overFold, raises] });
for (const d of [checked, raised]) assert.equal(lacksWhy(d) || oldRules(d) || !!whyNote(d) || !!leftOutNote(d), false);
{
  // the check was a mistake: the bet that beats it, by what SB and BTN do
  const [w, ...more] = decisionWhys(checked, hand().cards, nameOf);
  assert.equal(more.length, 0);
  assert.equal(w.head, 'Bet 25.00 is best, compared with your check');
  assert.equal(w.foot, 'Betting is better.');
  assert.equal(w.mine, false);
  assert.deepEqual(w.story.ways.map(x => x.label), ['Both fold', 'Heads-up with BTN', 'Heads-up with SB', 'Three-way']);
  near(w.story.net, 1.1);
  near(w.story.ev - w.story.base_ev, checked.evs[1] - checked.evs[0]);
}
{
  // two left: whether BTN folds or stays. The best action first, the fold after it
  const ws = decisionWhys(raised, hand().cards, nameOf);
  assert.deepEqual(ws.map(w => w.head), ['Call is best: your raise compared with a call', 'your raise compared with a fold']);
  assert.deepEqual(ws.map(w => w.foot), ['Calling is better.', 'Raising is better.']);
  assert.deepEqual(ws[0].story.ways.map(x => x.label), ['BTN folds', 'BTN stays']);
  assert.deepEqual(ws.map(w => +w.story.net.toFixed(6)), [-2, 4]);
}
{
  // a call nobody acts behind, made and not made: one way, and the words say so
  const call = split(0, 1, [{ folds: [], stays: [2] }], [goes(1, -1.5, 0, { ahead: 0.2, kinds: [[2, G('set'), 1]] })]);
  const river = chosen => flopCall({ street: 2, players: 2, actions: FCR.slice(0, 2), freqs: [0.6, 0.4], mine: null, chosen, evs: [0, -1.5], loss: chosen ? 1.5 : 0, folds: [null, null], why: null, whys: [call] });
  const [made] = decisionWhys(river(1), hand().cards, nameOf), [not] = decisionWhys(river(0), hand().cards, nameOf);
  assert.equal(made.head, 'Fold is best: your call compared with a fold');
  assert.equal(not.head, 'Call compared with your fold');
  for (const w of [made, not]) {
    assert.deepEqual(w.story.ways.map(x => x.label), ['Heads-up with BTN']);
    assert.equal(w.foot, 'Folding is better. Nobody is left to act behind you, so a call always goes this way.');
    // (one way: adding it up would only say the line again)
    assert.doesNotMatch(waysHtml(w.story, nameOf, w.verbs), /Together/);
  }
}
{
  // what the solve hardly does was never solved: said, and only by name
  const rare = (freqs, chosen, over = {}) => leftOutNote({ ...raised, whys: [], freqs, chosen, ...over });
  assert.equal(rare([0.5, 0.48, 0.02], 1), 'WHY leaves out Raise 36.00: the solve hardly ever makes this play here, so nobody was trained on what comes after it.');
  assert.match(rare([0.96, 0.03, 0.01], 0), /^WHY leaves out Call and Raise 36\.00: the solve hardly ever makes these plays here, .* after them\.$/);
  assert.equal(rare([0.02, 0.5, 0.48], 1), '', 'nothing is played behind a fold, so it needs no solve');
  assert.equal(rare([0.5, 0.48, 0.02], 2), '', 'the play of the user was solved on');
  assert.equal(rare([0.5, 0.48, 0.02], 2, { off: true }), '');
  assert.equal(rare([0.5, 0.48, 0.02], 1, { unpriced: true }), '', 'a spot too big for any WHY');
  assert.equal(rare([0.5, 0.48, 0.02], 1, { players: undefined }), '', 'two players have no such note');
}
{
  // the hand dealt again in practice, and answered another way: the raise it
  // was played with, which the solve hardly makes, is compared all the same
  const again = graded({ ...raised, freqs: [0.3, 0.68, 0.02] }, 1);
  assert.deepEqual(decisionWhys(again, hand().cards, nameOf).map(w => w.head), ['Raise 36.00 compared with your call']);
  assert.equal(leftOutNote(again), '');
  // (and a hand checked before WHY was kept says so whatever the answer)
  for (const i of [0, 1, 2]) assert.equal(lacksWhy(graded(flopCall(), i)), true);
}

// ----- the opened hand draws it: a block for each comparison -----
{
  // both check to the button, who bets 12; the small blind folds and the user raises to 36
  const h = hand({ flop: [{ p: 2, a: 'check' }, { p: 3, a: 'check' }, { p: 1, a: 'bet', to: 12 }, { p: 2, a: 'fold' }, { p: 3, a: 'raise', to: 36 }, { p: 1, a: 'call', to: 36 }], turn: [], river: [], board: ['9d', '8d', '4s'] });
  const entries = timeline(h), k = entries.findIndex(e => e.street === 0 && e.a === 'raise');
  const f = replayFrames(h).find(x => x.mine === k);
  const draw = (d, level = 99, fold = {}) => handPanel({ level: () => level, fold }).decision(h, f, { ...entries[k], d }, { what: 'x' });
  const p = draw(raised);
  assert.match(p.say, /MISTAKE · LOST 2\.0 bb/);
  assert.doesNotMatch(p.say, /WHY/);
  assert.equal(p.under.match(/class="ways"/g).length, 2);
  const text = p.under.replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ');
  // what BTN does after the raise, what the raise and the call make then
  assert.match(text, /Call is best: your raise compared with a call after the raise happens raise makes call makes adds BTN folds 40% 10\.00 6\.00 \+1\.60/);
  assert.match(text, /BTN stays 60% 0\.00 6\.00 −3\.60 Ahead 30% of the time\. BTN has sets\. Together 4\.00 6\.00 −2\.00 Calling is better\./);
  assert.doesNotMatch(text, /value|bluff/i);
  // folded to its band: the one number
  assert.match(draw(raised, 99, { why: true }).under.replace(/<[^>]*>/g, ' '), /raise − call\s+−2\.00/);
  // checked before WHY was kept: no block, and the button only where it works
  const before = flopCall({ players: 2, chosen: 2, loss: 1.7 });
  assert.equal(draw(before).under, '');
  assert.match(draw(before).say, /Press WHY under the hand to work it out/);
  assert.doesNotMatch(draw(before, THREE_WHY_LEVEL - 1).say, /WHY/);
}

// ----- SIZES on a river with two left: against the one who is still in -----
{
  const h = hand(), entries = timeline(h), k = entries.findIndex(e => e.street === 2 && e.a === 'check');
  const f = replayFrames(h).find(x => x.mine === k);
  const row = (to, allin, ev) => ({ to, allin, rare: false, ev, range: 50, does: [300, 700, 0] });
  const sizes = { pot: 129, stack: 67, you: 0, check: 40, rows: [row(32, false, 43), row(67, true, 41)], kinds: [], cells: [], own: [] };
  const d = flopCall({ street: 2, players: 2, pot: 129, actions: CB, freqs: [0.5, 0.5], mine: [0.5, 0.5], chosen: 0, evs: [40, 42], folds: [null, 0.3], why: null, whys: [], sizes });
  const { under } = handPanel({ level: () => 99, fold: {} }).decision(h, f, { ...entries[k], d }, { what: 'x' });
  assert.match(under, /SIZES<\/b><span class="ab">bet 25%: 3\.0 bb more than your check/);
  assert.match(under, /WHAT BTN FOLDS/);
}

console.log('hand three: ok');
