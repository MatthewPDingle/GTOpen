// My Hands, which hands a line of WHY means (web/js/hand_who.js): the kinds
// of hand, the draws apart, the shares and the chart, made from what the
// hands worker keeps on a decision.
import assert from 'node:assert/strict';
import { whoOf, whoAbout, whoCell, cellLabel, lacksWho, sharePct, oftenPct, bbSigned, replyVerb, WHO_ROWS } from '../web/js/hand_who.js';
import { decisionWhy, PARTS } from '../web/js/hand_why.js';
import { MADE_ORDER, DRAW_ORDER } from '../web/js/classify.js';
import { GROUPS, SAME_HAND } from '../web/js/why.js';

const kind = (made, draw = 'no_draw') => 8 * MADE_ORDER.indexOf(made) + DRAW_ORDER.indexOf(draw);
const near = (a, b, eps = 1e-9) => assert.ok(Math.abs(a - b) < eps, `${a} vs ${b}`);

// ----- the chart's cells -----
{
  // aces first, suited hands above the pairs: `chart_cell` in hands.rs
  assert.equal(cellLabel(0, 0), 'AA');
  assert.equal(whoCell(0, 0), 13 * 12 + 12);
  assert.equal(cellLabel(0, 1), 'AKs');
  assert.equal(whoCell(0, 1), 13 * 12 + 11);
  assert.equal(cellLabel(1, 0), 'AKo');
  assert.equal(whoCell(1, 0), 13 * 11 + 12);
  assert.equal(cellLabel(12, 12), '22');
  assert.equal(whoCell(12, 12), 0);
  assert.equal(cellLabel(7, 12), '72s');
  assert.equal(cellLabel(12, 7), '72o');
  assert.equal(whoCell(12, 7), 5);
}

// J♠T♣ on 8♠7♦J♥2♥, a bet against a check: the other player holds second
// pair (some with a flush draw), third pair, top pair on both sides of JT,
// and a set. Shares in hundredths of a percent, amounts in thousandths of a bb.
const opp = {
  kinds: [
    kind('second_pair'), 900, 0,
    kind('second_pair', 'fd'), 300, 0,
    kind('third_pair'), 1000, 0,
    kind('third_pair', 'gutshot'), 200, 0,
    kind('top_pair'), 400, 600,
    kind('set'), 0, 300,
    kind('no_made', 'fd'), 500, 0,
    kind('ace_high'), 5800, 0,
  ],
  // 88 a set and second pair hands, AJ top pair
  cells: [whoCell(6, 6), 300, whoCell(4, 6), 400, whoCell(0, 3), 600, whoCell(3, 0), 400],
};
const from = PARTS.map(() => []);
from[PARTS.indexOf('value')] = [
  [kind('second_pair'), 520, 810, kind('second_pair', 'fd'), 210, 300, kind('third_pair'), 150, 300, kind('third_pair', 'gutshot'), 90, 200, kind('top_pair'), 100, 400],
  [whoCell(4, 6), 320, whoCell(3, 0), 400],
];
from[PARTS.indexOf('pays')] = [[kind('top_pair'), -400, 600, kind('set'), -280, 90], [whoCell(0, 3), 600, whoCell(6, 6), 90]];
from[PARTS.indexOf('raised')] = [[kind('set'), -350, 210, kind('second_pair'), -20, 30], [whoCell(6, 6), 210]];
const d = { opp };
const w = { from };
const own = GROUPS.findIndex(g => g[0] === 'top_pair');

// ----- a line's kinds of hand -----
{
  const m = whoOf(d, w, PARTS.indexOf('value'), 'value', { own });
  // how much of the range is in the line
  near(m.share, 0.201);
  assert.equal(m.reply, 'calls');
  assert.deepEqual(m.rows.map(r => r.name), ['Second pair', 'Third pair', 'Weaker top pair']);
  const [second, third, top] = m.rows;
  near(second.amount, 0.73);
  near(second.share, 0.111);
  // 11.1% of the range calls out of the 12% that is second pair
  near(second.often, 0.111 / 0.12);
  // the ones with a draw apart from those without: every flush draw calls
  assert.deepEqual(second.subs.map(s => s.name), ['with a flush draw', 'no draw']);
  near(second.subs[0].often, 1);
  near(second.subs[1].often, 0.9);
  near(second.subs[1].amount, 0.52);
  assert.deepEqual(third.subs.map(s => s.name), ['with a gutshot', 'no draw']);
  near(third.subs[0].often, 1);
  near(third.subs[1].often, 0.3);
  // top pair: only the ones behind J♠T♣ count, and all of those call
  near(top.share, 0.04);
  near(top.often, 1);
  assert.deepEqual(top.subs, []);
  assert.equal(m.rest, null);
  // the chart: a cell's share of the range, and how much of it is in the line
  const at = (i, j) => m.cells[13 * i + j];
  assert.equal(m.cells.length, 169);
  assert.equal(at(4, 6).label, 'T8s');
  near(at(4, 6).held, 0.04);
  near(at(4, 6).part, 0.032);
  near(at(3, 0).part, 0.04);
  near(at(0, 3).part, 0);
  assert.equal(at(0, 0).held, 0);
  // a cell's height goes by its weight per combo beside the fullest cell's:
  // AJs is 6% of the range on 4 combos, T8s 4% on 4, the eights 3% on 6
  near(at(0, 3).tall, 1);
  near(at(4, 6).tall, 2 / 3);
  near(at(6, 6).tall, 1 / 3);
}

