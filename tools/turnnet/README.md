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

## How good the nets are (30 December 2026)

How far off a net is on 17,000 spots it never saw, in percent of the pot (root of the mean square, `train.py`
says what the columns mean):

| net | spots | steps of 32 spots | a hand | a whole range |
|---|---|---|---|---|
| showdown equity alone, no net | | | 21.3 | 7.5 |
| `--width 160 --blocks 4`, 1.4 million numbers | 50,000 | 26,000 | 2.03 | 0.43 |
| the same | 300,000 | 26,000 | 2.01 | 0.43 |
| **the same, trained three times as long** | 511,000 | 78,000 | **1.71** | **0.36** |
| `--width 256 --blocks 6`, 5.2 million numbers | 511,000 | 26,000 | 1.98 | 0.40 |

- **Longer training is what helps.** Three times the steps took a sixth off the misses, on 86% of the spots.
- **More spots alone did nothing** from 50,000 to 300,000, and there are enough now: on spots it trained on, the
  best net is off by 1.61 a hand, hardly less than on new ones (the first net 1.74 against 2.03).
- **A larger net alone did little**, for about three times the work a step.
- Half of all ranges are within 0.15% of the pot with the best net, nine of ten within 0.5%. Spots reached in a
  flop solve are harder (1.9 a hand) than random ones (1.5).

With small nets (0.4 million numbers, 13,000 steps), 8,000 spots gave 2.38 a hand, 16,000 2.30, 32,000 2.23 and
45,000 2.22. Rates from 0.002 to 0.004 do equally well, batches of 8 to 32 too. All 511,000 spots do not fit in
a small card's memory at once: train on a different part of the jobs in each `--minutes` run.

## What that does to a flop solve

Five flops with the pool's bet sizes were solved with the best net in place of the turn and the river
(30 December 2026). Then each player's flop play was held fixed in an exact solve, to see how much a perfect
opponent wins from it:

| flop play from | gives up, % of the pot |
|---|---|
| an ordinary solve, stopped at 0.3% (three of the flops) | less than 0.05 |
| **the best net** | **0.1 to 0.5, on average 0.2** |
| showdown equity in place of a net (four of them) | 2 to 12 |

- **Good play, but no gain in time.** The net's solves took 1 to 3.5 minutes on a Tesla T4. The exact ones took 2
  to 65 seconds there, to 0.05%. The next section is the try to change that.
- **It needs many rounds** (240), with both players updated from the same answer of the net and round t counted
  t^2. The pace of GTOpen's own solves swings here: after 120 rounds it gave up about twice as much.
- **What is left is the net's miss, at least on the smallest flop.** With every turn solved exactly in place of the
  net that flop came out right (0.05% after 60 rounds). Another turn net, and three nets averaged, did about as well
  as the best one on the three flops where they were tried, so the nets miss in much the same places.
- **Clean narrow ranges:** the net knows only ranges in which every hand has at least 1/10,000 of the weight.
  For the showdown part of a value take the range as it is, or narrow ranges are off by up to 0.3% of the pot.

## A net for the flop, before the turn card (31 December 2026)

The turn net is asked about every turn card behind every line, 115 to 343 turns a round. A second net of the same
make, trained on the turn net's answers averaged over the turn cards, is asked once a line. Both were then trained
on for two bet sizes on the turn and the river, and solved flops with two sizes on every street (Tesla T4):

| flop | with the net | gives up | ordinary solve, stopped early | gives up |
|---|---|---|---|---|
| 100 big blinds deep, 4.2 million nodes | 27 s, 0.7 GB | 0.54% | 44 s, 12.6 GB | 0.67% |
| 40 big blinds deep, 2 million nodes | 28 s, 0.7 GB | 0.27% | about 23 s, 11 GB | 0.18% |

- **Parked: too little gain.** At the same quality of play the net is about twice as fast on the largest flop and no
  faster on smaller ones. An ordinary solve also has the turn and the river ready, and GTOpen fits even three sizes
  on every street on a 16 GB card (2.5 minutes, 1.5% off). What a net does save is memory.
- **New bet sizes are cheap to learn.** The turn net was off by 2.97 a hand and 0.76 a range on spots with two sizes.
  1,500 more steps on 3,200 such spots, about 25 minutes on a T4 to make and train, brought that to 1.9 and 0.4.
- **Averages over a few turn cards are too noisy to learn from.** Fit the net's part of a value to the hand's equity
  on the turn first, and carry the fit to all 49 cards.
- **Ask the net about the average play so far**, and take what its answer adds to the running sum as the round's
  value: three times closer after the same number of rounds.

Tests: `python tools/turnnet/test_turnnet.py`.
