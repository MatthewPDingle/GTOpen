# Measured answers that follow the whole spot

A player model with measured ranges (`stats.dataset`) holds one answer per
situation, seat and table size. `stats.dataset.spot_rule` lets those answers
move with the rest of the spot: who raised and how big, the stacks, how many
limped or called, and whether the player raised before. It is for whoever
builds a model from their own hands. No model that ships with GTOpen has one,
and a model without it plays as before.

It covers every situation, first in and over limpers too. The older
`raise_tilts` ([raise_corrections.md](raise_corrections.md)) covers only answers
to a raise. A model can hold both: GTOpen then uses the spot rule, and versions
from before it use the raise corrections.

## The steps

The rule is a small network. `hidden` is its width (1 to 256), `rank` how many
numbers it keeps per hand (1 to 64), and `weights` one list, in this order:

| Part | Size |
| --- | --- |
| first layer, then its offsets | 38 x hidden, hidden |
| second layer, then its offsets | hidden x hidden, hidden |
| third layer, then its offsets | hidden x (4 x rank), 4 x rank |
| hands | 169 x rank |

1. Describe the spot in 38 numbers (below).
2. Multiply by the first layer, add its offsets, and make everything below zero
   zero. Do the same with the second layer.
3. Multiply by the third layer and add its offsets: `rank` numbers for each of
   fold, call (or check, or limp), raise and all-in.
4. For each hand and action, multiply the hand's numbers with the action's, add
   them up, and add the sum to the log odds of the model's own answer (a chance
   below one in a million counts as one in a million). Turn the result back into
   shares.

Step 4 acts on the model's ranges as they are on the seat, hand edits included.

## The spot in 38 numbers

Seats: BB, SB, BTN, CO, HJ, LJ, earlier. A seat's number is 0 for the button, 1
for the cutoff and so on back, and -1 for both blinds. Amounts are in big
blinds. `faced` is the total the raise is to, never more than the player's own
stack. `depth` is the smaller of the player's stack and the biggest other stack
still in the hand, held between 3 and 600.

| Index | Number |
| --- | --- |
| 0-7 | 1 for the situation: first in, limpers in, limpers in with a free check, a raise, a raise and callers, a re-raise with chips in, a re-raise without, a raise after limping |
| 8-14, 15 | 1 for the player's seat; that seat's number / 4 |
| 16-22, 23 | 1 for the raiser's seat; that seat's number / 4 (all zero without a raise) |
| 24, 25 | `f = ln(faced / 2)` with `faced` held between 2 and 300, and `f^2 / 2` |
| 26 | `faced / depth`, at most 1 |
| 27, 28 | `all_in` = 1 when `faced` is 90% of `depth` or more, and `all_in x f` |
| 29, 30 | `d = ln(depth / 150)` and `d^2` |
| 31 | `d` when nobody has raised |
| 32 | 1 when the player raised earlier in the hand |
| 33 | 1 from the third raise on (a 4-bet or more) |
| 34 | limpers / 3, at most 1 |
| 35 | callers of the latest raise, or the limpers when nobody has raised, at most 4, / 3 |
| 36 | (players - 7) / 2, with fewer than 5 counted as 5 |
| 37 | what the player posted / 2 |

24 to 28 are zero without a raise.

A rule whose list has another length, or that holds a number that is not finite
or is beyond 1000 in size, is refused. Node evidence says "Moved to fit this
spot" where a rule applied. A model set to make every raise a jam does not use
it. A model with a rule answers every raise itself and leaves none to the solver,
like one with raise corrections.

Checks: `cargo test -p solver spot_rule`, `node tools/test_model_defaults.mjs`.