// ----- a cost: the better hands, and the hands that raise -----
{
  const m = whoOf(d, w, PARTS.indexOf('pays'), 'pays', { own });
  assert.deepEqual(m.rows.map(r => r.name), ['Better top pair', 'Sets']);
  near(m.rows[0].often, 1);
  near(m.rows[1].often, 0.3);
  const r = whoOf(d, w, PARTS.indexOf('raised'), 'raised', { own });
  assert.equal(r.reply, 'raises');
  assert.deepEqual(r.rows.map(x => x.name), ['Sets', 'Second pair']);
  near(r.rows[0].often, 0.7);
  // either side of the hand counts for a raise: all 12% of second pair
  near(r.rows[1].often, 0.003 / 0.12);
}

// ----- many kinds: the small ones go in one last row -----
{
  const kinds = ['sf', 'quads', 'boat', 'flush', 'straight', 'set', 'trips', 'two_pair', 'overpair'];
  const f = PARTS.map(() => []);
  f[0] = [kinds.flatMap((k, n) => [kind(k), n === 8 ? 5 : 100 + n, 100]), []];
  const m = whoOf({ opp: { kinds: kinds.flatMap(k => [kind(k), 100, 0]), cells: [] } }, { from: f }, 0, 'value');
  assert.equal(m.rows.length, WHO_ROWS);
  assert.equal(m.rest.kinds, 3);
  near(m.rest.amount, 0.1 + 0.101 + 0.005);
  near(m.rest.share, 0.03);
}

// ----- a call against a fold has no reply to count -----
{
  const m = whoOf(d, w, PARTS.indexOf('value'), 'value', { own, closes: true });
  assert.equal(m.reply, null);
  assert.equal(m.rows[0].often, null);
  assert.equal(whoAbout('value', { who: 'BB', closes: true }), 'what BB bets that you are ahead of');
}

// ----- a hand checked before the hands of a line were kept -----
{
  assert.equal(whoOf({}, { from }, 0, 'value'), null);
  assert.equal(whoOf(d, {}, 0, 'value'), null);
  assert.equal(whoOf(d, w, PARTS.indexOf('bluff'), 'bluff'), null);
  const parts = [1, 0, 0, 0, 0, -0.5, 0, 0], who = parts.map(() => []);
  assert.equal(lacksWho({ whys: [{ parts, who }] }), true);
  assert.equal(lacksWho({ whys: [{ parts, who, from }] }), false);
  assert.equal(lacksWho({ whys: [] }), false);
  assert.equal(lacksWho({ why: { parts, who } }), false);
}

// ----- the rows of the opened hand carry their hands -----
{
  const actions = [{ kind: 'check', label: 'Check', amount: 0 }, { kind: 'bet', label: 'Bet 8.40 (75%)', amount: 8.4 }];
  const parts = PARTS.map(p => ({ value: 1.07, pays: -0.68, raised: -0.37 }[p] || 0));
  const who = PARTS.map(() => []);
  const dd = { street: 1, board: ['8s', '7d', 'Jh', '2h'], pot: 11.2, actions, freqs: [0.5, 0.5], mine: [0.01, 0.99], chosen: 0, evs: [5, 5.02], opp };
  const split = { base: 0, target: 1, river: false, closes: false, gain: 0.02, parts, who, from };
  const view = decisionWhy(dd, ['Js', 'Tc'], split);
  assert.deepEqual(view.rows.map(r => r.part), ['value', 'pays', 'raised']);
  assert.equal(view.rows[0].from.rows[2].name, 'Weaker top pair');
  assert.equal(view.rows[1].from.rows[0].name, 'Better top pair');
  assert.equal(view.closes, false);
  // without the hands the rows still show
  const old = decisionWhy({ ...dd, opp: undefined }, ['Js', 'Tc'], { ...split, from: undefined });
  assert.equal(old.rows[0].from, null);
}

