# Measured raise corrections in player models

A player model with measured ranges (`stats.dataset`) holds one answer per
situation. `stats.dataset.raise_tilts` lets that answer move with who raised
and how big, for whoever builds a model from their own hands. No model that
ships with GTOpen has it, and a model without it plays as before.

`raise_tilts` maps a situation to a table of 420 numbers. The situations are
`raise`, `squeeze`, `reraise`, `cold_reraise` and `limp_defense` (a raise after
the player limped). The table is laid out `[21 spot features][5 hand
features][fold, call, raise, jam]`. For each hand the engine adds, to the log
odds of each action, the sum of `spot feature x hand feature x table entry`,
and turns the result back into shares (`tilt` in
`crates/solver/src/preflop/dataset.rs`).

Spot features, in order (`own` is 0 for the big blind, 1 for the small blind, 2
for any other seat):

| Index | Feature |
| --- | --- |
| 0-5 | 1 for the raiser's seat: a blind, BTN, CO, HJ, LJ, earlier (all zero heads-up) |
| 6-8 | that seat's index / 4, in slot `6 + own` (zero heads-up) |
| 9, 10 | `f = ln(faced / 2)` and `f^2`, with `faced` held between 2 and 60 bb |
| 11, 12 | `big` = 1 when more than 5 bb is faced, and `big x f` |
| 13, 14 | `q` = faced / effective stack, at most 1, and `big x q` |
| 15-17 | 1 in slot `15 + own` |
| 18-20 | `ln(effective / 25)` in slot `18 + own`, with the stack held between 5 and 100 bb |

`faced` is the total the raise is to, never more than the player's own stack.
The effective stack is the smaller of the player's stack and the biggest other
stack still in the hand.

Hand features: 1; high card / 12 - 0.6; low card / 12 - 0.4; 1 for a pair; 1 for
a suited hand (a deuce is 0, an ace 12).

A table of another length, an unknown situation, or a number that is not finite
or is beyond 50 in size is refused.

The correction acts on top of the model's own ranges, hand edits included. Node
evidence says "Corrected for this raise" where it applied. A model set to make
every raise a jam does not use it.

**Big raises.** Put on a seat, most models leave a raise of 25% of the stack or
more to the solver. A model with corrections has measured those answers, so it
plays them itself. "Adaptive responses from % of stack" in the model editor changes
that for either kind.

Checks: `cargo test -p solver tilt`, `node tools/test_model_defaults.mjs`.
