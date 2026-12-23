// Blockers in the Preflop Lab: card removal in the preflop model
// (`card_removal` in the game config; see docs/technical_reference.md).
// Each hand's own two cards come out of the deck before it is valued, so
// hands differ in how often the others fold. Every new game is built with
// it; there is no switch. A loaded game keeps what it was solved with, and
// saves from before blockers have none.

/** The first server level that takes blockers together with tournament
 *  payouts: an older program refuses to build such a game. */
export const ICM_BLOCKERS_LEVEL = 35;

/** Engine fields for a new game: blockers. `icm` is whether it has
 *  tournament payouts; those games go without on a server too old for the
 *  pair (`level` is its level, GET /api/version). */
export const blockersConfig = (icm, level = 0) =>
  (icm && level < ICM_BLOCKERS_LEVEL ? {} : { card_removal: true });
/** Whether a built or loaded game was solved with blockers. */
export const blockersOf = cfg => !!cfg?.card_removal;
