// Contextual betting metadata travels with a player profile, including edits
// to its legacy HUD fields. Never reconstruct a measured profile from those
// visible fields alone.
export function editPostflopStats(original, fields) {
  return { ...structuredClone(original), ...fields };
}

export function hasContextualBetting(stats) {
  return stats?.contextual_betting?.version === 1;
}

export function rootBettingEvidence(evidence) {
  if (!evidence) return '';
  const pct = value => Number.isFinite(value) ? `${value.toFixed(1)}%` : 'unavailable';
  const kind = { donk: 'Flop donk', stab: 'Bet after a check', lead: 'Later-street lead', probe: 'Probe after check-through' }[evidence.kind] || 'Betting';
  const count = Number.isFinite(evidence.opportunities) ? evidence.opportunities.toLocaleString() : '0';
  const observed = Number.isFinite(evidence.observed) ? ` · observed ${pct(evidence.observed)}` : '';
  return `Root · ${kind} · ${count} observations${observed} · target ${pct(evidence.target)} · achieved ${pct(evidence.achieved)}`;
}

// The bets the three fold numbers are for (flop, turn, river), against the pot
// they go into, and how far most players' folds follow the size (what the log
// odds of a fold gain per ln of the size). The server's own, `PostflopStats` in
// query.rs: docs/bet_sizes.md.
export const USUAL_BET = [0.4, 0.55, 0.5];
export const SIZE_SENSE = 1;
/** A raise of the player's own bet counts as a bet this much smaller, and so does an all-in. */
export const RAISE_COUNTS = 0.27;
export const ALL_IN_COUNTS = 0.5;
/** While three players are in, a bet gets the folds of one this much bigger with
 *  two left, by street. The server's is in multiway/profile.rs. */
export const THREE_LEFT = [1.8, 2.5, 2.8];

/** What a player does on street `st` against a bet that counts as `size` times
 *  the pot, in shares of 1; `fold` and `raise` are theirs for the usual bet. As
 *  `fold_at` and `raise_at` in query.rs, for who minds the size like most. */
export function answerTo(size, st, fold, raise) {
  if (fold <= 0 || fold >= 1) return { fold, raise: Math.min(raise, 1 - fold) };
  const odds = fold / (1 - fold) * (size / USUAL_BET[st]) ** SIZE_SENSE, stay = 1 / (1 + odds);
  return { fold: 1 - stay, raise: Math.min(raise / (1 - fold), 1) * stay };
}

/** How often a player with these numbers folds to a bet the size of the pot,
 *  in percent, the average over the streets. That box left empty: `sense` is
 *  most players'. */
export function usualFoldToPot(folds, sense = SIZE_SENSE) {
  const odds = pct => { const p = Math.min(0.995, Math.max(0.005, pct / 100)); return Math.log(p / (1 - p)); };
  const at = folds.reduce((sum, f, i) => sum + odds(f) - sense * Math.log(USUAL_BET[i]), 0) / folds.length;
  return 100 / (1 + Math.exp(-at));
}

// The four boxes that came after the first profiles were saved: the fold to a
// pot-size bet, lead %, stab % and the usual bet in % of the pot. A profile
// from before them has one "donk" number for lead and stab, and a bet size of
// "min" or "max" (the smallest or the largest size on the menu). Those two
// keep playing exactly as they did until one of the boxes is edited.

/** What the boxes show for a profile: numbers, or '' for an empty box. */
export function postflopBoxes(stats) {
  const num = v => (Number.isFinite(v) ? Math.round(v * 10) / 10 : '');
  return {
    lead: num(stats.lead ?? stats.donk),
    stab: num(stats.stab ?? stats.donk),
    betPct: num(stats.bet_pct),
    foldPot: num(stats.fold_to_pot),
    // what an empty size box means for this profile
    betEmpty: stats.bet_size === 'max' ? 'largest' : 'smallest',
  };
}

/**
 * The profile after an edit. `boxes` holds the text of the four boxes
 * ({lead, stab, betPct, foldPot}); `fields` the other stats. Lead and stab
 * are written only once one of them differs from what the profile showed, and
 * then both are, so the pair never falls back to the old single number by
 * halves. An empty size box leaves the old smallest / largest choice, an
 * empty fold box folds to big bets as most players do.
 */
export function editPostflopBoxes(original, fields, boxes) {
  const out = editPostflopStats(original, fields);
  const shown = postflopBoxes(original);
  const read = (text, was) => {
    const v = String(text ?? '').trim() === '' ? NaN : Number(text);
    return Number.isFinite(v) ? Math.min(100, Math.max(0, v)) : was;
  };
  const lead = read(boxes.lead, shown.lead), stab = read(boxes.stab, shown.stab);
  const split = original.lead != null || original.stab != null;
  if (split || lead !== shown.lead || stab !== shown.stab) {
    if (lead !== '') out.lead = lead;
    if (stab !== '') out.stab = stab;
  }
  const size = String(boxes.betPct ?? '').trim();
  if (size === '') delete out.bet_pct;
  else if (Number.isFinite(Number(size)) && Number(size) >= 0) out.bet_pct = Number(size);
  const pot = read(boxes.foldPot, '');
  if (pot === '') delete out.fold_to_pot;
  // a number the box only showed rounded stays the measured one
  else if (pot !== shown.foldPot) out.fold_to_pot = pot;
  return out;
}
