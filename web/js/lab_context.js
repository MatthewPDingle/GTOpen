// Which Preflop Lab hand does a built two-player spot belong to?
//
// SEND TO POSTFLOP keeps the last exports in the browser ("from Preflop
// Lab…" in SETUP). The spot the server holds is matched against them by what
// an export pins down (both ranges, pot and stack), so Browse gets the
// hand's preflop boxes and its player models back after a page refresh, an
// app restart or a loaded save, not only right after the export.

const num = x => Math.round(+x * 1e6) / 1e6; // absorb float round-trips

/** The two-player exports whose pot and stack are the spot's. */
export function labCandidates(spots, req) {
  if (!req || Array.isArray(req.ranges)) return [];
  return (spots || []).filter(sp => sp && !Array.isArray(sp.positions) &&
    typeof sp.range_oop === 'string' && typeof sp.range_ip === 'string' &&
    num(sp.pot_bb) === num(req.starting_pot) &&
    num(sp.eff_stack_bb) === num(req.effective_stack));
}

/**
 * The newest export the spot was built from, or null. `setupText(text)`
 * resolves to the text SETUP sends for a range (an export's own text is
 * written differently), so the ranges compare as SETUP built them.
 */
export async function findLabExport(spots, req, setupText) {
  for (const sp of labCandidates(spots, req)) {
    try {
      if (await setupText(sp.range_oop) === req.range_oop &&
          await setupText(sp.range_ip) === req.range_ip) return sp;
    } catch { /* an export whose range no longer parses is not a match */ }
  }
  return null;
}

/** What Browse keeps of an export: the preflop line and the player models. */
export function labBrowseContext(ex) {
  return {
    potBb: ex.pot_bb,
    effStackBb: ex.eff_stack_bb,
    segments: ex.segments || [],
    villains: ex.villains || null,
    aggressor: ex.aggressor ?? null,
    pot_type: ex.pot_type ?? null,
  };
}
