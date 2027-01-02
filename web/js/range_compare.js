// Browse's COMPARE tab: the players' ranges side by side at the node on
// screen. Each range's combos, EV, equity and EQR (the numbers of the cards
// beside the equity graph, so the two can never disagree), and how much of
// each range sits in each equity bucket. Arithmetic only; the page draws it.

import { EQA_LABELS, eqaKey } from './classify.js';

export const BUCKETS = Object.keys(EQA_LABELS);

/** One range in four numbers. `hands` are the node's hands of one player
 *  (`reach`, `ev`, `eq`, and `valid` when the server sends it). EV and equity
 *  weight a hand by reach x valid, the card-removal-adjusted mass of the
 *  other range. Combos are reach alone. `pot`: what winning it is worth to
 *  that player in the units of the EVs (`potWorth`), null for no EQR. */
export function rangeStats(hands, pot) {
  let combos = 0, ev = 0, evW = 0, eq = 0, eqW = 0;
  for (const h of hands || []) {
    combos += h.reach;
    const w = h.reach * (h.valid != null ? h.valid : 1);
    if (h.ev != null) { ev += h.ev * w; evW += w; }
    if (h.eq != null) { eq += h.eq * w; eqW += w; }
  }
  const avgEv = evW > 1e-12 ? ev / evW : null;
  const avgEq = eqW > 1e-12 ? eq / eqW : null;
  const eqr = avgEv != null && avgEq > 1e-9 && pot > 0 ? avgEv / (avgEq * pot) : null;
  return { combos, ev: avgEv, eq: avgEq, eqr };
}

/** The share of a range in each equity bucket, by reach: the same numbers
 *  the FILTERS tab shows beside its equity rows. Null when the range is
 *  empty or no hand has an equity. */
export function bucketShares(hands) {
  const sums = Object.fromEntries(BUCKETS.map(k => [k, 0]));
  let total = 0, known = 0;
  for (const h of hands || []) {
    total += h.reach;
    if (h.eq == null) continue;
    known += h.reach;
    sums[eqaKey(h.eq)] += h.reach;
  }
  if (total <= 1e-12 || known <= 1e-12) return null;
  for (const k of BUCKETS) sums[k] /= total;
  return sums;
}

const most = xs => xs.reduce((m, x) => (x != null && x > m ? x : m), 0);
const part = (x, of) => (x != null && of > 1e-12 ? Math.max(0, Math.min(1, x / of)) : 0);
/** A number for everybody, or one for each player. */
const ofPlayer = (x, p) => (Array.isArray(x) ? x[p] : x);

/** The rows of the tab. `players` holds each player's hands, or null for a
 *  player who is out of the hand. `pot` is what winning the pot is worth: one
 *  number, one per player, or null for no EQR and no bars of EV. Every row has
 *  one value per player (`vals`, null when unknown), a bar length per player
 *  from 0 to 1 (`fill`) and the index of the player with the largest value
 *  (`top`, -1 on a tie or with fewer than two values).
 *    combos and EQR: the bar is against the larger of the players' numbers;
 *    EV: against `pot`; equity: against 100%;
 *    buckets: against the fullest bucket of any player, so the bars of
 *    different rows can be compared. */
export function compareRows(players, pot) {
  const stats = players.map((h, p) => (h ? rangeStats(h, ofPlayer(pot, p)) : null));
  const shares = players.map(h => (h ? bucketShares(h) : null));
  const col = key => stats.map(s => (s ? s[key] : null));
  const row = (key, vals, of) => {
    const known = vals.filter(v => v != null);
    const best = most(vals);
    const lead = vals.map((v, p) => (v === best ? p : -1)).filter(p => p >= 0);
    return {
      key, vals,
      fill: vals.map((v, p) => part(v, ofPlayer(of, p))),
      top: of != null && known.length > 1 && lead.length === 1 ? lead[0] : -1,
    };
  };
  const combos = col('combos').map((v, p) => (players[p] ? v : null));
  const eqr = col('eqr');
  const fullest = most(shares.flatMap(s => (s ? BUCKETS.map(k => s[k]) : [])));
  return {
    top: [
      row('combos', combos, most(combos)),
      row('ev', col('ev'), pot),
      row('eq', col('eq'), 1),
      row('eqr', eqr, most(eqr)),
    ],
    buckets: shares.some(Boolean)
      ? BUCKETS.map(k => ({ ...row(k, shares.map(s => (s ? s[k] : null)), fullest), label: EQA_LABELS[k] }))
      : [],
  };
}
