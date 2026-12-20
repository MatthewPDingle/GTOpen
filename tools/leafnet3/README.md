# The three-player leaf net

Preflop Lab prices a flop that three players see as a check-down: each hand's showdown equity times the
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

    python -m pytest tools/leafnet3/test_leafnet3.py
