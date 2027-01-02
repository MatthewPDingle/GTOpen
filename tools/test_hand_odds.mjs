// My Hands, ODDS of one of the user's decisions (web/js/hand_odds.js): pot
// odds, equity, EQR and MDF of a bet faced, and how often a bluff has to get
// a fold, from the hand's own amounts and what the hands worker keeps.
import assert from 'node:assert/strict';
import { moneyAt, callOdds, freeOdds, mdfOf, bluffsOf, oddsOf, oddsNote, oddsLevel, lacksOdds, bareOdds, lacksCutEq, pct } from '../web/js/hand_odds.js';
import { timeline } from '../web/js/hand_words.js';

const near = (a, b, eps = 1e-9) => assert.ok(Math.abs(a - b) < eps, `${a} vs ${b}`);
const POS = ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'];

// The cutoff opens to 2, the big blind calls: 4.5 in the pot on 4♣3♠5♦. The
// big blind bets 1.4 and is called, then bets 5.1 into 7.3 on the J♠.
const hand = (extra = {}) => ({
  id: '73', bb: 0.1, n: 6, hero: 2, cards: ['Ad', '7d'], ante: 0, posts: [0, 0, 0, 0, 0.5, 1],
  seats: POS.map((pos, i) => ({ pos, stack: [205, 103, 114, 100, 70, 109][i] })),
  pre: [{ p: 0, a: 'fold' }, { p: 1, a: 'fold' }, { p: 2, a: 'raise', to: 2 }, { p: 3, a: 'fold' }, { p: 4, a: 'fold' }, { p: 5, a: 'call', to: 2 }],
  flop: [{ p: 5, a: 'bet', to: 1.4 }, { p: 2, a: 'call', to: 1.4 }],
  turn: [{ p: 5, a: 'bet', to: 5.1 }, { p: 2, a: 'fold' }],
  river: [], board: ['4c', '3s', '5d', 'Js'], odd: null, ...extra,
});
const FCR = [{ kind: 'fold', label: 'Fold', amount: 0 }, { kind: 'call', label: 'Call', amount: 5.1 }, { kind: 'raise', label: 'Raise 15.60', amount: 15.6 }];
// the turn decision as the worker keeps it: the fold gave up 0.4 bb
const turn = (extra = {}) => ({
  street: 1, board: ['4c', '3s', '5d', 'Js'], pot: 12.4, actions: FCR, freqs: [0.36, 0.6, 0.04], mine: [0, 0.99, 0.01], chosen: 0,
  evs: [0, 0.4, 0.3], loss: 0.4, eq: 0.34, folds: [null, null, null], why: { none: 'fold' }, whys: [], ...extra,
});

// ----- the money when the user acted -----
{
  const h = hand();
  assert.equal(timeline(h).length, 3);            // the open, the flop call, the turn fold
  const m = moneyAt(h, 2);
  near(m.pot, 12.4); near(m.call, 5.1); near(m.bet, 5.1); near(m.before, 7.3);
  assert.equal(m.who, 5); assert.equal(m.other, 5); assert.equal(m.raise, false);
  const fl = moneyAt(h, 1);
  near(fl.pot, 5.9); near(fl.call, 1.4); near(fl.before, 4.5);
  // before the flop the opener has the big blind to call
  near(moneyAt(h, 0).call, 1); near(moneyAt(h, 0).pot, 1.5);
  assert.equal(moneyAt(h, 9), null);
}

// ----- pot odds, equity and EQR close on what the call earns -----
{
  const m = moneyAt(hand(), 2), d = turn();
  const c = callOdds(d, m);
  near(c.odds, 5.1 / 17.5);
  near(c.total, 17.5);
  near(c.gain, 0.4);
  near(c.got, 5.5 / 17.5);
  near(c.eqr, 5.5 / 17.5 / 0.34);
  // what you get less what you need, of the pot with the call in it, is the gain
  near((c.got - c.odds) * c.total, c.gain);
  // nothing to call: no pot odds
  assert.equal(callOdds(turn({ actions: [{ kind: 'check' }, { kind: 'bet', amount: 5 }] }), { ...m, call: 0 }), null);
  // checked before the equity was kept: the pot odds stand alone
  const { eq, folds, ...old } = turn();
  assert.equal(lacksOdds(old), true);
  assert.equal(lacksOdds(d), false);
  assert.equal(lacksOdds({ street: 'pre', actions: FCR }), false);
  const o = callOdds(old, m);
  assert.equal(o.eq, null); assert.equal(o.eqr, null);
  near(o.got, 5.5 / 17.5);
  // a call the range hardly makes and the user did not make either: no value to read
  const rare = callOdds(turn({ freqs: [0.97, 0.02, 0.01] }), m);
  assert.equal(rare.gain, null); assert.equal(rare.eqr, null);
  near(rare.odds, 5.1 / 17.5);
  // the user's own such call was solved on: it counts
  near(callOdds(turn({ freqs: [0.97, 0.02, 0.01], chosen: 1 }), m).gain, 0.4);
}

// A payout or side payment changes what the pot is worth. Without what chips
// are worth (a check before `prices`) the relative price of Call remains
// available, including in an older check where Fold still had a nonzero
// offset. The pure chip benchmark is unchanged for WTA.
{
  const h = hand(), m = moneyAt(h, 2), d = turn({ evs: [1.32, 1.2, 1.45] });
  for (const spot of [{ icm: { payouts: [50, 50] } }, { side_gains: [[3, -3], [-3, 3]] }, { seven_deuce: { gain: 15, pay: 5 } }]) {
    const c = callOdds(d, m, spot);
    near(c.gain, -0.12);
    assert.equal(c.got, null);
    assert.equal(c.eqr, null);
    const { rows } = oddsOf(h, 2, d, spot);
    assert.ok(!rows.some(r => r.key === 'eqr'));
    assert.equal(rows.find(r => r.key === 'eq').mark, null);
    const net = rows.find(r => r.key === 'net');
    assert.match(net.text, /folding earns more/);
    assert.doesNotMatch(net.text, /%|of the pot/);
    assert.equal(net.value, '−0.12');
    // checking it again brings them, and with them EQR; not for a prize for 7-2
    const adds = { icm: 'the prizes', side_gains: 'the side game' }[Object.keys(spot)[0]];
    assert.equal(lacksOdds(d), false); assert.equal(lacksOdds(d, spot), !!adds);
    assert.equal(lacksOdds({ ...d, prices: null }, spot), false);
    assert.equal(oddsLevel(d), 95);
    assert.equal(oddsNote(d, oddsOf(h, 2, d, spot), { spot }), adds ? `ODDS does not count ${adds} yet: this hand was checked before it could. Press ODDS under the hand to work it out.` : '');
    assert.equal(oddsNote(d, oddsOf(h, 2, d, spot), { spot, canAdd: false }), '');
    const { eq, folds, ...old } = d;
    assert.equal(oddsLevel(old), 28);
    const note = oddsNote(old, oddsOf(h, 2, old, spot), { spot });
    assert.match(note, adds ? /^ODDS: your equity and EQR were not kept/ : /^ODDS: your equity was not kept/);
  }
  assert.deepEqual(callOdds(d, m, { icm: { payouts: [1] } }), callOdds(d, m));
  assert.equal(lacksOdds(d, { icm: { payouts: [1] } }), false);
}

