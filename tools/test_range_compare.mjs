// Browse's COMPARE tab (web/js/range_compare.js): the ranges side by side.
// Its four top numbers are the ones of the cards beside the equity graph, and
// its equity buckets are the FILTERS tab's, so the test holds them to both.
import assert from 'node:assert/strict';
import { rangeStats, bucketShares, compareRows, BUCKETS } from '../web/js/range_compare.js';
import { classify, EQA_LABELS, eqaKey } from '../web/js/classify.js';
import { Browser } from '../web/js/browse.js';
import { cardFromString } from '../web/js/cards.js';

const near = (a, b, msg) => assert.ok(Math.abs(a - b) < 1e-9, `${msg}: ${a} vs ${b}`);
const hand = (reach, ev, eq, valid) => ({ reach, ev, eq, valid });

// ---- the bucket edges: the lower edge belongs to the bucket ----
assert.deepEqual(BUCKETS, ['eqa_90', 'eqa_80', 'eqa_70', 'eqa_60', 'eqa_50', 'eqa_25', 'eqa_0']);
for (const [eq, key] of [[1, 'eqa_90'], [0.9, 'eqa_90'], [0.8999, 'eqa_80'], [0.8, 'eqa_80'],
  [0.7, 'eqa_70'], [0.6, 'eqa_60'], [0.5, 'eqa_50'], [0.4999, 'eqa_25'], [0.25, 'eqa_25'],
  [0.2499, 'eqa_0'], [0, 'eqa_0']]) {
  assert.equal(eqaKey(eq), key, `equity ${eq}`);
}
{
  // the FILTERS tab's bucket of a hand is the same rule
  const board = ['Ts', '8s', '6s'].map(cardFromString);
  for (const eq of [0.05, 0.3, 0.55, 0.65, 0.75, 0.85, 0.95]) {
    assert.equal(classify(board, cardFromString('Ah'), cardFromString('Kd'), eq).eqa, eqaKey(eq));
  }
  assert.equal(classify(board, cardFromString('Ah'), cardFromString('Kd'), null).eqa, null);
}

