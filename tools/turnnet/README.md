# The turn net

A flop solve spends nearly all of its time on turns and rivers. This folder trains a net that says what
every hand is worth once the turn card is out, so that a solve could play the flop's betting exactly and
stop there. It is not in the solver yet: this is the training and the scoring.

The data are the pool's turn spots (`turn/` in the dataset, `docs/contribute-compute.md`): two ranges, a flop
and a turn card, a pot and a stack in; the solved value of each of the 1,326 hands for both players out.

## The idea

- **Every hand is a row.** What the net learns about one hand it knows for all, so tens of thousands of spots
  go a long way: each holds more than two thousand solved hands.
- **Most of a value is showdown equity**, which needs no solve. `solve-cli datagen turn-strength` works it out,
  with how a hand does on its good and bad rivers and where it stands in its own range
  (`crates/solver/src/datagen_turn.rs`, `turn_strength`). The net adds what the betting changes.
- **The ranges reach a hand two ways:** as a whole (averages of all rows, in mixes the net picks), and card by
  card (what the other range holds with each of the hand's two cards), which is how blockers count.
- **Both players' values add up to the pot less the rake**, by construction. The net only says how much rake is
  still to come.
- **Suits have no names**, so swapping suits changes nothing.

`net.py` has the net, `spots.py` the arrays, `train.py` the commands and what the scores mean.

## Running it

Needs numpy and PyTorch, and a graphics card for more than a try-out.

```
cargo build --release -p solver --bin solve-cli
python tools/turnnet/train.py fetch   --out JOBS
python tools/turnnet/train.py prepare --jobs JOBS --out DATA
python tools/turnnet/train.py fit     --data DATA --out RUN
python tools/turnnet/train.py score   --data DATA RUN/net.pt
python tools/turnnet/train.py score   --data DATA --final RUN/net.pt
```

`fetch` downloads the dataset's turn jobs; a generator's own output folder works as `JOBS` too. `fit --spots N`
trains on the first N training spots only, which is how to see whether more data would still help. `fit
--minutes M` stops in time and the same command carries on later, for rented cards that end after a while
(`tools/cloud-gpu`).

A tenth of the jobs is held out of every run. Half of those score a net while you try things out; the other
half is for `score --final`, once, on the net you settled on, because a net picked for its score looks better
than it is.

## The first net (28 December 2026)

50,000 spots, 45,000 of them trained on. How far off it is on spots it never saw, in percent of the pot (root
of the mean square, `train.py` says what the columns mean):

| | a hand | a whole range |
|---|---|---|
| showdown equity alone, no net | 21.5 | 7.4 |
| 1.4 million numbers (`--width 160 --blocks 4 --steps 26000`), `--final` | 2.0 | 0.38 |

What more data brings, with a net of 0.4 million numbers and 13,000 steps each time (the spots to choose by):

| trained on | a hand | a whole range |
|---|---|---|
| 8,000 spots | 2.38 | 0.50 |
| 16,000 | 2.30 | 0.50 |
| 32,000 | 2.23 | 0.45 |
| 45,000 | 2.22 | 0.44 |

On spots it trained on, the larger net is off by 1.76 a hand. So the net's size and the length of training
count for as much as more spots of the same kind. Rates from 0.002 to 0.004 do equally well, batches of 8 to 32
too. What these misses do to a flop solve is not known yet.

Tests: `python tools/turnnet/test_turnnet.py`.