// ----- the same sums with the prizes: what chips cost when they are lost, over what the
// pot they are in is worth. The call costs 5.4 and wins a pot worth 15.
{
  const h = hand(), m = moneyAt(h, 2), spot = { icm: { payouts: [50, 30, 20] } };
  const prices = { pot: 11, actions: [null, [5.4, 15], [15, 26]], faced: [5.6, 13] };
  const d = turn({ prices }), c = callOdds(d, m, spot);
  near(c.chips, 5.1 / 17.5); near(c.odds, 5.4 / 15);
  near(c.got, 5.8 / 15); near(c.eqr, 5.8 / 15 / 0.34);
  // they close as the chips do: what you get less what you need, of what the pot is worth
  near((c.got - c.odds) * 15, c.gain);
  const f = mdfOf(d, m);
  near(f.chips, 7.3 / 12.4); near(f.mdf, 1 - 5.6 / 13); assert.equal(f.paid, true);
  const { head, rows } = oddsOf(h, 2, d, spot), row = key => rows.find(r => r.key === key);
  assert.equal(head, 'BB bets 5.1 into 7.3 (70%)');
  assert.deepEqual(rows.map(r => [r.label, r.value]), [['Call needs', '36%'], ['Equity', '34%'], ['EQR', '114%'], ['call − fold', '+0.40'], ['MDF', '57%']]);
  assert.equal(row('odds').text, '5.1 to call ÷ (12.4 pot + 5.1 call) = 29% in chips, +7% for the prizes');
  assert.match(row('odds').tip, /risk premium/);
  assert.equal(row('eqr').text, '34% equity × 114% = 39% of the pot’s worth is what the call gets you');
  assert.equal(row('net').text, 'you get 38.7%, you need 36.0%: +2.7% of a pot worth 15 ICM bb, so calling earns more');
  assert.equal(row('mdf').text, '7.3 pot ÷ (7.3 + 5.1 bet) = 59% in chips, −2% for the prizes · the solve continues 64% of your range');
  // every bar is read against what it needs with the payouts
  for (const key of ['eq', 'eqr']) near(row(key).mark, 5.4 / 15);
  near(row('mdf').mark, 1 - 5.6 / 13);
  assert.deepEqual([row('eqr').over, row('mdf').over], [true, true]);
  assert.equal(lacksOdds(d, spot), false);
  assert.equal(oddsNote(d, oddsOf(h, 2, d, spot), { spot }), '');
  // a bounty takes the price down, and the prizes can leave it as it is
  const pko = { icm: { ...spot.icm, bounties: { seats: [5, 5], paid: 0.5 } } };
  const first = (prices, spot) => oddsOf(h, 2, turn({ prices: { ...prices, actions: [null, ...prices.actions] } }), spot).rows[0];
  assert.match(first({ actions: [[5.4, 24], null] }, pko).text, / = 29% in chips, −6% for the prizes$/);
  assert.match(first({ actions: [[5.1, 17.5], null] }, spot).text, / = 29% in chips, the same with the prizes$/);
  // a side game: 3 more for winning the pot, 3 less for losing it
  const side = oddsOf(h, 2, turn({ prices: { pot: 13.3, actions: [null, [5.1, 23.5], null], faced: [5.1, 18.4] } }), { side_gains: [[3, -3], [-3, 3]] }).rows;
  assert.equal(side[0].text, '5.1 to call ÷ (12.4 pot + 5.1 call) = 29% in chips, −7% for the side game');
  assert.doesNotMatch(side[0].tip, /risk premium/);
  assert.match(side.find(r => r.key === 'net').text, /% of a pot worth 23\.5 bb with the side game, so calling earns more$/);
  // no price for the bet faced (a third player acted after it): that sum alone stays in chips
  const part = oddsOf(h, 2, turn({ prices: { actions: prices.actions, faced: null } }), spot).rows;
  assert.deepEqual(part.map(r => r.label), ['Call needs', 'Equity', 'EQR', 'call − fold', 'Chip MDF']);
  assert.equal(part.at(-1).mark, null);
  // no betting left: split pots are all that moves EQR off 100%, and the row says so
  const last = hand({ turn: [{ p: 5, a: 'bet', to: 5.1 }, { p: 2, a: 'call', to: 5.1 }], river: [{ p: 5, a: 'bet', to: 10 }, { p: 2, a: 'fold' }], board: [...h.board, '2c'] });
  const river = (gain, spot) => oddsOf(last, 3, turn({ street: 2, board: last.board, pot: 27.5, actions: [FCR[0], { ...FCR[1], amount: 10 }], freqs: [0.5, 0.5], mine: [0, 1],
    evs: [0, gain], eq: 0.5, folds: [null, null], prices: { pot: 20, actions: [null, [10.5, 30]], faced: [10, 25] } }), spot).rows.find(r => r.key === 'eqr');
  assert.equal(river(6, spot).text, '50% equity × 110% = 55% of the pot’s worth, as a split is worth more than half');
  assert.equal(river(3, pko).text, '50% equity × 90% = 45% of the pot’s worth, as a split is worth less than half');
  assert.equal(river(4.5, spot).text, '50% equity × 100% = 50% of the pot’s worth is what the call gets you');
  // (rake takes its part too: then it is not the split alone)
  assert.match(river(3, { side_gains: [[3, -3], [-3, 3]], rake_pct: 5 }).text, /is what the call gets you$/);
  assert.match(river(6, spot).tip, /unless you often split the pot/);
}

