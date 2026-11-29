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

// The three boxes that came after the first profiles were saved: lead %,
// stab % and the usual bet in % of the pot. A profile from before them has
// one "donk" number for lead and stab, and a bet size of "min" or "max"
// (the smallest or the largest size on the menu). Such a profile keeps
// playing exactly as it did until one of the boxes is edited.

/** What the boxes show for a profile: numbers, or '' for an empty box. */
export function postflopBoxes(stats) {
  const num = v => (Number.isFinite(v) ? Math.round(v * 10) / 10 : '');
  return {
    lead: num(stats.lead ?? stats.donk),
    stab: num(stats.stab ?? stats.donk),
    betPct: num(stats.bet_pct),
    // what an empty size box means for this profile
    betEmpty: stats.bet_size === 'max' ? 'largest' : 'smallest',
  };
}

/**
 * The profile after an edit. `boxes` holds the text of the three boxes
 * ({lead, stab, betPct}); `fields` the other stats. Lead and stab are
 * written only once one of them differs from what the profile showed, and
 * then both are, so the pair never falls back to the old single number by
 * halves. An empty size box leaves the old smallest / largest choice.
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
  return out;
}
