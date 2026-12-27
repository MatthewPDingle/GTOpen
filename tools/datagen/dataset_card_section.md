## Real-range game files (`real/`)

Besides the pooled jobs under `data/`, the dataset holds exact flop solves of
the ranges GTOpen's own preflop solves produce: one file per solved preflop
game under `real/<contributor>/<set>/`, with the same example fields as the
pooled jobs and a header that describes the game. See
[real/README.md](real/README.md).

Files under `situations/` are lists of such situations (both ranges, pot,
stack and rake, without a flop) that a game mix hands to every contributor:
pooled jobs under `data/` then draw from a list on random flops, and those
examples carry `situation` (`LIST/ID`).

## Three-player flops (`three/`)

Files under `three/<contributor>/` are pooled jobs of three-player flops:
exact three-player solves of three random ranges (format
`gtopen-flop-values-3p`). Every example gives the three ranges and, per hand
class and player, reach, showdown equity and solved value as a share of the
pot. The fields are described in
[the contributor guide](https://github.com/MatthewPDingle/GTOpen/blob/master/docs/contribute-compute.md#three-player-job-files).

## Turn spots (`turn/`)

Files under `turn/<contributor>/` are pooled jobs of turn spots: two ranges
on a flop and a turn card, solved to the end of the river (format
`gtopen-turn-values`). Every example gives the weight and the solved value of
each of the 1,326 hands for both players, as a share of the pot. `source`
says whether the ranges are random or were reached in the solve of a flop.
They are training data for a net that lets a flop solve stop at the turn. The
fields are described in
[the contributor guide](https://github.com/MatthewPDingle/GTOpen/blob/master/docs/contribute-compute.md#turn-job-files).

## Solves shared from the app (`user/`)

Files under `user/<sender>/` come from the GTOpen app's SHARE SOLVES switch
(off unless a user turns it on): heads-up flop solves app users made, with
the ranges of their own GTOpen preflop solves (format `gtopen-user-solves`).
Each example names its `menu`. `own` is the user's own solve as it finished,
with its own bet sizes in `tree` and accurate to 1% of the pot or better;
these differ from example to example, so they are a pool of solves with
varying bet sizes. `lean-v2` is solved on the same bet menu and to the same
accuracy as the pooled jobs. They hold the board, both ranges, pot, stacks,
rake, bet sizes and the solved values, and no hand histories, cards or
screen names. A sender is anonymous (`anon-<id>`) unless they chose a name.
Every file is checked and a sample is solved again, on its own bet sizes,
before it is merged. See
[the contributor guide](https://github.com/MatthewPDingle/GTOpen/blob/master/docs/contribute-compute.md#sharing-solves-from-the-app).

The data pipeline behind this dataset (generator, validator and training
tools) was built with [Claude](https://claude.com/claude-code).
