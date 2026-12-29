# The three-player leaf net

The starting price of a flop that three players see is a check-down, each hand's showdown equity times the
pot. Solved three-player flops (the pool's `three/` jobs, `docs/contribute-compute.md`) show what that
leaves out: the first seat to act loses about 4% of the pot against a check-down, the last gains 1.5%, and
single hands are off by far more. This folder trains a net that adds the difference, the way the heads-up
leaf net does for two players. Everything runs on the CPU and needs numpy only.

## The idea

A few thousand solved flops are too few to train a net that sees only ranges: the flop decides most of
what a hand is worth on it. So there are three models.

1. **The teacher** sees the flop. Per hand it takes the hand's showdown equity on that flop, where that
   puts the hand in its range, how strong and how spread each range is on the flop, and what the flop
   looks like (`teacher.py`). Fitted on the solved flops, it prices flops it never saw to about 5% of the
   pot per hand, where a check-down is off by 28%.
2. **Practice flops** need no solve: `solve-cli datagen draw3` draws flops and ranges like the pool's and
   `solve-cli datagen eq3` adds the exact equities, about two CPU-seconds a flop (`practice.py`). The
   teacher prices every hand on them, hands outside each range included.
3. **The flop-luck model** sees the hand, the seat, the pot type and the flop, but no ranges. That alone
   explains about four fifths of how a hand's value swings from flop to flop, and because it needs no
   ranges its average over all 22,100 flops is a table worked out exactly. Taking `luck(flop) - table`
   out of a practice value leaves its average over flops untouched and removes most of the noise.
4. **The leaf net** has no flop: three ranges in flop action order and the pot's numbers in, a value per
   hand and seat out (`pool3.py` has the layout). It is fitted on the practice values and written in the
   heads-up net's file format, marked as a three-player net.

## Running it

```
cargo build --release -p solver --bin solve-cli
python tools/leafnet3/train.py teacher --solved DATA --out RUN
python tools/leafnet3/practice.py draw --jobs 40 --flops 16 --name val --seed 7 --out RUN/val
python tools/leafnet3/practice.py draw --jobs 40000 --out RUN/practice
python tools/leafnet3/train.py label --out RUN --name val RUN/val/val-*.jsonl
python tools/leafnet3/train.py label --out RUN RUN/practice/practice-*.jsonl
python tools/leafnet3/train.py luck --out RUN
python tools/leafnet3/train.py curve --out RUN --solved DATA
python tools/leafnet3/train.py student --out RUN --solved DATA
```

`DATA` is any folder with three-player job files below it (`job3-<n>.jsonl` from a generator's own output
folder, or the dataset's `three/<login>/job-<n>.jsonl.gz`). `practice.py` uses one core per worker
(`--workers`) and carries on where its files end when started again. `curve` fits one net on growing
parts of the practice flops, to show whether more of them would still help; `student` writes
`RUN/leaf_net_3p.bin`.

The scores, and how they are measured, are described at the top of `train.py`.

## Real ranges

The pool's ranges are random. To score a net on the ranges a game really reaches:

```
solve-cli datagen leaves3 GAME.bin --out LEAVES --leaves 50 --boards 3
python tools/leafnet3/practice.py lines LEAVES/inputs3.jsonl --flops 16 --name real --out RUN/real
python tools/leafnet3/train.py label --out RUN --name real RUN/real/real-*.jsonl
solve-cli datagen solve3 LEAVES
```

`leaves3` writes a solved Preflop Lab game's three-player flops as examples, `practice.py lines` gives
each of them practice flops (no solve), and `solve3` solves the exported flops themselves on the GPU
into `LEAVES/job3-leaves.jsonl`, a job file like the pool's. `student`, `curve` and `score` take
`--val val,real`. On a Windows machine that also serves the GTOpen app, `solve3-yield.ps1 -Dir LEAVES -Cli
path\to\solve-cli.exe` runs `solve3` and steps aside while the app is in use.

To train on such ranges as well, and see what that does on games the net never saw, `real.py` runs the
whole way round for a list of solved games (`real.py --help` has the plan's layout):

```
python tools/leafnet3/real.py PLAN.json --out RUN
```

For every game of the plan's training sets it takes the three-player flop leaves that carry the most
chips, makes practice flops around their ranges (each flop with its own copy of the ranges moved a
little, `practice.py lines --jitter`), has the teacher price them, and trains one net per run of the plan
on the sets that run names (`train.py student --train labels,SET --tag=-NAME`). Every net is then scored
on every test game in one table, `RUN/real/summary.txt`. A run that leaves a kind of game out is the test
of that kind. What this cannot show is whether the teacher itself is right on real ranges: only solved
real flops (`solve3`) do. Once those exist,

```
python tools/leafnet3/train.py score --out RUN --val real --solved LEAVES RUN/leaf_net_3p-*.bin
```

prints, on every solved flop in `LEAVES`, the error of check-down pricing, of each net and of the teacher
(per hand and per seat's range, by pot type and seat), and again with the flop's luck taken out of the
solved values. `LEAVES` must be flops no model was trained on: this command holds nothing out.

Against single flops a flop-blind net looks little better than a check-down, because one flop is far from
the average flop and the net cannot see it. The preflop solver only uses a leaf's value averaged over
flops, so the last table is the one to read: the distance to the solved value averaged over a spot's
flops (`leaves3 --boards 3` or more gives a spot several). It splits a spot's flops into two halves and
multiplies the halves' mean errors, which is an unbiased estimate of the squared error of the average
however few flops there are; its 95% ranges resample whole spots and are wide with a few dozen spots.

## In the Preflop Lab

New games name `v1` in `leaf_net_3p`. The net adds its value to the check-down value of each flop
three players see with chips behind and one pot (`crates/solver/src/preflop/leaf3.rs`). Games that
name no net keep the check-down unless `LEAF_NET_3P=RUN/leaf_net_3p.bin` supplies a research net.
A GPU solve runs the net on the card when it fits and the strategies allow it, otherwise on the
host (`preflop/gpu/leaf3.rs`).

Before shipping a trained ensemble, run `python tools/datagen/tidy_leafnet.py trained.bin compact.bin`.
This keeps the training file and writes the same GTOLEAF1 format with each member's own hidden widths.
To test on a card, run `cargo test --release --features gpu -p solver --lib leaf3_tests -- --test-threads=1`
and the same with `three_player_net` for large-game mode.

    cargo run --release -p solver --example multiway_shape -- GAME 600 RUN/leaf_net_3p.bin

solves a game with and without the net and prints, side by side, how often each seat folds, calls and
raises by kind of spot (cold calls, overcalls, squeezes), and how often a hand sees a flop three-way.
With `--features gpu` and `--gpu MB` at the end it solves on the graphics card within MB of its memory.

    python -m pytest tools/leafnet3/test_leafnet3.py