// ----- MDF beside what the solve continues -----
{
  const f = mdfOf(turn(), moneyAt(hand(), 2));
  near(f.mdf, 7.3 / 12.4);
  near(f.defends, 0.64); near(f.calls, 0.6); near(f.raises, 0.04);
}

// ----- the block's rows and words -----
{
  const o = oddsOf(hand(), 2, turn());
  assert.equal(o.head, 'BB bets 5.1 into 7.3 (70%)');
  assert.equal(o.held, 'A♦7♦');
  assert.deepEqual(o.rows.map(r => r.key), ['odds', 'eq', 'eqr', 'net', 'mdf']);
  const by = Object.fromEntries(o.rows.map(r => [r.key, r]));
  assert.equal(by.odds.value, '29%');
  assert.equal(by.odds.text, '5.1 to call ÷ (12.4 pot + 5.1 call) · 2.4:1');
  assert.equal(by.eq.value, '34%');
  assert.equal(by.eq.text, 'A♦7♦ against what BB bets with, if no more chips went in');
  near(by.eq.mark, 5.1 / 17.5);
  assert.equal(by.eqr.value, '92%');
  assert.equal(by.eqr.text, '34% equity × 92% = 31% of the pot is what the call gets you');
  assert.equal(by.eqr.over, true);
  assert.equal(by.net.value, '+0.4');
  assert.equal(by.net.text, 'you get 31.4%, you need 29.1%: +2.3% of the 17.5 bb pot, so calling earns more');
  assert.equal(by.mdf.value, '59%');
  assert.equal(by.mdf.text, '7.3 pot ÷ (7.3 + 5.1 bet) · the solve continues 64% of your range');
  near(by.mdf.fill, 0.64); near(by.mdf.mark, 7.3 / 12.4);
  assert.equal(by.mdf.over, true);
  for (const r of o.rows) assert.ok(r.tip.length > 40, r.key);
  // a call that loses says so
  const bad = oddsOf(hand(), 2, turn({ evs: [0, -1.2, -2], eq: 0.3 }));
  const net = bad.rows.find(r => r.key === 'net');
  assert.equal(net.value, '−1.2');
  assert.match(net.text, /you get 22\.3%, you need 29\.1%: −6\.8% of the 17\.5 bb pot, so folding earns more/);
  assert.equal(bad.rows.find(r => r.key === 'eqr').over, false);
  // before the flop, and a decision with one action: nothing
  assert.equal(oddsOf(hand(), 0, { street: 'pre', actions: FCR }), null);
  assert.equal(oddsOf(hand(), 2, null), null);
  // an old hand: pot odds and MDF, and a note that names the button
  const { eq, folds, ...old } = turn();
  const then = oddsOf(hand(), 2, old);
  assert.deepEqual(then.rows.map(r => r.key), ['odds', 'net', 'mdf']);
  assert.equal(oddsNote(old, then), 'ODDS: your equity and EQR were not kept when this hand was checked. Press ODDS under the hand to add them.');
  assert.equal(oddsNote(old, then, { canAdd: false }), '');
  assert.equal(oddsNote(old, then, { whyToo: true }), '');
  assert.equal(oddsNote(turn(), o), '');
}

// ----- a bet bigger than the user can call counts as far as they can call -----
{
  // 20 behind on the turn: BB bets 50 into 7.3
  const h = hand({ seats: POS.map((pos, i) => ({ pos, stack: [205, 103, 23.4, 100, 70, 109][i] })), turn: [{ p: 5, a: 'bet', to: 50 }, { p: 2, a: 'call', to: 20, allin: true }] });
  const m = moneyAt(h, 2);
  near(m.call, 20); near(m.bet, 20); near(m.before, 7.3); near(m.pot, 27.3);
  near(callOdds(turn({ chosen: 1 }), m).odds, 20 / 47.3);
}

// ----- a raise faced -----
{
  // the user bets 3 into 4.5, BB raises to 10.5
  const h = hand({ flop: [{ p: 5, a: 'check' }, { p: 2, a: 'bet', to: 3 }, { p: 5, a: 'raise', to: 10.5 }, { p: 2, a: 'call', to: 10.5 }], turn: [], board: ['4c', '3s', '5d'] });
  const m = moneyAt(h, 2);
  near(m.pot, 18); near(m.call, 7.5); near(m.bet, 10.5); near(m.before, 7.5); near(m.mine, 3);
  assert.equal(m.raise, true); near(m.to, 10.5);
  const d = { street: 0, board: ['4c', '3s', '5d'], actions: [FCR[0], { kind: 'call', label: 'Call', amount: 10.5 }, { kind: 'raise', label: 'Raise 27', amount: 27 }], freqs: [0.3, 0.6, 0.1], mine: [0, 1, 0], chosen: 1, evs: [0, 2, 1], eq: 0.45, folds: [null, null, 0.5], whys: [] };
  const o = oddsOf(h, 2, d);
  // 7.5 over the call of 3, into 4.5 + 3 + 3
  assert.equal(o.head, 'BB raises to 10.5 (71%)'); near(m.share, 7.5 / 10.5);
  assert.equal(o.rows[0].text, '7.5 to call ÷ (18 pot + 7.5 call) · 2.4:1');
  assert.match(o.rows.find(r => r.key === 'eq').text, /against what BB raises with/);
  assert.match(o.rows.find(r => r.key === 'mdf').text, /^7\.5 pot ÷ \(7\.5 \+ 10\.5 raise\)/);
}

