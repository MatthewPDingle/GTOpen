// REPORTS "Why": Browse's WHY (why a hand bets) pooled over a report's flops.
//
// A report run with WHY keeps, at each player's first bet on every flop, the
// split of what the bet gains over the check by kind of hand, as sums
// (crates/solver/src/reasons.rs `why_summary`, `why` on a line summary).
// Sums pool by adding, so this file only adds them up, by kind of flop and by
// kind of hand, and hands them to why.js for the shares and the words. The
// explained bet is each flop's most used size. No DOM here;
// tools/test_report_why.mjs.

import { texOf } from './textures.js';
import { GROUPS, ENDS, GAINS, COSTS, sharesOf, mainOf, storyOf, QUIET, PLAYED } from './why.js';
import { FLOP_KINDS, MIN_FLOPS, MIN_SHARE } from './report_short.js';

/** The server's part order (PARTS in reasons.rs). The ninth, a call's split
 *  pot, is 0 in a bet's reasons; a report saved before it has eight, and one
 *  saved before the gains from better hands that stay in were told apart has
 *  no `how` and all of them under 'draw'. */
export const PART_ORDER = ['value', 'denial', 'bluff', 'draw', 'lost', 'pays', 'bloat', 'raised', 'split', 'later', 'block'];
const NP = PART_ORDER.length;
/** A kind of hand under this share of the range gets no line. */
export const MIN_HAND_SHARE = 0.01;

const blank = () => ({ reach: 0, betting: 0, all: new Array(NP).fill(0), bet: new Array(NP).fill(0), who: PART_ORDER.map(() => new Map()),
  how: PART_ORDER.map(() => ENDS.map(() => 0)) });

function add(acc, g, weight) {
  acc.reach += weight * g.reach;
  acc.betting += weight * g.betting;
  for (let n = 0; n < NP; n++) {
    acc.all[n] += weight * (g.all[n] || 0);
    acc.bet[n] += weight * (g.bet[n] || 0);
    for (const [o, x] of g.who?.[n] || []) acc.who[n].set(o, (acc.who[n].get(o) || 0) + weight * x);
    (g.how?.[n] || []).forEach((x, k) => { acc.how[n][k] += weight * x; });
  }
}

/** Sums as why.js reads a group of hands: how often it bets, and the average
 *  split of the hands that do (of all its hands when it hardly ever bets). */
function finish(acc) {
  const bet = acc.reach > 0 ? acc.betting / acc.reach : 0;
  const betting = bet > 0.005;
  const parts = {}, who = {}, how = {};
  PART_ORDER.forEach((name, n) => {
    parts[name] = betting ? acc.bet[n] / acc.betting : acc.reach > 0 ? acc.all[n] / acc.reach : 0;
    // who brings a part is kept for the hands that bet only
    who[name] = new Map(betting ? [...acc.who[n]].map(([o, x]) => [o, x / acc.betting]) : []);
    how[name] = acc.how[n].map(x => (betting ? x / acc.betting : 0));
  });
  for (const name of [...GAINS, ...COSTS]) { parts[name] ??= 0; who[name] ??= new Map(); }
  return { combos: acc.reach, bet, parts, who, how, any: acc.reach > 0 };
}

/**
 * `rows`: the report's flops at a decision ({board, weight, strat: {actions,
 * kinds}, why: {target, base, groups: [{g, reach, betting, all, bet, who}]}}).
 * Returns null when no flop has a WHY here, else:
 *   n        flops pooled
 *   left     flops left out: the range hardly ever makes the bet there (under
 *            PLAYED), so there is no bet to explain; or it hardly ever makes
 *            the base action and the report is from before the server
 *            worked that play out on the side (`why.aside`), so the reasons
 *            would be guesses. With `n` 0 nothing else is returned.
 *   all      the whole range on every flop: {bet, shares, main, gains, cost}
 *   sizes    which bet was explained: [{label, kind, flops}], most flops first
 *   flops    one line per kind of flop: {key, name, n, bet, shares, main, gains, cost}
 *   hands    one line per kind of hand: {key, title, own, share, bet, quiet, shares, main, parts, gains, cost}
 *            (`own`: the kind's index in GROUPS, which names its 'draw' part and its kind of bet)
 */
export function poolWhy(rows, { base = 'check' } = {}) {
  const kept = rows.filter(r => r.why && Array.isArray(r.why.groups) && r.why.groups.length);
  if (!kept.length) return null;
  const played = (r, a) => !Array.isArray(r.strat?.freqs) || !(r.strat.freqs[a] < PLAYED);
  const live = kept.filter(r => (r.why.aside || played(r, r.why.base)) && played(r, r.why.target));
  const left = kept.length - live.length;
  if (!live.length) return { n: 0, left };
  const told = live.some(r => r.why.groups.some(g => g.how?.length));
  const line = (acc, own = null) => {
    const agg = finish(acc);
    return { combos: agg.combos, bet: agg.bet, quiet: agg.bet < QUIET, shares: sharesOf(agg.parts), main: mainOf(agg.parts),
      parts: agg.parts, ...storyOf(agg, { base, told, ...(own === null ? {} : { own }) }) };
  };
  const pool = set => {
    const acc = blank();
    for (const r of set) for (const g of r.why.groups) add(acc, g, r.weight || 1);
    return acc;
  };

  const sizes = new Map();
  for (const r of live) {
    const label = r.strat?.actions?.[r.why.target] ?? '';
    const s = sizes.get(label) || { label, kind: r.strat?.kinds?.[r.why.target] || 'bet', flops: 0 };
    s.flops++;
    sizes.set(label, s);
  }

  const need = Math.max(MIN_FLOPS, Math.ceil(MIN_SHARE * live.length));
  const flops = FLOP_KINDS.map(([key, name]) => {
    const set = live.filter(r => texOf(r.board)[key]);
    return set.length >= need ? { key, name, n: set.length, ...line(pool(set)) } : null;
  }).filter(Boolean);

  const byHand = GROUPS.map(() => blank());
  for (const r of live) for (const g of r.why.groups) if (byHand[g.g]) add(byHand[g.g], g, r.weight || 1);
  const total = byHand.reduce((s, a) => s + a.reach, 0);
  const hands = GROUPS.map(([key, title], g) => ({ key, title, own: g, share: total > 0 ? byHand[g].reach / total : 0, ...line(byHand[g], g) }))
    .filter(h => h.share >= MIN_HAND_SHARE);

  return {
    n: live.length, left, told,
    all: line(pool(live)),
    sizes: [...sizes.values()].sort((a, b) => b.flops - a.flops),
    flops, hands,
  };
}
