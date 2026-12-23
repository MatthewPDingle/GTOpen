// Checks for the page's prize arithmetic (web/js/icm.js).
// Run: node tools/test_icm.mjs
import assert from 'node:assert/strict';
import { prizeOf, needToWin } from '../web/js/icm.js';

const near = (a, b, by = 1e-6) => assert.ok(Math.abs(a - b) <= by * Math.max(1, Math.abs(b)), `${a} is not ${b}`);
const ones = stacks => stacks.map(stack => ({ stack, count: 1 }));

// every finishing order in turn: the rule itself
function everyOrder(stacks, payouts) {
  const out = stacks.map(() => 0);
  (function place(left, p, k) {
    if (!left.length || k >= payouts.length) return;
    const chips = left.reduce((a, i) => a + stacks[i], 0);
    for (const i of left) {
      out[i] += p * stacks[i] / chips * payouts[k];
      place(left.filter(j => j !== i), p * stacks[i] / chips, k + 1);
    }
  })(stacks.map((_, i) => i), 1, 0);
  return out;
}

for (const [stacks, payouts] of [
  [[10, 100, 12], [100, 60, 0]],
  [[50, 30, 20], [50, 30, 20]],
  [[0.5, 240, 31, 8], [100]],
  [[9, 31, 44, 25, 25, 40], [30, 20, 15, 10]],
  [[20, 5], [1, 1, 1]],
]) {
  const want = everyOrder(stacks, payouts);
  stacks.forEach((s, i) => near(prizeOf(s, ones(stacks.filter((_, j) => j !== i)), payouts), want[i]));
}
// equal stacks as one group or one by one
near(prizeOf(20, [{ stack: 25, count: 5 }], [40, 30, 20, 10]), prizeOf(20, ones([25, 25, 25, 25, 25]), [40, 30, 20, 10]));
// a big field: the prizes handed out are the prizes there are
{
  const payouts = Array.from({ length: 150 }, (_, k) => 100 / (k + 1)), pool = payouts.reduce((a, b) => a + b, 0);
  const groups = [{ stack: 12, count: 40 }, { stack: 30, count: 100 }, { stack: 70, count: 12 }];
  const all = groups.reduce((a, g) => a + g.count * prizeOf(g.stack, groups.map(o => (o === g ? { ...o, count: o.count - 1 } : o)), payouts), 0);
  near(all, pool);
}

// ----- how often an all-in must win -----
const pct = (stacks, me, them, icm) => needToWin(stacks, me, them, icm).map(x => Math.round(1000 * x) / 10);
assert.deepEqual(pct([10, 56, 56], 0, [1, 2], { payouts: [100, 60, 0] }), [53.9, 53.9]);
assert.deepEqual(pct([10, 100, 12], 0, [1, 2], { payouts: [100, 60, 0] }), [68.9, 50.7]);
// winner takes all is chips
near(needToWin([10, 100, 12], 0, [1], { payouts: [100] })[0], 0.5);
// players at other tables, singly or in groups
near(needToWin([20, 30], 0, [1], { payouts: [50, 30, 20], field: [25, 25] })[0], needToWin([20, 30], 0, [1], { payouts: [50, 30, 20], field_groups: [{ stack: 25, count: 2 }] })[0]);
// everybody left is paid the same: nothing to win or lose
assert.deepEqual(needToWin([10, 20, 30], 0, [1], { payouts: [1, 1, 1] }), [null]);

// ----- bounties: what is won in cash, and a share by chips of the rest -----
{
  // early on prizes go by chips too: 100 players of 20 bb, 1 a player of prizes
  // and 1 of bounties, half of a bounty paid. 20 bb against 20 bb:
  //   stay 1 + 1, win 2 + 0.5 + (100 − 0.5) × 2/100, lose nothing
  const flat = { payouts: [100], field_groups: [{ stack: 20, count: 98 }] };
  const pko = { ...flat, bounties: { start: 1, seats: [1, 1], elsewhere: 98, paid: 0.5 } };
  near(needToWin([20, 20], 0, [1], flat)[0], 0.5);
  near(needToWin([20, 20], 0, [1], pko)[0], 2 / (2 + 0.5 + 0.995 * 2));
  // a bigger bounty on the other player makes the all-in cheaper; the player's
  // own does not matter to them
  near(needToWin([20, 20], 0, [1], pko, [1, 4])[0], (1 + 1.03) / (2 + 2 + (103 - 2) * 2 / 100));
  near(needToWin([20, 20], 0, [1], pko, [4, 1])[0], (1 + 1.03) / (2 + 0.5 + (103 - 0.5) * 2 / 100));
  // a player who covers them does not go out, so nothing is paid
  near(needToWin([20, 40], 0, [1], { ...pko, bounties: { ...pko.bounties, seats: [1, 9] } })[0], 0.5);
  // before a mystery tournament pays its bounties they are chips' worth
  near(needToWin([20, 20], 0, [1], { ...pko, bounties: { ...pko.bounties, paid: 0 } })[0], 0.5);
  // a knockout pays in full
  assert.ok(needToWin([20, 20], 0, [1], { ...pko, bounties: { ...pko.bounties, paid: 1 } })[0] < needToWin([20, 20], 0, [1], pko)[0]);
}
console.log('icm: ok');