// ---- one range in four numbers ----
{
  // EV and equity weight a hand by reach x valid, combos by reach alone
  const hands = [hand(1, 10, 0.8, 0.5), hand(3, 2, 0.4, 1)];
  const s = rangeStats(hands, 10);
  near(s.combos, 4, 'combos');
  near(s.ev, (10 * 0.5 + 2 * 3) / 3.5, 'EV');
  near(s.eq, (0.8 * 0.5 + 0.4 * 3) / 3.5, 'equity');
  near(s.eqr, s.ev / (s.eq * 10), 'EQR');
  // no `valid` from the server: a plain reach weight
  near(rangeStats([hand(1, 4, 0.5), hand(1, 6, 0.7)], 10).ev, 5, 'no valid');
  // nothing to work out is null, never NaN
  assert.deepEqual(rangeStats([], 10), { combos: 0, ev: null, eq: null, eqr: null });
  assert.equal(rangeStats([hand(1, null, 0.5)], 10).eqr, null, 'no EV: no EQR');
  assert.equal(rangeStats([hand(1, 3, 0.5)], 0).eqr, null, 'no pot: no EQR');
}
{
  // the cards beside the equity graph print these same numbers
  const hands = [[hand(2, 3, 0.45, 0.9), hand(1, 1, 0.2, 1)], [hand(4, 4, 0.6, 0.8)]];
  const el = { classList: { toggle() {} }, innerHTML: '' };
  Browser.prototype.renderEqStats.call({
    els: { eqStats: el }, view: { pot: 6, players: hands.map(h => ({ hands: h })) }, np: 2,
    everyPlayer: () => [0, 1], posLabel: p => ['BB', 'BTN'][p], compared: () => null,
    eqrTerms: Browser.prototype.eqrTerms,
  });
  const s = rangeStats(hands[0], 6);
  assert.ok(el.innerHTML.includes(`${(s.eq * 100).toFixed(1)}%`), 'the card shows the equity');
  assert.ok(el.innerHTML.includes(`${Math.round(s.eqr * 100)}%`), 'and the EQR');
  assert.ok(el.innerHTML.includes(`>${s.combos.toFixed(1)}<`), 'and the combos');
}
{
  // Prize changes can be negative and are not shares of a chip pot.
  const hands = [[hand(1, -0.12, 0.45, 1)], [hand(1, 0, 0.55, 1)]];
  const { top } = compareRows(hands, null);
  assert.deepEqual(top[1].vals, [-0.12, 0]);
  assert.deepEqual(top[1].fill, [0, 0]);
  assert.equal(top[1].top, -1);
  assert.deepEqual(top[3].vals, [null, null]);
  const el = { classList: { toggle() {} }, innerHTML: '' };
  const b = {
    els: { eqStats: el }, view: { pot: 10, players: hands.map(h => ({ hands: h })) }, np: 2,
    currentSpot: () => ({ icm: { payouts: [50, 50] } }), everyPlayer: () => [0, 1], posLabel: p => ['BB', 'BTN'][p], compared: () => null,
    eqrTerms: Browser.prototype.eqrTerms,
  };
  Browser.prototype.renderEqStats.call(b);
  assert.match(el.innerHTML, /ICM EV in big blind equivalents/);
  assert.match(el.innerHTML, />-0\.12</);
  assert.match(el.innerHTML, />0\.00</);
  assert.equal(el.innerHTML.match(/<label>EQR<\/label><div>—/g).length, 2);
  const acts = [{ kind: 'fold', label: 'Fold' }, { kind: 'call', label: 'Call' }];
  const qq = { ev: -0.12, evs: [0, -0.12], strategy: [0, 1] };
  const html = Browser.prototype.handTile.call(b, qq, 40, 42, true, [], acts,
    false, false, false, false, { mode: 'ev', color: () => null });
  assert.match(html, /Fold<\/span><span class="hl-ev">0\.00</);
  assert.match(html, /Call<\/span><span class="hl-ev">-0\.12</);
  b.player = 1;
  b.isLive = () => true;
  b.filterCats = new Set();
  Browser.prototype.renderComparePanel.call(b, el);
  assert.match(el.innerHTML, /Fold is 0\.00/);
  assert.doesNotMatch(el.innerHTML, /its share of the pot/);
  const btn = v => ({dataset: {v, tip: 'EV in chips'}, classList: el.classList});
  const ev = btn('ev');
  b.els.segPlayer = { querySelectorAll: () => [btn('0'), btn('1')] };
  b.els.segMode = { querySelectorAll: () => [ev] };
  Browser.prototype.syncSegs.call(b);
  assert.match(ev.dataset.tip, /Fold is 0\.00/);
  b.currentSpot = () => ({ side_gains: [[3, -3], [-3, 3]] });
  Browser.prototype.syncSegs.call(b);
  assert.match(ev.dataset.tip, /including the side game/);
  Browser.prototype.renderEqStats.call(b);
  assert.equal(el.innerHTML.match(/<label>EQR<\/label><div>—/g).length, 2);
  b.currentSpot = () => ({ icm: { payouts: [100, 0] } });
  Browser.prototype.renderEqStats.call(b);
  assert.doesNotMatch(el.innerHTML, /EQR is unavailable/);
  assert.match(el.innerHTML, /<label>EQR<\/label><div>-3%/);
  Browser.prototype.syncSegs.call(b);
  assert.equal(ev.dataset.tip, 'EV in chips');

  // A winner-take-all event with cash KOs still has nonlinear payouts.
  // Change to a three-player spot without touching the displayed ranges.
  b.np = 3;
  b.view.players.push({ hands: [hand(1, 2, 0.1, 1)] });
  b.everyPlayer = () => [0, 1, 2];
  b.posLabel = p => ['BB', 'CO', 'BTN'][p];
  const bounties = { paid: 0.5, seats: [3, 5, 7] };
  b.currentSpot = () => ({ icm: { payouts: [100], bounties } });
  Browser.prototype.renderEqStats.call(b);
  assert.match(el.innerHTML, /each live opponent/);
  assert.equal(el.innerHTML.match(/<label>EQR<\/label><div>—/g).length, 3);
  bounties.paid = 0;
  Browser.prototype.renderEqStats.call(b);
  assert.doesNotMatch(el.innerHTML, /EQR is unavailable/);
  b.currentSpot = () => ({ side_gains: [[6, -3, -3], [-3, 6, -3], [-3, -3, 6]] });
  Browser.prototype.renderComparePanel.call(b, el);
  assert.match(el.innerHTML, /including the side game/);
  assert.doesNotMatch(el.innerHTML, /its share of the pot|NaN/);

  // The server says what winning the pot is worth to each player: EQR and the
  // bars of EV go by that, not by the 10 chips in it.
  b.view.players[0].hands[0].ev = 6;
  b.view.worth = [15, 12, 16];
  Browser.prototype.renderComparePanel.call(b, el);
  const line = name => el.innerHTML.split('class="cmp-row').find(r => r.includes(`<span class="cn">${name}<`));
  assert.deepEqual([...line('EQR').matchAll(/(-?\d+%|—)<\/span>/g)].map(m => m[1]), ['89%', '0%', '125%']);
  assert.match(line('EV'), /width:40\.0%/);
  assert.match(line('EV'), /its share of what winning the pot is worth/);
  assert.match(el.innerHTML, /what winning the pot is worth with the side game counted/);
  Browser.prototype.renderEqStats.call(b);
  assert.match(el.innerHTML, /<label>EQR<\/label><div>89%/);
  assert.doesNotMatch(el.innerHTML, /EQR is unavailable/);
}