// ----- how often a bluff has to get a fold -----
{
  // checked to the user on the turn, 7.3 in the pot: they bet 5.5 with king high and no draw
  const line = { turn: [{ p: 5, a: 'check' }, { p: 2, a: 'bet', to: 5.5 }, { p: 5, a: 'fold' }] };
  const h = hand({ ...line, cards: ['Kd', 'Qh'] });
  const acts = [{ kind: 'check', label: 'Check', amount: 0 }, { kind: 'bet', label: 'Bet 2.41 (33%)', amount: 2.41 }, { kind: 'bet', label: 'Bet 5.50 (75%)', amount: 5.5 }];
  // the split of a bluff: nearly all of the gain is better hands folding
  const bluff = (base, target) => ({ base, target, river: false, closes: false, gain: 0.3, parts: [0, 0.1, 2.0, 0.1, 0, -1.5, -0.2, -0.2], who: [[], [], [[13, 2.0]], [], [], [[9, -1.5]], [], []] });
  const value = (base, target) => ({ base, target, river: false, closes: false, gain: 0.9, parts: [3.0, 0.4, 0, 0, -1.5, -0.6, -0.2, -0.2], who: [[[10, 3.0]], [], [], [], [], [], [], []] });
  const d = (extra = {}) => ({ street: 1, board: ['4c', '3s', '5d', 'Js'], pot: 7.3, actions: acts, freqs: [0.5, 0.2, 0.3], mine: [0.4, 0, 0.6], chosen: 2, evs: [1.0, 0.9, 1.3], loss: 0, eq: 0.3, folds: [null, 0.31, 0.52], why: bluff(0, 2), whys: [bluff(0, 2), bluff(1, 2)], ...extra });
  const m = moneyAt(h, 2);
  near(m.pot, 7.3); near(m.call, 0); assert.equal(m.other, 5);
  const own = bluffsOf(d(), m, h.cards);
  assert.equal(own.length, 1);
  assert.equal(own[0].a, 2); assert.equal(own[0].mine, true);
  near(own[0].risk, 5.5); near(own[0].needs, 5.5 / 12.8); near(own[0].folds, 0.52);
  // (with nothing to call the cards' equity and EQR come first: see below)
  const bluffRow = x => x.rows.find(r => r.key === 'bluff');
  const o = oddsOf(h, 2, d());
  assert.equal(o.head, 'BB checks to you, pot 7.3');
  const trophy = oddsOf(h, 2, d(), { icm: { payouts: [60, 40] } });
  assert.equal(trophy.head, 'BB checks to you, pot 7.3');
  assert.deepEqual(trophy.rows.map(r => r.key), ['eq', 'bluff']);
  assert.equal(bluffRow(trophy).label, 'Bluff (chips)');
  assert.equal(bluffRow(trophy).mark, null);
  assert.equal(bluffRow(trophy).over, null);
  {
    // the bet risks 6 of what the prizes are worth for a pot worth 13 with it in
    const paid = oddsOf(h, 2, d({ prices: { pot: 6.9, actions: [null, [2, 9], [6, 13]], faced: null } }), { icm: { payouts: [60, 40] } });
    assert.equal(paid.head, o.head);
    const r = bluffRow(paid);
    assert.deepEqual([r.label, r.value], ['Bluff needs', '46%']);
    assert.equal(r.text, 'your bet: 5.5 ÷ (5.5 + 7.3 pot) = 43% in chips, +3% for the prizes · the solve’s BB folds 52%');
    near(r.mark, 6 / 13); assert.equal(r.over, true);
  }
  assert.deepEqual(o.rows.map(r => r.key), ['eq', 'eqr', 'bluff']);
  assert.equal(bluffRow(o).label, 'Bluff needs');
  assert.equal(bluffRow(o).value, '43%');
  assert.equal(bluffRow(o).text, 'your bet: 5.5 ÷ (5.5 + 7.3 pot) folds · the solve’s BB folds 52%');
  assert.equal(bluffRow(o).over, true);
  near(bluffRow(o).fill, 0.52); near(bluffRow(o).mark, 5.5 / 12.8);
  // the user checked: the bluff the solve makes with their cards is the one shown
  const quiet = h2 => bluffsOf(d({ chosen: 0, why: bluff(0, 2), whys: [bluff(0, 1), bluff(0, 2)] }), m, h2.cards);
  const missed = quiet(h);
  assert.deepEqual(missed.map(b => [b.a, b.mine]), [[2, false]]);      // the small bet is not in the mix with these cards
  const text = bluffRow(oddsOf(h, 2, d({ chosen: 0, whys: [bluff(0, 1), bluff(0, 2)] }))).text;
  assert.equal(text, 'Bet 5.50 (75%): 5.5 ÷ (5.5 + 7.3 pot) folds · the solve’s BB folds 52%');
  // a value bet is no bluff
  assert.deepEqual(bluffsOf(d({ why: value(0, 2), whys: [value(0, 2)] }), m, h.cards), []);
  assert.deepEqual(oddsOf(h, 2, d({ why: value(0, 2), whys: [value(0, 2)] })).rows.map(r => r.key), ['eq', 'eqr']);
  // a bluff of another size the solve prefers, when the user's own bet was one: both, the user's first
  // (they bet 2.4, which the solve has as 2.41: their own row counts their own chips)
  const small = hand({ turn: [{ p: 5, a: 'check' }, { p: 2, a: 'bet', to: 2.4 }, { p: 5, a: 'fold' }], cards: ['Kd', 'Qh'] });
  const two = bluffsOf(d({ chosen: 1, mine: [0.1, 0, 0.9], evs: [1.0, 0.9, 1.3], why: bluff(0, 1), whys: [bluff(0, 1), bluff(1, 2)] }), moneyAt(small, 2), small.cards);
  assert.deepEqual(two.map(b => [b.a, b.mine]), [[1, true], [2, false]]);
  near(two[0].needs, 2.4 / (2.4 + 7.3)); near(two[1].needs, 5.5 / (5.5 + 7.3));
  // the solve bets its whole range: no check to compare the bet with, so no split.
  // King high with no draw, behind the other player's range, is a bluff all the same
  const range = d({ why: { none: 'range' }, whys: [bluff(1, 2)] });
  assert.deepEqual(bluffsOf(range, m, h.cards).map(b => [b.a, b.semi]), [[2, false]]);
  assert.deepEqual(bluffsOf(range, m, ['Ad', '7d']).map(b => [b.a, b.semi]), [[2, true]]);      // two gutshots
  assert.deepEqual(bluffsOf(range, m, ['Jd', 'Th']), []);                                       // top pair
  assert.deepEqual(bluffsOf({ ...range, eq: 0.62 }, m, h.cards), []);                           // ahead of the range
  // an old hand has no folds kept: the sum alone, and the note
  const { folds, eq, ...old } = d();
  const then = oddsOf(h, 2, old);
  assert.equal(then.rows[0].text, 'your bet: 5.5 ÷ (5.5 + 7.3 pot) folds');
  assert.equal(then.rows[0].fill, null);
  assert.equal(then.head, 'how often a bluff has to get a fold from BB');
  assert.equal(oddsOf(h, 2, old, { icm: { payouts: [60, 40] } }).head, 'bluffing against BB');
  assert.equal(oddsNote(old, then), 'ODDS: your equity and EQR and how often the other player folds were not kept when this hand was checked. Press ODDS under the hand to add them.');
  // a raise as a bluff risks what it adds to the user's own bet, to win the pot with the raise faced in it
  const r = hand({ flop: [{ p: 5, a: 'check' }, { p: 2, a: 'bet', to: 3 }, { p: 5, a: 'raise', to: 10.5 }, { p: 2, a: 'raise', to: 27 }], turn: [], board: ['4c', '3s', '5d'] });
  const racts = [FCR[0], { kind: 'call', label: 'Call', amount: 10.5 }, { kind: 'raise', label: 'Raise 27', amount: 27 }];
  const rd = { street: 0, board: ['4c', '3s', '5d'], actions: racts, freqs: [0.3, 0.6, 0.1], mine: [0, 0.5, 0.5], chosen: 2, evs: [0, 2, 2], eq: 0.3, folds: [null, null, 0.6], why: bluff(1, 2), whys: [bluff(1, 2)] };
  const rb = bluffsOf(rd, moneyAt(r, 2), r.cards);
  near(rb[0].risk, 24); near(rb[0].pot, 18); near(rb[0].needs, 24 / 42);
  // the user's own raise counts the chips they really put in, not the solve's nearest size for it
  // (Pan, 2026-12-19: a raise to 7.5 over a bet of 2 into 5.5 read "7.4 ÷ (7.4 + 7.5 pot)")
  near(moneyAt(r, 2).did, 24); near(moneyAt(r, 1).did, 3); near(moneyAt(hand(line), 1).did, 0);
  for (const tree of [26.7, 27.4]) {
    const acts = [FCR[0], racts[1], { kind: 'raise', label: `Raise ${tree}`, amount: tree }];
    const b = bluffsOf({ ...rd, actions: acts }, moneyAt(r, 2), r.cards);
    near(b[0].risk, 24); near(b[0].pot, 18); near(b[0].needs, 24 / 42);
  }
  // a raise the solve makes and the user did not keeps the solve's size
  const called = bluffsOf({ ...rd, chosen: 1, actions: [FCR[0], racts[1], { kind: 'raise', label: 'Raise 26.7', amount: 26.7 }] }, moneyAt(hand({ flop: [{ p: 5, a: 'check' }, { p: 2, a: 'bet', to: 3 }, { p: 5, a: 'raise', to: 10.5 }, { p: 2, a: 'call', to: 10.5 }], turn: [], board: ['4c', '3s', '5d'] }), 2), r.cards);
  near(called[0].risk, 23.7);
  // a draw's bluff says that it needs less: ace-seven has two gutshots here
  assert.match(bluffRow(oddsOf(hand(line), 2, d())).text, /BB folds 52% · less with a draw$/);
}

