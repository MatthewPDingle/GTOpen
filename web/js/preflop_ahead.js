// The next hands in tournament games with a short stack (`icm.hands_ahead`;
// see "Hands ahead" in docs/technical_reference.md). Payouts alone give the
// player who is about to post the big blind as much for a stack as the one who
// has just posted it. A new game with a short stack at the table plays the next
// hands before it shares out the prizes; there is no switch. A loaded game
// keeps what it was solved with.

/** The first server level that plays the next hands. */
export const AHEAD_LEVEL = 88;
/** The blinds to come matter when somebody has this many bb or fewer. */
export const SHORT_STACK = 12;
const HANDS = 3;

/** The game `cfg` with the next hands counted, if it is one where they matter
 *  and the running server (`level`, GET /api/version) can. Not with bounties,
 *  straddles or without blinds, which the hands to come do not have. */
export function withNextHands(cfg, level = 0) {
  const { icm, positions, posts } = cfg;
  const shortest = Math.min(...(cfg.stacks || [cfg.stack]));
  const counts = level >= AHEAD_LEVEL && icm && !icm.bounties && positions.length > 2
    && posts.slice(-2).every(x => x > 0) && !cfg.utg_straddle && !cfg.straddle
    && shortest <= SHORT_STACK;
  return counts ? { ...cfg, icm: { ...icm, hands_ahead: HANDS } } : cfg;
}

/** The tag of a built or loaded game that counts them: [its words, its tip]. */
export function nextHandsTag(cfg) {
  const hands = cfg?.icm?.hands_ahead;
  return hands ? [`next ${hands} hands counted`, `Somebody at this table is short, so this solve also plays the next ${hands} hands before it shares out the prizes. `
    + 'A player who posts the big blind soon shoves more hands now, and one who has just posted it can wait. '
    + 'In those hands everyone shoves or folds, with one caller at most. They count before the flop only: a spot sent to the postflop solver leaves them out.'] : null;
}
