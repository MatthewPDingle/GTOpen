# Postflop solving on an Apple silicon GPU

On an Apple silicon Mac `start.sh` builds with this (feature `metal`). The Mac
app that is downloaded (`installer/build.py`) does not have it yet: it waits for
a few people to run it on their own Macs.

## What it covers

- Two-player postflop: Solve Postflop, "Other bet sizes" in Browse, reports, size
  comparisons, My Hands and the hidden solve of WHY.
  Node locks, player models, rake, ICM, bounties, side games, suit symmetry,
  DCFR and CFR+, and since January 2027 the seven-deuce prize.
- Not covered, and solved on the CPU: PCFR+, least-exploitable locks, "trust the
  read" below 100%, the Preflop Lab, three and four players, SIZES in My Hands,
  shared solves, and trees that do not fit in memory (there is no small-number
  layout as for CUDA). My Hands' "GPU only" still asks for an NVIDIA card.
- The server picks the engine by the size of the tree, `WORTHWHILE` in
  `crates/solver/src/metal/mod.rs` (nodes times the hands of both ranges).
- Needs an M1 or newer and macOS 13. On any other Mac the build solves on the
  CPU and says nothing of it. Tested on an M1 Max with 64 GB, and on the virtual
  M1 with 7 GB that GitHub lends (2026-12-29). Reports from other Macs are
  collected in [issue 648](https://github.com/MatthewPDingle/GTOpen/issues/648).

## How it works

`crates/solver/src/metal/` reuses the CUDA engine's plan (`gpu/plan.rs`), so
both visit the same nodes. The kernels (`kernels.metal`) are compiled when the
program starts to use them; Xcode is not needed. They are compiled as Metal 3.0,
what macOS 13 understands, so that a newer function fails on every Mac and not
only on an older one. Arenas are 32-bit numbers in memory shared by CPU and GPU,
next to the CPU solver's own copy. A round is cut into command buffers of
bounded work, so that macOS neither stops them nor freezes the screen. The
server's side is `crates/server/src/metal.rs`.

The seven-deuce prize goes with the winner's cards. The kernels of folds and
showdowns add it, as they have what each hand beats already, and a spot where
nobody can win it runs them without that (`PRIZE` in `kernels.metal`).
`PrizeTables` says which 7-2s of the other player beat a hand on each river. The
tests hold it to the CPU's and, on random rivers, to a count of every pair of
hands.

Whether a tree fits, in both copies, is asked before each solve: a flop with
6 GB of GPU buffers takes about 8 GB in all. A solve may take 80% of what macOS
can still give GTOpen (`sysmem.rs`), as on the CPU. The CPU's copy counts only as far
as it is not in memory yet, which macOS is asked page by page (`copy_to_come`):
a solve that starts anew after a lock has all of it there, and so has a new
solver that got the memory of the one before. macOS counts the memory of the
GPU's solver before it as used for up to a second and a half after it is gone,
so `for_solve` waits for that memory before it gives the solve to the CPU.
BUILD TREE says on the page whether the tree will fit (`plan` in the server's
`metal.rs`). Before it calls a tree too big it lays the solve out to count what
it needs, since the quick estimate counts every suit and a flop in one suit
needs a quarter of it, and waits in the same way.

## Accuracy

`tests/metal.rs` runs both engines for the same rounds and uses the tolerances
of the CUDA tests. The regrets of the first round agree to one part in a
million. Later rounds part a little: a hand with nothing to choose between has
regrets of exactly zero in the CPU's 64-bit sums and up to 0.00003 chips in the
GPU's 32-bit ones. It does not cost rounds. Over 16 turns and flops, checked
every 10 rounds until 0.3% of the pot, the totals were 1530 rounds (CPU, f32),
1520 (CPU, 16-bit) and 1520 (Metal). That count is of 2026-12-25, before the
schedule of 1.86.1, which both engines follow, and with fast math on; the
kernels now have it off.

## Speed

M1 Max (8 fast and 2 slow cores, 32 GPU cores, 64 GB), 2026-12-30, macOS 27.0.1,
GTOpen 1.126.12, measured by gag0712
([pull request 507](https://github.com/MatthewPDingle/GTOpen/pull/507#issuecomment-8219257936)).
The spots and the order are those of `tools/metal_bench.sh 4`: four pairs in
alternating order, every CPU core, milliseconds a round, the least and the most
of the four. The Mac was in use in between, so each run waited until the
processor was at least 92% idle.

| Spot | Nodes | Work | CPU, 16-bit | CPU, f32 | Metal | Metal against the faster CPU |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| river | 33 | 17,688 | 0.06 | 0.05 | 0.34 to 0.35 | 0.15 times |
| river, all hands | 33 | 71,346 | 0.30 | 0.28 | 0.83 to 0.84 | 0.33 |
| river, many sizes | 393 | 210,648 | 0.68 to 0.69 | 0.59 | 0.44 to 0.45 | 1.3 |
| small turn, few hands | 1,551 | 136,488 | 0.35 to 0.40 | 0.35 to 0.39 | 0.45 to 0.46 | 0.76 to 0.78 |
| small turn | 1,551 | 848,397 | 1.18 to 1.19 | 1.14 to 1.18 | 0.57 to 0.64 | 1.8 to 2.1 |
| turn | 5,889 | 3,221,283 | 2.71 to 2.77 | 2.55 to 2.61 | 1.13 to 1.16 | 2.2 to 2.3 |
| flop, 150 chips | 291,234 | 167,750,784 | 83.9 to 85.3 | 77.3 to 78.4 | 23.5 | 3.3 |
| bench flop | 1,346,813 | 775,764,288 | 345 to 364 | 335 to 351 | 102 to 103 | 3.2 to 3.4 |

A solve on the GPU takes 0.02 to 0.04 s more to start on a river or a turn,
0.2 s on the flop of 150 chips and 0.7 s on the bench flop, which holds 5.9 GB of
GPU buffers beside the CPU solver's copy. After the same rounds the GPU was as
close to equilibrium as the CPU, or a little closer, in all eight spots.

With the seven-deuce prize (`metal_bench --prize 30`, 2027-01-03, three pairs) a
round of the two flops takes 4 to 5% longer than without it, and one of the two
bigger turns as long. The CPU takes 37 to 59% longer with it. So the GPU is 1.4
and 1.9 times as fast as the faster CPU on those turns and 4.8 and 4.3 times on
the flops.

On 2026-12-26 the same Mac gained more, up to 5.1 times on the flop of 150
chips. Since then the GPU's rounds became 3 to 9% shorter from the small turn up,
the CPU's about 20% on the turns and the bench flop and 39% on the flop of 150
chips.

An M1 with 8 GPU cores has a quarter of these and a little more than half of
the processor, so it should still gain on turns and flops, but less. That has
not been measured on a whole one. GitHub's virtual M1 (3 processor cores, 7 GB,
2026-12-29) solved two turns and three flops of 9,000 to 500,000 nodes 1.9 to 2.6
times faster in the app than its processor, to the same accuracy, and did not
swap. `SOLVER_GPU=0` is there for comparing.

## Tests

GitHub checks with every pull request that the engine compiles for a Mac. The
tests need a Mac. GitHub's `macos-15` and `macos-26` machines can run them, but
their virtual GPU calls itself older than it is (family Apple5, no Metal 3):
take that check in `Device::open` out for the try, and expect a queue.

```sh
cargo test --release -p solver --features metal --test metal -- --test-threads=1
cargo test --release -p server --features metal -- metal_tests card_lock_tests --test-threads=1
```
