# Checked against another solver

An equilibrium can be checked from inside: the solver works out what a perfect opponent would win against it
(exploitability). That says nothing about the rules it plays by. A wrong hand rank, a card that is not removed or a
bet that is paid out wrongly would give a perfect answer to another game. So the same spots were solved by a program
that shares no code with GTOpen: [postflop-solver](https://github.com/b-inary/postflop-solver), the engine of WASM
Postflop and Desktop Postflop, at its last version (`9d1509f`).

Both got the same board, ranges, pot, stacks, rake and sizes, with every setting off that adds or drops a size, and
solved to 0.1% of the pot. In a game for chips the value of the whole game is one number, the same for every
equilibrium, so two answers that are both nearly perfect must nearly agree on it, however they mix their hands.

| Spot | Off perfect, ours / theirs | EV out of position, ours / theirs | Apart, of the pot | Hand by hand, mean / most | First action, ours / theirs |
|---|---|---|---|---|---|
| river, Ts7h2c5dKs | 0.093% / 0.099% | 782.46 / 782.99 | 0.0266% | 0.18% / 1.10% | Check, Bet 1000 (50%), Bet 2000 (100%), All-in 6000: 82.3 17.6 0.2 0.0 / 82.9 17.1 0.0 0.0 |
| river, 3-bet pot, QhJh4c4s9d | 0.095% / 0.091% | 2214.14 / 2214.07 | 0.0017% | 0.20% / 0.52% | Check, Bet 1320 (33%), Bet 3000 (75%), All-in 7000: 28.8 12.3 22.0 36.9 / 29.0 10.8 23.8 36.3 |
| turn, Td9d6hQc | 0.094% / 0.094% | 829.75 / 829.68 | 0.0034% | 0.05% / 0.31% | Check, Bet 1200 (60%), Bet 2400 (120%): 85.8 0.4 13.8 / 85.7 0.6 13.7 |
| turn, rake, Td9d6hQc | 0.095% / 0.095% | 757.22 / 757.16 | 0.0034% | 0.07% / 0.32% | Check, Bet 1200 (60%), Bet 2400 (120%): 85.6 0.1 14.3 / 85.6 0.2 14.1 |
| turn, 3-bet pot, As8s3s8d | 0.098% / 0.095% | 1414.52 / 1414.54 | 0.0008% | 0.07% / 0.80% | Check, Bet 726 (33%), Bet 1650 (75%): 85.1 12.2 2.6 / 85.5 12.3 2.2 |
| flop, 3-bet pot, AhTd4d | 0.096% / 0.097% | 1753.47 / 1753.36 | 0.0050% | 0.05% / 0.12% | Check, Bet 726 (33%): 0.0 100.0 / 0.0 100.0 |
| flop, 3-bet pot, one suit, Qs8s3s | 0.095% / 0.099% | 1336.58 / 1336.55 | 0.0015% | 0.25% / 0.86% | Check, Bet 726 (33%), Bet 1650 (75%): 13.6 40.3 46.2 / 11.5 46.0 42.4 |
| flop, Ks7h2d | 0.098% / 0.096% | 178.45 / 178.49 | 0.0069% | 0.04% / 0.27% | Check, Bet 181.50 (33%), Bet 412.50 (75%): 100.0 0.0 0.0 / 100.0 0.0 0.0 |
| flop, paired, 8h8d3c | 0.097% / 0.098% | 158.19 / 158.20 | 0.0009% | 0.03% / 0.27% | Check, Bet 181.50 (33%): 100.0 0.0 / 100.0 0.0 |

- **The values agree** on every spot. They are 0.027% of the pot apart at most, and both solvers stopped 0.1% from
  perfect.
- **The play agrees too,** as far as it has to. Where a hand earns the same with two actions, two equilibria may mix
  them differently. "Hand by hand" is how far apart the EV of a single hand is: on average, and for the hand it is
  most.
- With rake there can be more than one equilibrium with different values. These two are the same.
- The table is from version 1.72.0. Since 1.86.1 turns and flops need fewer rounds, so GTOpen stops at another point
  within the 0.1%. The rivers, the turns and the flops of 3-bet pots were solved again with 1.106.0: the rivers have the
  same numbers, the others are at most 0.005% of the pot from the table.

## Push or fold before the flop

With one bet, all-in, a preflop game of two players has one answer, and it was published: the tables of
[HoldemResources](https://www.holdemresources.net/hune) say for every stack which hands the small blind pushes and
which the big blind calls with. The Preflop Lab, with its "blocker" correction on as in every new game, gets the same
hands:

| Stack | Pushed, ours / theirs | Called, ours / theirs | Hands played otherwise, and what the play is worth to them |
|---|---|---|---|
| 2 bb | 89.99% / 89.44% | 100.00% / 100.00% | 83o push 60% / 0%, -0.0006 bb |
| 3 bb | 77.87% / 77.96% | 92.36% / 92.27% | T2o push 51% / 35%, -0.0005 bb; 85o push 70% / 96%, -0.0002 bb; 63o call 55% / 46%, 0.0003 bb |
| 5 bb | 71.55% / 71.49% | 62.00% / 62.07% | 96o push 23% / 16%, -0.0005 bb; 95s call 63% / 100%, 0.0006 bb |
| 7 bb | 66.34% / 66.31% | 48.59% / 48.61% | 97s call 59% / 65%, 0.0015 bb |
| 10 bb | 58.30% / 58.29% | 37.38% / 37.38% | 43s push 77% / 72%, -0.0001 bb |
| 12 bb | 53.29% / 53.24% | 33.03% / 33.03% | T5s push 16% / 0%, -0.0018 bb |
| 15 bb | 45.66% / 45.66% | 28.54% / 28.55% | J5s push 10% / 0%, -0.0039 bb; Q4s push 75% / 85%, 0.0003 bb |
| 20 bb | 40.16% / 40.20% | 21.72% / 21.72% | Q5s push 62% / 76%, 0.0004 bb |

The last column has every hand that is played more than 5 points otherwise. What such a hand gains or loses against a
fold is a few thousandths of a big blind at most, so both answers are as good.

## Not compared

Three players, tournament prizes, locks, player models, and the Preflop Lab where a hand can still be played after the
flop: its values there come from a model (see "Accuracy and limits" in the [README](../README.md)). We know of no other
open program that solves these.

Only the start of each spot is compared. In a line that a perfect player never takes, two perfect answers may play
anything.

## In the tests

`crates/solver/tests/other_solver.rs` has the river and turn spots with the values postflop-solver found at 0.01% of
the pot, and wants GTOpen's within 0.03%. It also has how many hands are pushed and
called with 3 to 20 big blinds. It runs with the other solver tests.

## Doing it again

You need Rust and Node. GTOpen has to be running; the spot that is open in it is replaced. Cargo gets postflop-solver
from its own repository (it is under the AGPL, and nothing of it is in GTOpen).

```bash
cargo build --release --manifest-path tools/compare_solver/other/Cargo.toml
node tools/compare_solver/compare.mjs                 # all of them; the flops take minutes there
node tools/compare_solver/compare.mjs river turn      # some of them
```

Other spots can be added to the list at the top of `compare.mjs`. It ends with an error where the two did not get the
same thing: other bets at the start, other hands, or hands that come up more often in one of them.

For push or fold, get `holdemresources_hu_equilibrium.zip` from the page above, unpack it into a folder and give that
folder to the script:

```bash
node tools/compare_solver/push_fold.mjs FOLDER
```