// ---- the share of a range in each bucket ----
{
  const hands = [hand(2, 0, 0.95), hand(1, 0, 0.9), hand(1, 0, 0.55), hand(4, 0, 0.1), hand(2, 0, 0.3)];
  const b = bucketShares(hands);
  near(b.eqa_90, 0.3, '90-100');
  near(b.eqa_50, 0.1, '50-60');
  near(b.eqa_25, 0.2, '25-50');
  near(b.eqa_0, 0.4, '0-25');
  near(b.eqa_80 + b.eqa_70 + b.eqa_60, 0, 'empty buckets are 0');
  near(BUCKETS.reduce((s, k) => s + b[k], 0), 1, 'the buckets are the whole range');
  // by reach, as the FILTERS tab counts: `valid` does not change a share
  near(bucketShares([hand(1, 0, 0.95, 0.1), hand(1, 0, 0.1, 1)]).eqa_90, 0.5, 'reach alone');
  assert.equal(bucketShares([]), null, 'an empty range');
  assert.equal(bucketShares([hand(1, 2, null)]), null, 'no equities');
  assert.equal(bucketShares([hand(0, 2, 0.5)]), null, 'nothing reaches the node');
}

// ---- the rows of the tab ----
{
  const a = [hand(3, 2, 0.4, 1), hand(1, 8, 0.95, 1)];
  const b = [hand(2, 6.5, 0.55, 1)];
  const { top, buckets } = compareRows([a, b], 10);
  assert.deepEqual(top.map(r => r.key), ['combos', 'ev', 'eq', 'eqr']);
  const [combos, ev, eq, eqr] = top;
  assert.deepEqual(combos.vals, [4, 2]);
  assert.deepEqual(combos.fill, [1, 0.5], 'combos: against the larger range');
  assert.equal(combos.top, 0);
  near(ev.vals[0], 3.5, 'EV of the first range');
  near(ev.fill[0], 0.35, 'EV: the bar is the share of the pot');
  near(ev.fill[1], 0.65, 'for both');
  assert.equal(ev.top, 1);
  near(eq.fill[0], eq.vals[0], 'equity: the bar is the equity');
  near(Math.max(...eqr.fill), 1, 'EQR: against the larger one');
  assert.deepEqual(buckets.map(r => r.key), BUCKETS);
  assert.deepEqual(buckets.map(r => r.label), BUCKETS.map(k => EQA_LABELS[k]));
  const by = Object.fromEntries(buckets.map(r => [r.key, r]));
  assert.deepEqual(by.eqa_90.vals, [0.25, 0]);
  assert.deepEqual(by.eqa_50.vals, [0, 1]);
  assert.deepEqual(by.eqa_25.vals, [0.75, 0]);
  // one scale for every bucket row: the fullest bucket of any player is a full bar
  assert.deepEqual(by.eqa_50.fill, [0, 1]);
  assert.deepEqual(by.eqa_25.fill, [0.75, 0]);
  assert.deepEqual(by.eqa_90.fill, [0.25, 0]);
  assert.equal(by.eqa_90.top, 0);
  assert.equal(by.eqa_80.top, -1, 'a tie has no larger side');
}
{
  // three players, one of them folded: its column is empty, nothing crashes
  const live = [hand(1, 3, 0.5, 1)];
  const { top, buckets } = compareRows([live, null, [hand(2, 6, 0.7, 1)]], 9);
  assert.deepEqual(top[0].vals, [1, null, 2]);
  assert.deepEqual(top[0].fill, [0.5, 0, 1]);
  assert.equal(top[2].top, 2);
  assert.deepEqual(buckets.find(r => r.key === 'eqa_70').vals, [0, null, 1]);
}
{
  // no equities at all (a reply without them): the four rows, no buckets
  const { top, buckets } = compareRows([[hand(1, 2, null)], [hand(1, 3, null)]], 5);
  assert.deepEqual(top[2].vals, [null, null]);
  assert.equal(top[2].top, -1);
  assert.deepEqual(buckets, []);
}

console.log('range compare ok');