// ----- no bet to call: the cards' equity and EQR (Matt, 2027-01-01) -----
{
  // The button calls a 3-bet and has 9♦7♦ on A♦7♣8♥9♥. The small blind checks
  // the turn to them with 39.5 in the pot; the solve bets 70% with two pair.
  const seats = POS.map((pos, i) => ({ pos, stack: 100 }));
  const h = (extra = {}) => ({
    id: '88', bb: 1, n: 6, hero: 3, cards: ['9d', '7d'], ante: 0, posts: [0, 0, 0, 0, 0.5, 1], seats,
    pre: [{ p: 0, a: 'fold' }, { p: 1, a: 'fold' }, { p: 2, a: 'fold' }, { p: 3, a: 'raise', to: 2.5 }, { p: 4, a: 'raise', to: 11.5 }, { p: 5, a: 'fold' }, { p: 3, a: 'call', to: 11.5 }],
    flop: [{ p: 4, a: 'check' }, { p: 3, a: 'bet', to: 7.75 }, { p: 4, a: 'call', to: 7.75 }],
    turn: [{ p: 4, a: 'check' }, { p: 3, a: 'bet', to: 27.6 }, { p: 4, a: 'call', to: 27.6 }],
    river: [{ p: 4, a: 'check' }, { p: 3, a: 'check' }], board: ['Ad', '7c', '8h', '9h', '5h'], odd: null, ...extra,
  });
  const acts = [{ kind: 'check', label: 'Check', amount: 0 }, { kind: 'bet', label: 'Bet 27.64 (70%)', amount: 27.64 }];
  const d = (extra = {}) => ({ street: 1, board: ['Ad', '7c', '8h', '9h'], pot: 39.5, actions: acts, freqs: [0.4, 0.6], mine: [0.01, 0.99], chosen: 1, evs: [32.07, 32.87], loss: 0, eq: 0.8, folds: [null, 0.5], why: { none: 'x' }, whys: [], ...extra });
  const m = moneyAt(h(), 3);
  near(m.pot, 39.5); near(m.call, 0);
  assert.deepEqual(m.checked, [4]); assert.equal(m.last, true);
  const w = freeOdds(d(), m);
  // Browse's EQR for one hand: EV ÷ (equity × pot)
  near(w.ev, 32.87); near(w.got, 32.87 / 39.5); near(w.eqr, 32.87 / (0.8 * 39.5));
  assert.equal(w.best, 1);
  // facing a bet it is the call's sum, and that one has nothing to say here
  assert.equal(freeOdds(turn(), moneyAt(hand(), 2)), null);
  assert.equal(callOdds(d(), m), null);
  const o = oddsOf(h(), 3, d());
  assert.equal(o.free, true);
  assert.equal(o.head, 'SB checks to you, pot 39.5');
  assert.deepEqual(o.rows.map(r => [r.key, r.value]), [['eq', '80%'], ['eqr', '104%']]);
  assert.equal(o.rows[0].text, '9♦7♦ against what SB checks with, if no more chips went in');
  assert.equal(o.rows[0].mark, null);
  assert.equal(o.rows[1].text, '80% equity × 104% = 83% of the 39.5 pot: your bet earns 32.9 bb');
  // the bar is the share of the pot the cards get, the line their equity
  near(o.rows[1].fill, 32.87 / 39.5); near(o.rows[1].mark, 0.8); assert.equal(o.rows[1].over, true);
  assert.match(o.rows[1].tip, /no bet to call.*same EQR as in Browse/);
  assert.doesNotMatch(o.rows[1].tip, /rake/i);
  assert.match(oddsOf(h(), 3, d(), { rake_pct: 5 }).rows[1].tip, /Rake comes off it too\./);
  // the user checked where the solve bets: the solve's bet is named, not theirs
  assert.match(oddsOf(h(), 3, d({ chosen: 0 })).rows[1].text, /: Bet 27\.64 \(70%\) earns 32\.9 bb/);
  // a mix: the solve bets and checks these cards, so the user's own check is the one named
  assert.match(oddsOf(h(), 3, d({ chosen: 0, mine: [0.5, 0.5] })).rows[1].text, /: checking earns 32\.1 bb/);
  // a tree with no bet for the user has the check alone: it still says what the cards are worth
  const only = oddsOf(h(), 3, d({ actions: [acts[0]], freqs: [1], mine: [1], chosen: 0, evs: [30], folds: [null] }));
  assert.deepEqual(only.rows.map(r => [r.key, r.value]), [['eq', '80%'], ['eqr', '95%']]);
  // a bet the range hardly makes and the user did not make has no solved value: the check's counts
  const rare = freeOdds(d({ chosen: 0, freqs: [0.98, 0.02] }), m);
  assert.equal(rare.best, 0); near(rare.ev, 32.07);
  assert.match(oddsOf(h(), 3, d({ chosen: 0, freqs: [0.98, 0.02] })).rows[1].text, /: checking earns 32\.1 bb/);
  // first to act: nobody has checked, so it is everything the other player has
  const first = h({ hero: 4, cards: ['Ks', 'Kc'] });
  const fm = moneyAt(first, 3);
  assert.deepEqual(fm.checked, []); assert.equal(fm.last, false);
  const fo = oddsOf(first, 3, d({ chosen: 0, evs: [12, 11], eq: 0.4 }));
  assert.equal(fo.head, 'you are first to act, pot 39.5');
  assert.equal(fo.rows[0].text, 'K♠K♣ against every hand BTN has here, if no more chips went in');
  assert.equal(fo.rows[1].value, '76%'); assert.equal(fo.rows[1].over, false);
  // prizes or a side game: the equity alone, winning the pot is worth something else
  const prizes = { icm: { payouts: [60, 40] } };
  assert.deepEqual(oddsOf(h(), 3, d(), prizes).rows.map(r => r.key), ['eq']);
  // where the check kept what the pot is worth, EQR is the share of that
  const paid = d({ prices: { pot: 36, actions: [null, [30, 60]], faced: null }, evs: [27, 28.8] });
  near(freeOdds(paid, m, prizes).got, 0.8); near(freeOdds(paid, m, prizes).eqr, 1);
  const eqr = oddsOf(h(), 3, paid, prizes).rows[1];
  assert.equal(eqr.text, '80% equity × 100% = 80% of a pot worth 36 ICM bb: your bet earns 28.8');
  near(eqr.fill, 0.8); near(eqr.mark, 0.8);
  // a river check behind ends the hand: all of the equity, less rake, and the row says so
  const rd = extra => d({ street: 2, board: h().board, pot: 94.7, chosen: 0, mine: [1, 0], evs: [0.6 * 94.7 * 0.97, 40], eq: 0.6, ...extra });
  const rm = moneyAt(h(), 4);
  near(rm.pot, 94.7); assert.equal(rm.last, true); assert.equal(rm.street, 2);
  const shut = oddsOf(h(), 4, rd(), { rake_pct: 5 }).rows[1];
  assert.equal(shut.value, '97%');
  assert.equal(shut.text, '60% equity × 97% after rake = 58% of the 94.7 pot: checking earns 55.1 bb');
  assert.match(shut.tip, /the check ends the hand.*only because of rake: about 2\.8 bb of the 94\.7 bb pot goes to rake/);
  const free = oddsOf(h(), 4, rd({ evs: [0.6 * 94.7, 40] })).rows[1];
  assert.equal(free.value, '100%'); assert.doesNotMatch(free.text, /after rake/);
  assert.match(free.tip, /100%, less rake in a game that takes it/);
  // the solve bets the river with these cards: betting is still to come, whoever checked
  assert.doesNotMatch(oddsOf(h(), 4, rd({ evs: [55, 57], mine: [0, 1] }), { rake_pct: 5 }).rows[1].text, /after rake/);
  // first to act on the river a check does not end the hand
  const lead = h({ hero: 4, cards: ['Ks', 'Kc'] });
  assert.equal(moneyAt(lead, 5).last, false); assert.equal(moneyAt(lead, 5).street, 2);
  assert.doesNotMatch(oddsOf(lead, 5, rd(), { rake_pct: 5 }).rows[1].text, /after rake/);
  // checked before the equity was kept: no block, and a note that says how to add it
  const { eq, folds, ...old } = d();
  assert.equal(oddsOf(h(), 3, old), null);
  assert.equal(oddsNote(old, null), 'ODDS: your equity and EQR were not kept when this hand was checked. Press ODDS under the hand to add them.');
  assert.equal(oddsNote(old, null, { spot: { icm: { payouts: [60, 40] } } }), oddsNote(old, null));
  assert.equal(oddsNote(old, null, { spot: { seven_deuce: { gain: 15, pay: 5 } } }), 'ODDS: your equity was not kept when this hand was checked. Press ODDS under the hand to add it.');
  assert.equal(oddsNote(old, null, { canAdd: false }), '');
  assert.equal(oddsNote(d(), o), '');
  // an unpriced or missing decision still has nothing to say
  assert.equal(oddsNote(null, null), '');
}

