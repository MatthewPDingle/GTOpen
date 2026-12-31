// Blockers in the Preflop Lab: card removal in the preflop model
// (`card_removal` in the game config; see docs/technical_reference.md).
// Each hand's own two cards come out of the deck before it is valued, so
// hands differ in how often the others fold. The cards of the other seats
// count for each other as well, those of the players who folded included
// (`folded_cards`). Every new game is built with both; there is no switch. A
// loaded game keeps what it was solved with, and older saves have only the
// first or neither.

/** The first server level that takes blockers together with tournament
 *  payouts: an older program refuses to build such a game. */
export const ICM_BLOCKERS_LEVEL = 35;
/** The first server level that counts the cards of players who folded. */
export const FOLDED_CARDS_LEVEL = 86;

/** Engine fields for a new game: blockers, and folded cards where a third
 *  player can fold. `icm` is whether it has tournament payouts. A server too
 *  old for one of them (`level` is its level, GET /api/version) gets a game
 *  without. */
export const blockersConfig = (icm, level = 0, players = 2) =>
  (icm && level < ICM_BLOCKERS_LEVEL ? {}
    : { card_removal: true, ...(players > 2 && level >= FOLDED_CARDS_LEVEL ? { folded_cards: true } : {}) });

const OWN_CARDS = 'The cards in a hand make some of the other players\u2019 hands less likely, and this solve counts that.';
/** The tag of a built or loaded game: [its words, its tip]. */
export function blockersTag(cfg) {
  if (!cfg?.card_removal) {
    return ['no blockers', cfg?.icm
      ? 'This game was solved before blockers worked with tournament payouts. RE-SOLVE continues it as it is; BUILD GAME starts a game with blockers.'
      : 'This game was saved before blockers were added. RE-SOLVE continues it as it is; BUILD GAME starts a game with blockers.'];
  }
  if (cfg.folded_cards) {
    return ['blockers + folded cards', `${OWN_CARDS} It also counts the cards of players who folded: they mostly fold low cards, so the players still to act hold high cards more often. This is a close estimate, not an exact count, and only for play before the flop: the flop cards and a spot sent to the postflop solver do not count folded cards.`];
  }
  return ['blockers', cfg.positions?.length > 2
    ? `${OWN_CARDS} It does not count the cards of players who folded. RE-SOLVE continues it as it is; BUILD GAME starts a game that counts them.`
    : OWN_CARDS];
}
