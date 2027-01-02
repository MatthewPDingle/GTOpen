// Which Preflop Lab hand does a built spot for two or three players belong to?
//
// SEND TO POSTFLOP keeps the last exports in the browser ("from Preflop
// Lab…" in SETUP). The spot the server holds is matched against them by what
// an export pins down (the ranges, pot and stacks), so Browse gets the
// hand's preflop boxes and its player models back after a page refresh, an
// app restart or a loaded save, not only right after the export.

const num = x => Math.round(+x * 1e6) / 1e6; // absorb float round-trips

/** Chips as SETUP shows them: 7.6, not 7.6000000000000005, and still exact to
 *  far less than one chip. */
export const chips = x => +(+x).toFixed(10);

const cents = x => +(+x).toFixed(2);

/** The exports for as many players whose pot and stacks are the spot's. */
export function labCandidates(spots, req) {
  if (!req) return [];
  if (Array.isArray(req.ranges)) {
    // The same pot and chips behind can come from different antes, with
    // different starting stacks for a simultaneous elimination. Solves from
    // before 1.137.1 hold the pot and stacks in cents, and no starting stacks.
    const order = JSON.stringify(req.icm?.before_hand);
    const fits = (sent, built) => num(sent) === num(built) || (!order && cents(sent) === +built);
    const same = sp => fits(sp.pot_bb, req.starting_pot) &&
      (!order || JSON.stringify(sp.icm?.before_hand) === order) &&
      sp.stacks_bb.length === req.stacks.length && sp.stacks_bb.every((stack, i) => fits(stack, req.stacks[i]));
    return (spots || []).filter(sp => sp?.positions?.length === req.ranges.length &&
      sp.ranges?.length === req.ranges.length && Array.isArray(sp.stacks_bb) && Array.isArray(req.stacks) && same(sp));
  }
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
  const ranges = spot => spot.ranges || [spot.range_oop, spot.range_ip];
  for (const sp of labCandidates(spots, req)) {
    try {
      const texts = await Promise.all(ranges(sp).map(setupText));
      if (texts.every((text, i) => text === ranges(req)[i])) return sp;
    } catch { /* an export whose range no longer parses is not a match */ }
  }
  return null;
}

/** The steps before the flop as Browse shows them: who put money in, and how.
 *  Folds are left out, they are only dead money in the pot. `shown` is how the
 *  results name a seat ("UTG (str)" for a straddling one). */
export function labSegments(steps, shown = pos => pos) {
  return steps.filter(st => st.kind !== 'fold').map(st => ({ pos: shown(st.pos), label: st.label }));
}

/** What Browse keeps of an export: the preflop line and the player models,
 *  first to act first. */
export function labBrowseContext(ex) {
  // (two players' models had names, oop and ip, until 1.103)
  const models = ex.villains && !Array.isArray(ex.villains) ? [ex.villains.oop, ex.villains.ip] : ex.villains;
  return {
    potBb: ex.pot_bb,
    effStackBb: ex.eff_stack_bb,
    segments: ex.segments || [],
    villains: models || null,
    aggressor: ex.aggressor ?? null,
    pot_type: ex.pot_type ?? null,
  };
}