// ----- no betting left after the call: EQR is 100% less rake, and says so -----
{
  // The big blind (100.5 left) shoves the river into 17.5; the cutoff covers.
  // With 3% rake 6.555 bb of the 218.5 bb pot goes, so 45% equity gets 97% of itself.
  const h = hand({ turn: [{ p: 5, a: 'bet', to: 5.1 }, { p: 2, a: 'call', to: 5.1 }], river: [{ p: 5, a: 'bet', to: 100.5, allin: true }, { p: 2, a: 'fold' }], board: ['4c', '3s', '5d', 'Js', '9h'] });
  const k = timeline(h).length - 1, m = moneyAt(h, k);
  near(m.pot, 118); near(m.call, 100.5); near(m.room, 100.5);
  const FC = [{ kind: 'fold', label: 'Fold', amount: 0 }, { kind: 'call', label: 'Call', amount: 100.5 }];
  const d = { street: 2, board: h.board, pot: 118, actions: FC, freqs: [0.6, 0.4], mine: [1, 0], chosen: 0, evs: [0, 0.45 * (218.5 - 6.555) - 100.5], loss: 0, eq: 0.45, folds: [null, null], why: { none: 'fold' }, whys: [] };
  const raked = { rake_pct: 3, rake_cap: 0 };
  const row = (hh, kk, dd, spot) => oddsOf(hh, kk, dd, spot).rows.find(r => r.key === 'eqr');
  const r = row(h, k, d, raked);
  assert.equal(r.value, '97%');
  assert.equal(r.text, '45% equity × 97% after rake = 44% of the pot is what the call gets you');
  assert.match(r.tip, /No betting is left after this call/);
  assert.match(r.tip, /only because of rake: about 6\.6 bb of the 219 bb pot goes to rake\.$/);
  // a river call with chips behind closes the betting just the same
  const small = hand({ ...h, river: [{ p: 5, a: 'bet', to: 10 }, { p: 2, a: 'fold' }] });
  const ks = timeline(small).length - 1;
  const ds = { ...d, actions: [FC[0], { ...FC[1], amount: 10 }], evs: [0, 0.45 * 37.5 * 0.97 - 10] };
  assert.match(row(small, ks, ds, raked).text, /× 97% after rake = /);
  // no rake in the game, or none that shows: the tip says why it is 100%, the sum is as ever
  const free = row(h, k, { ...d, evs: [0, 0.45 * 218.5 - 100.5] }, { rake_pct: 0 });
  assert.equal(free.value, '100%');
  assert.equal(free.text, '45% equity × 100% = 45% of the pot is what the call gets you');
  assert.match(free.tip, /No betting is left after this call.*100%, less rake in a game that takes it\.$/);
  assert.doesNotMatch(row(h, k, { ...d, evs: [0, 0.45 * 218.5 - 100.5] }, raked).text, /rake/);
  // an all-in call before the river is the same case
  const tu = hand({ turn: [{ p: 5, a: 'bet', to: 105.6, allin: true }, { p: 2, a: 'fold' }] });
  const kt = timeline(tu).length - 1, mt = moneyAt(tu, kt);
  near(mt.call, mt.room);
  const dt = { ...d, street: 1, board: tu.board, actions: [FC[0], { ...FC[1], amount: mt.call }], evs: [0, 0.45 * (mt.pot + mt.call) * 0.97 - mt.call] };
  assert.match(row(tu, kt, dt, raked).text, /× 97% after rake = /);
  // betting still to come: rake is one cause among others, and the words stay
  const open = row(hand(), 2, turn(), raked);
  assert.equal(open.text, '34% equity × 92% = 31% of the pot is what the call gets you');
  assert.match(open.tip, /betting still to come/);
}

