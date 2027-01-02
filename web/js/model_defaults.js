// What a player model starts with when it is put on a seat or opened in the model editor.

// From which share of the stack a seat's solver, not its model, answers a raise.
// A model made from a few percentages knows nothing about big raises, so it
// leaves them to the solver. One that measured how the answers move with the
// size (`raise_tilts`) or the whole spot (`spot_rule`) knows them too and plays
// them itself: null = never.
// An older server leaves the field out of its reply, and 25% stays.
export const adaptiveFrom = stats =>
  stats?.dataset?.spot_rule || Object.keys(stats?.dataset?.raise_tilts || {}).length
    ? null : 0.25;
