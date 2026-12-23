// node tools/test_report_why.mjs
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { poolWhy, PART_ORDER } from '../web/js/report_why.js';
import { GROUPS } from '../web/js/why.js';

// the part order and the kinds of hand are the server's
const rust = fs.readFileSync(new URL('../crates/solver/src/reasons.rs', import.meta.url), 'utf8');
const names = body => body.match(/"(\w+)"/g).map(s => s.slice(1, -1));
assert.deepEqual(PART_ORDER, names(/pub const PARTS: \[&str; 11\] = \[([^\]]*)\]/.exec(rust)[1]));
assert.deepEqual(GROUPS.map(g => g[0]), names(/pub const STORY: \[&str; 21\] = \[([^\]]*)\]/.exec(rust)[1]));

const G = key => GROUPS.findIndex(g => g[0] === key);
const P = key => PART_ORDER.indexOf(key);
/** A kind of hand on one flop: `reach` combos that bet `freq` of the time, each gaining `parts` when they do. */
function group(key, reach, freq, parts, who = {}) {
  const all = new Array(8).fill(0), bet = new Array(8).fill(0), from = PART_ORDER.map(() => []);
  for (const [name, x] of Object.entries(parts)) { all[P(name)] = reach * x; bet[P(name)] = reach * freq * x; }
  for (const [name, list] of Object.entries(who)) from[P(name)] = list.map(([k, share]) => [G(k), reach * freq * parts[name] * share]);
  return { g: G(key), reach, betting: reach * freq, all, bet, who: from };
}
const strat = { actor: 0, actions: ['Check', 'Bet 6.77 (33%)', 'Bet 15.38 (75%)'], kinds: ['check', 'bet', 'bet'] };
const flop = (board, target, groups, weight = 1) => ({ board, weight, strat, why: { target, base: 0, groups, pieces: 100 } });
const rows = [
  flop('AsKd4h', 1, [
    group('top_pair', 10, 0.8, { value: 2, denial: 1, pays: -2 }, { value: [['second_pair', 0.7], ['ace_high', 0.3]], pays: [['set', 1]] }),
    group('no_made', 20, 0.3, { bluff: 1.5, lost: -0.2 }, { bluff: [['second_pair', 1]] }),
    group('set', 0.4, 1, { value: 5 }),
  ]),
  flop('As9d3h', 1, [
    group('top_pair', 10, 0.4, { value: 1, denial: 3 }, { value: [['second_pair', 1]] }),
    group('no_made', 20, 0.05, { bluff: 1 }),
  ]),
  flop('Ac7d2s', 2, [group('top_pair', 10, 0.6, { value: 2 })], 2),
  flop('8s7s6d', 2, [group('no_made', 20, 0, { bluff: 0.1, pays: -1 })]),
  { board: '2c2d2h', weight: 1, strat, why: null },   // a flop without WHY is skipped
];
const pool = poolWhy(rows);
assert.equal(pool.n, 4);
// which bet is explained: the small one on two flops, the big one on two
assert.deepEqual(pool.sizes.map(s => [s.label, s.flops]), [['Bet 6.77 (33%)', 2], ['Bet 15.38 (75%)', 2]]);

// top pair over the three ace-high flops: combos 10 + 10 + 2*10, betting 8 + 4 + 12
const tp = pool.hands.find(h => h.key === 'top_pair');
assert.ok(Math.abs(tp.bet - 24 / 40) < 1e-9);
// value per betting combo: (8*2 + 4*1 + 12*2) / 24, denial (8*1 + 4*3) / 24
assert.ok(Math.abs(tp.parts.value - 44 / 24) < 1e-9);
assert.ok(Math.abs(tp.parts.denial - 20 / 24) < 1e-9);
assert.ok(Math.abs(tp.shares.value - 44 / 64) < 1e-9);
assert.equal(tp.main, 'value');
assert.equal(tp.gains[0].part, 'value');
assert.match(tp.gains[0].text, /called by second pair/);
assert.equal(tp.cost.part, 'pays');
assert.match(tp.cost.text, /sets/);
// air hardly bets overall (6 + 1 of 60 combos is over the quiet line, so it still has a story)
const air = pool.hands.find(h => h.key === 'no_made');
assert.ok(Math.abs(air.bet - 7 / 60) < 1e-9);
assert.equal(air.main, 'bluff');
// a kind of hand that is a sliver of the range gets no line
assert.equal(pool.hands.find(h => h.key === 'set'), undefined);
// shares of the range add up over the kinds kept and left out
assert.ok(pool.hands.reduce((s, h) => s + h.share, 0) <= 1 + 1e-9);