// ----- a raise for more than the user has: every amount is the part they can call -----
{
  // The hijack (100 bb) 4-bets to 24, the cutoff (120 bb) calls: 49.5 in the
  // pot. They bet 12, the cutoff shoves 96; they have 64 left, so 76 of it
  // counts and 20 goes back.
  const h = hand({
    hero: 1, cards: ['Qc', 'Qd'], board: ['8s', '2h', 'Ah'],
    seats: POS.map((pos, i) => ({ pos, stack: [100, 100, 120, 100, 100, 100][i] })),
    pre: [{ p: 0, a: 'fold' }, { p: 1, a: 'raise', to: 2.5 }, { p: 2, a: 'raise', to: 8 }, { p: 3, a: 'fold' }, { p: 4, a: 'fold' }, { p: 5, a: 'fold' }, { p: 1, a: 'raise', to: 24 }, { p: 2, a: 'call', to: 24 }],
    flop: [{ p: 1, a: 'bet', to: 12 }, { p: 2, a: 'raise', to: 96, allin: true }, { p: 1, a: 'fold' }], turn: [],
  });
  const k = timeline(h).length - 1, m = moneyAt(h, k);
  near(m.call, 64); near(m.pot, 137.5); near(m.bet, 76); near(m.before, 61.5); near(m.to, 76); near(m.over, 20);
  // the line over ODDS and ODDS itself show the same pot and the same call
  const e = timeline(h)[k];
  near(e.potNow, m.pot); near(e.facing, m.call); near(e.side, m.over);
  const d = { street: 0, board: h.board, pot: 137.5, actions: [{ kind: 'fold', label: 'Fold', amount: 0 }, { kind: 'call', label: 'Call', amount: 76 }], freqs: [0.5, 0.5], mine: [0.77, 0.23], chosen: 0, evs: [0, -0.6], loss: 0, eq: 0.33, folds: [null, null], why: { none: 'fold' }, whys: [] };
  const o = oddsOf(h, k, d);
  // the raise is named as it was made, with what counts of it
  assert.equal(o.head, 'CO raises to 96 (114%, 76 effective)');
  assert.equal(o.rows[0].text, '64 to call ÷ (138 pot + 64 call) · 2.1:1');
  assert.equal(o.rows[0].value, pct(64 / 201.5));
  assert.match(o.rows.find(r => r.key === 'mdf').text, /^61\.5 pot ÷ \(61\.5 \+ 76 raise\)/);
  // a stack that covers the raise: nothing is left out, and the head says nothing more
  const deep = hand({ ...h, seats: h.seats.map((x, i) => ({ ...x, stack: i === 1 ? 150 : x.stack })) });
  near(moneyAt(deep, k).over, 0); near(moneyAt(deep, k).call, 84); near(moneyAt(deep, k).pot, 157.5);
  assert.equal(oddsOf(deep, k, d).head, 'CO raises to 96 (114%)');
  // a first bet for more than they have
  const lead = hand({ ...h, hero: 2, seats: h.seats.map((x, i) => ({ ...x, stack: [100, 120, 100, 100, 100, 100][i] })), flop: [{ p: 1, a: 'bet', to: 96, allin: true }, { p: 2, a: 'fold' }] });
  const kl = timeline(lead).length - 1;
  assert.equal(oddsOf(lead, kl, d).head, 'HJ bets 96 into 49.5 (194%, 76 effective)');
  near(moneyAt(lead, kl).pot, timeline(lead)[kl].potNow);
}

