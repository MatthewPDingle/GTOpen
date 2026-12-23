// What an all-in has to win for the prizes of a tournament to break even
// (Malmuth–Harville, as `crates/solver/src/icm.rs`, and bounties as
// `icm/bounty.rs`: the solver prices its own games, this is for what the page
// works out by itself).
// Tests: node tools/test_icm.mjs

// ln(k!) for k = 0, 1, 2, ...
const LOG_FACT = [0];
const logFact = k => { for (let i = LOG_FACT.length; i <= k; i++) LOG_FACT.push(LOG_FACT[i - 1] + Math.log(i)); return LOG_FACT[k]; };

/**
 * The expected prize of a player with `mine` chips. `groups` are the other
 * players still in, `[{ stack, count }]`; `payouts[k]` is the prize for place
 * k + 1.
 *
 * The rule fills the places from the top, each by a draw in proportion to the
 * stacks left. That is the order in which clocks ring that run as fast as the
 * stacks are big, so a player's place is how many rang before theirs: one sum
 * over time (in steps of its logarithm), where going through every order is
 * far too slow with nine players on the bubble.
 */
export function prizeOf(mine, groups, payouts) {
  const all = groups.filter(g => g.count > 0 && g.stack > 0).sort((a, b) => b.count - a.count);
  const places = Math.min(payouts.length, 1 + all.reduce((a, g) => a + g.count, 0));
  if (!(mine > 0) || !places) return 0;
  // before this moment nobody has rung, to one part in ten thousand
  const start = Math.log(1e-4 * mine / all.reduce((a, g) => a + g.stack * g.count, mine));
  // many places: how many have rung is sharper on the clock
  const step = 1 / Math.max(4, Math.sqrt(places));
  let sum = Math.exp(start) * payouts[0] / step;
  let before = new Float64Array(places), next = new Float64Array(places);
  for (let x = start, first = true; x < 3.8; x += step, first = false) {
    const time = Math.exp(x);
    // before[k]: how likely k others have rung by now, from `lo` to `hi`
    let lo = 0, hi = 0;
    before[0] = 1;
    for (const g of all) {
      const still = -g.stack / mine * time, rung = Math.log(-Math.expm1(still));
      let from = -1, to = -1;
      next.fill(0);
      for (let j = 0; j <= Math.min(g.count, places - 1 - lo); j++) {
        const p = Math.exp(logFact(g.count) - logFact(j) - logFact(g.count - j) + (j ? j * rung : 0) + (g.count - j) * still);
        if (p < 1e-15) { if (from >= 0 && j > -g.count * Math.expm1(still)) break; continue; }
        if (from < 0) from = j;
        to = j;
        for (let k = lo; k <= hi && k + j < places; k++) next[k + j] += p * before[k];
      }
      [before, next] = [next, before];
      if (from < 0) { lo = places; break; }   // every place is gone by now
      lo += from;
      hi = Math.min(places - 1, hi + to);
    }
    let prize = 0;
    for (let k = lo; k <= hi; k++) prize += before[k] * payouts[k];
    before.fill(0);
    sum += time * Math.exp(-time) * prize * (first ? 0.5 : 1);
  }
  return sum * step;
}

/**
 * How often player `me` must win an all-in against each of `them` for the
 * prizes to break even with staying out: 0.5 for chips alone, more when
 * losing costs more prize money than winning brings in. Blinds and antes are
 * left out. `icm` is a Preflop Lab game's (`payouts`, the other tables'
 * `field` and `field_groups`, and in a knockout tournament `bounties`).
 * `heads` is each player's bounty where they differ from the game's. Null
 * where the prizes do not change at all.
 */
export function needToWin(stacks, me, them, icm, heads = icm.bounties?.seats) {
  const field = [...(icm.field || []).map(stack => ({ stack, count: 1 })), ...(icm.field_groups || [])];
  const alone = i => ({ stack: stacks[i], count: 1 });
  const rest = stacks.map((_, i) => i).filter(i => i !== me);
  const left = 1 + rest.length + field.reduce((a, g) => a + g.count, 0);
  // bounties: what is taken in cash, and a share by chips of all still to win
  const paid = icm.bounties?.paid || 0;
  const pool = icm.bounties ? heads.reduce((a, b) => a + b, icm.bounties.elsewhere || 0) : 0;
  const all = field.reduce((a, g) => a + g.stack * g.count, stacks.reduce((a, b) => a + b, 0));
  const bounty = (mine, cash = 0) => cash + (pool - cash) * mine / all;
  const stay = prizeOf(stacks[me], [...rest.map(alone), ...field], icm.payouts) + bounty(stacks[me]);
  return them.map(v => {
    const chips = Math.min(stacks[me], stacks[v]);
    const with_ = stack => [...rest.filter(i => i !== v).map(alone), { stack, count: 1 }, ...field];
    const out = stacks[v] - chips <= 1e-9;
    const win = prizeOf(stacks[me] + chips, with_(stacks[v] - chips), icm.payouts) + bounty(stacks[me] + chips, out && pool ? paid * heads[v] : 0);
    // out in this hand: the lowest place there is
    const lose = stacks[me] - chips > 1e-9 ? prizeOf(stacks[me] - chips, with_(stacks[v] + chips), icm.payouts) + bounty(stacks[me] - chips) : icm.payouts[left - 1] || 0;
    return win - lose > 1e-12 ? (stay - lose) / (win - lose) : null;
  });
}