// by kind of flop: three ace-high flops make a line, one connected flop does not
assert.deepEqual(pool.flops.map(f => f.key).filter(k => k === 'acehigh' || k === 'connected'), ['acehigh']);
const ace = pool.flops.find(f => f.key === 'acehigh');
assert.equal(ace.n, 3);
assert.ok(ace.shares.value > ace.shares.bluff);
// a bet's reasons name the hands level with the bettor's as the same hand (group 255)
{
  const g = group('ace_high', 10, 1, { bluff: 1 });
  g.who[P('bluff')] = [[255, 6], [G('underpair'), 4]];
  const pooled = poolWhy([{ board: 'Js5h4d', weight: 1, strat: { actions: ['Check', 'Bet 5'], kinds: ['check', 'bet'] }, why: { target: 1, base: 0, groups: [g] } }]);
  assert.equal(pooled.hands[0].gains[0].text, 'folds out the same hand and underpairs');
}

// the whole range everywhere
assert.ok(Math.abs(Object.values(pool.all.shares).reduce((s, x) => s + x, 0) - 1) < 1e-9);

// a group that never bets is read from all its hands, and says it mostly checks
const quiet = poolWhy([rows[3], rows[3], rows[3]]);
const q = quiet.hands.find(h => h.key === 'no_made');
assert.equal(q.quiet, true);
assert.ok(Math.abs(q.parts.pays + 1) < 1e-9);

assert.equal(poolWhy([rows[4]]), null);
assert.equal(pool.left, 0, 'flops whose report does not say how often each action is taken are kept');

// a flop where the range hardly ever checks (or hardly makes the bet) is left out: its reasons would be guesses
{
  const withFreqs = (r, freqs) => ({ ...r, strat: { ...strat, freqs } });
  const mixed = [
    withFreqs(rows[0], [0.4, 0.5, 0.1]),     // both played
    withFreqs(rows[1], [0.004, 0.9, 0.096]), // a range bet: the check is 0.4%
    withFreqs(rows[2], [0.5, 0.48, 0.02]),   // the bet explained (the big one) is 2%
    withFreqs(rows[3], [0.05, 0.05, 0.9]),   // 5% is played
  ];
  const p = poolWhy(mixed);
  assert.equal(p.n, 2);
  assert.equal(p.left, 2);
  assert.deepEqual(p.sizes.map(x => [x.label, x.flops]), [['Bet 6.77 (33%)', 1], ['Bet 15.38 (75%)', 1]]);
  // top pair is now the first flop's alone
  assert.ok(Math.abs(p.hands.find(h => h.key === 'top_pair').bet - 0.8) < 1e-9);
  // nothing left to pool
  assert.deepEqual(poolWhy([mixed[1], mixed[2]]), { n: 0, left: 2 });
  // a range bet whose check the server worked out on the side is solved: it counts
  const aside = r => ({ ...r, why: { ...r.why, aside: true } });
  const q = poolWhy([mixed[0], aside(mixed[1]), mixed[2], mixed[3]]);
  assert.equal(q.n, 3);
  assert.equal(q.left, 1);
  // a bet that is hardly made has nothing to explain, worked out or not
  assert.deepEqual(poolWhy([aside(mixed[2])]), { n: 0, left: 1 });
  // each kind of hand carries its group, which names its kind of bet
  assert.ok(q.hands.every(h => typeof h.own === 'number' && h.parts));
}
assert.equal(poolWhy([]), null);
console.log('report_why ok');