// ----- a decision the check did not reach: the sums that need no solve -----
{
  // the small blind opens, the big blind 3-bets, calls the 4-bet and has 96.6
  // left on 8♣5♠2♠ with 49.6 in the pot. The small blind bets 203, far more
  // than that, and the solve hardly makes that bet: the check ends there.
  const h = hand({
    hero: 5, cards: ['Th', 'Td'], seats: POS.map((pos, i) => ({ pos, stack: [100, 100, 100, 100, 227.2, 120.8][i] })),
    pre: [{ p: 0, a: 'fold' }, { p: 1, a: 'fold' }, { p: 2, a: 'fold' }, { p: 3, a: 'fold' }, { p: 4, a: 'raise', to: 3 }, { p: 5, a: 'raise', to: 9 }, { p: 4, a: 'raise', to: 24.2 }, { p: 5, a: 'call', to: 24.2 }],
    flop: [{ p: 4, a: 'bet', to: 203, allin: true }, { p: 5, a: 'fold' }], turn: [], board: ['8c', '5s', '2s'],
  });
  const es = timeline(h), k = es.length - 1;
  const cut = { street: 0, who: 'other', action: 'All-in 96.60', freq: 0.001, eq: 0.437 };
  const e = { ...es[k], d: null, cut };
  const m = moneyAt(h, k);
  near(m.call, 96.6); near(m.pot, 48.4 + 96.6); near(m.over, 106.4); assert.equal(m.players, 2); assert.equal(m.street, 0);
  const o = bareOdds(h, k, e);
  assert.equal(o.bare, true);
  for (const spot of [{ icm: { payouts: [60, 40] } }, { side_gains: [[3, -3], [-3, 3]] }, { seven_deuce: { gain: 15, pay: 5 } }]) {
    const { rows } = bareOdds(h, k, e, spot);
    assert.deepEqual(rows.map(r => r.label), ['Chip odds', 'Equity', 'Chip MDF']);
    assert.ok(rows.every(r => r.mark == null && r.over == null));
    assert.deepEqual(rows.map(r => r.value), o.rows.map(r => r.value));
  }
  // the check kept what chips are worth at the bet it ended at
  {
    const prices = { pot: 46, actions: [null, [110, 220]], faced: [108, 150] };
    const { rows } = bareOdds(h, k, { ...e, cut: { ...cut, prices } }, { icm: { payouts: [60, 40] } });
    assert.deepEqual(rows.map(r => [r.label, r.value]), [['Call needs', '50%'], ['Equity', '44%'], ['MDF', '28%']]);
    assert.equal(rows[0].text, '96.6 to call ÷ (145 pot + 96.6 call) = 40% in chips, +10% for the prizes');
    assert.equal(rows[2].text, '48.4 pot ÷ (48.4 + 96.6 bet) = 33% in chips, −5% for the prizes');
    near(rows[1].mark, 0.5);
  }
  assert.deepEqual(bareOdds(h, k, e, { icm: { payouts: [100] } }), o);
  // the bet is named as it was made, with the part of it that counts
  assert.equal(o.head, 'SB bets 203 into 48.4 (419%, 96.6 effective)');
  assert.deepEqual(o.rows.map(r => r.key), ['odds', 'eq', 'mdf']);
  assert.equal(o.rows[0].value, pct(96.6 / 241.6));
  assert.equal(o.rows[0].text, '96.6 to call ÷ (145 pot + 96.6 call) · 1.5:1');
  // the equity is against everything the other player has, and says so
  assert.equal(o.rows[1].value, '44%');
  near(o.rows[1].mark, 96.6 / 241.6);
  assert.equal(o.rows[1].text, 'T♥T♦ against every hand SB has here, not only those that bet');
  assert.match(o.rows[1].tip, /cannot say which hands make it/);
  // MDF is the sum alone: no solve to set beside it
  assert.equal(o.rows[2].text, '48.4 pot ÷ (48.4 + 96.6 bet)');
  assert.equal(o.rows[2].mark, null);
  // no EQR and no call − fold: they need a solve of what comes after
  assert.ok(!o.rows.some(r => r.key === 'eqr' || r.key === 'net'));
  assert.equal(lacksCutEq(h, k, e), false);

  // checked before the cut kept the equity: the pot odds and MDF stand, the button can add it
  const { eq, ...older } = cut;
  const then = { ...es[k], d: null, cut: older };
  assert.deepEqual(bareOdds(h, k, then).rows.map(r => r.key), ['odds', 'mdf']);
  assert.equal(lacksCutEq(h, k, then), true);
  // the solve does not bring these cards there: kept as null, nothing to add
  assert.deepEqual(bareOdds(h, k, { ...then, cut: { ...older, eq: null } }).rows.map(r => r.key), ['odds', 'mdf']);
  assert.equal(lacksCutEq(h, k, { ...then, cut: { ...older, eq: null } }), false);
  // an unchecked decision with no cut on it (the hand was not solved at all): the price alone
  assert.deepEqual(bareOdds(h, k, { ...es[k], d: null }).rows.map(r => r.key), ['odds', 'mdf']);
  assert.equal(lacksCutEq(h, k, { ...es[k], d: null }), false);
  // a cut on an earlier street is not about this bet
  assert.deepEqual(bareOdds(h, k, { ...es[k], d: null, cut: { ...cut, street: 1 } }).rows.map(r => r.key), ['odds', 'mdf']);
  // a checked decision has its own ODDS, and before the flop there are none
  assert.equal(bareOdds(h, k, { ...es[k], d: {} }), null);
  assert.equal(bareOdds(h, 0, { ...es[0], d: null }), null);
  assert.equal(bareOdds(h, k, null), null);

  // nothing to call: no block
  const lead = hand({ flop: [{ p: 5, a: 'check' }, { p: 2, a: 'check' }], turn: [], board: ['4c', '3s', '5d'] });
  const kl = timeline(lead).length - 1;
  assert.equal(bareOdds(lead, kl, { ...timeline(lead)[kl], d: null, cut }), null);

  // three players in: the price, but no MDF (it is a sum for two) and no equity
  const three = hand({
    pre: [{ p: 0, a: 'fold' }, { p: 1, a: 'fold' }, { p: 2, a: 'raise', to: 2 }, { p: 3, a: 'call', to: 2 }, { p: 4, a: 'fold' }, { p: 5, a: 'call', to: 2 }],
    flop: [{ p: 5, a: 'bet', to: 3 }, { p: 2, a: 'fold' }], turn: [], board: ['4c', '3s', '5d'],
  });
  const k3 = timeline(three).length - 1;
  const o3 = bareOdds(three, k3, { ...timeline(three)[k3], d: null, cut });
  assert.deepEqual(o3.rows.map(r => r.key), ['odds']);
  assert.equal(o3.rows[0].text, '3 to call ÷ (9.5 pot + 3 call) · 3.2:1');
}

assert.equal(pct(0.2914), '29%');
console.log('hand odds: ok');