// ----- the same hand in other suits -----
{
  // A♠K♦ calls a bet: the other player's AK is level with it, a kind of its
  // own (no better or weaker ace high), and the call's Chops line is all it
  const ak = GROUPS.findIndex(g => g[0] === 'ace_high');
  const d2 = { opp: { kinds: [kind('ace_high'), 1500, 2500, SAME_HAND, 800, 0, kind('top_pair'), 0, 5200], cells: [whoCell(1, 0), 600, whoCell(0, 1), 200] } };
  const from2 = PARTS.map(() => []);
  from2[PARTS.indexOf('split')] = [[SAME_HAND, 120, 800], [whoCell(1, 0), 600, whoCell(0, 1), 200]];
  from2[PARTS.indexOf('pays')] = [[kind('top_pair'), -900, 5200, SAME_HAND, -30, 800], []];
  const m = whoOf(d2, { from: from2 }, PARTS.indexOf('split'), 'split', { own: ak, closes: true });
  assert.equal(m.rows.length, 1);
  assert.equal(m.rows[0].name, 'The same hand');
  assert.deepEqual(m.rows[0].subs, []);
  near(m.rows[0].amount, 0.12);
  near(m.share, 0.08);
  assert.equal(m.reply, null);
  // in a line about hands that are ahead it still counts whole
  const pays = whoOf(d2, { from: from2 }, PARTS.indexOf('pays'), 'pays', { own: ak });
  const same = pays.rows.find(r => r.name === 'The same hand');
  near(same.often, 1);
  assert.equal(whoAbout('split', { who: 'BTN', closes: true }), 'what BTN bets that you split the pot with');
}

// ----- a call line that raises feed too -----
{
  // a set bets: top pair calls, combo draws raise, and both are value
  const d3 = { opp: { kinds: [kind('top_pair'), 3000, 0, kind('no_made', 'combo'), 500, 0], cells: [] } };
  const from3 = PARTS.map(() => []);
  from3[PARTS.indexOf('value')] = [[kind('top_pair'), 900, 2400, kind('no_made', 'combo'), 400, 500], [], 500];
  const v = whoOf(d3, { from: from3 }, PARTS.indexOf('value'), 'value');
  assert.equal(v.reply, 'calls or raises');
  assert.equal(replyVerb(v.reply), 'call or raise');
  assert.equal(whoAbout('value', { who: 'BB', reply: v.reply }), 'what BB calls or raises with that you are ahead of');
  assert.equal(replyVerb('folds'), 'fold');
  // hardly any raises: the line stays about calls
  from3[PARTS.indexOf('value')][2] = 20;
  assert.equal(whoOf(d3, { from: from3 }, PARTS.indexOf('value'), 'value').reply, 'calls');
  // a fold line never counts them
  from3[PARTS.indexOf('bluff')] = [[kind('top_pair'), 300, 600], [], 0];
  assert.equal(whoOf(d3, { from: from3 }, PARTS.indexOf('bluff'), 'bluff').reply, 'folds');
}

// ----- the words -----
{
  assert.equal(whoAbout('value', { who: 'BB' }), 'what BB calls with that you are ahead of');
  assert.equal(whoAbout('lost', { who: 'BB', base: 'check' }), 'what BB folds that would have paid you more after a check');
  assert.equal(whoAbout('bloat', { who: 'BB' }), 'what BB calls with that you are ahead of, where the bigger pot costs you later');
  assert.equal(whoAbout('bloat', { who: 'BB', cost: 'less' }), 'what BB calls with that you are ahead of, that would have paid you more after a check');
  assert.equal(sharePct(0.214), '21%');
  assert.equal(sharePct(0.034), '3.4%');
  assert.equal(sharePct(0.0004), '<0.1%');
  assert.equal(sharePct(0), '0%');
  assert.equal(oftenPct(1), 'all');
  assert.equal(oftenPct(0.93), '93%');
  assert.equal(oftenPct(0.001), 'none');
  assert.equal(oftenPct(null), '');
  assert.equal(bbSigned(0.524), '+0.52');
  assert.equal(bbSigned(-0.1), '−0.10');
  assert.equal(bbSigned(0.004), '0.00');
  assert.equal(bbSigned(-0.004), '0.00');
}

console.log('hand_who: ok');
