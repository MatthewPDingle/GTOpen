# Preflop CUDA performance — 2026-09-07

See the [GPU follow-up research](../research/autoresearch/gpu-pass.md) for the
latest continuation; the historical measurements below are preserved.

## Current results

The latest validated six/eight-seat iterations take **12.981 / 41.768 ms**;
the same accuracy targets take **2.317 / 5.323 s**, down 34.7%/40.4% from
fresh controls at the start of GPU pass 2. Actual GPU allocation is **503 / 1,309 MB**
including the default equity cache (25.0%/23.5% less). The nine-seat benchmark
now takes 185.170 ms per iteration versus 315.572 ms in its fresh control.

All checked arena/gap/EV fingerprints and stopping iterations match. The
[complete GPU report](../research/autoresearch/gpu-pass.md) documents workloads,
repeats, hardware, and accuracy coverage. These are measured RTX 3090 results;
the Preflop Lab shows a game's RAM and, when it will solve on the GPU, the least
graphics memory a solve needs, which is a different figure from these allocations.

## Memory and engine shown in the Preflop Lab

Before a build the lab shows, one fact a line, the RAM the game on the form
needs, what it needs on the graphics card against what the card has, and
whether it will solve on the graphics card (GPU) or the processor (CPU). Each
fact shows once: the chips under SOLVE name the engine only while a solve runs
or when it differs from that line. The numbers come from the server (`plan` on the estimate, build, load,
session and status replies):

- The card's own verdict is `plan.card`: `fits`, `too_big` (more than the card
  could give even when empty, `gpu_limit_mb`), `busy` (too little free right
  now), `refused` (an AMD card that failed GTOpen's own check, or that lacks
  AMD's kernel compiler; `reason` says which), or `none` / `off` /
  `unsupported` when there is no card to use.
- RAM: both solver tables plus about 400 bytes a node for the tree. A GPU solve
  adds a second copy of the tables, which it keeps in RAM to hand results back.
- Graphics memory: the least the GPU engine can run in
  (`gpu::minimum_need_mb`), with every optional cache left out. It is two to
  three times the solver tables: the card also holds a range table per node, a
  value table per terminal, the tree, the learned flop corrections, blockers
  and one sample of the multiway range tables. The CPU walks one line of the
  tree at a time and keeps ranges and values only for that line; the GPU works
  level by level over the whole tree, so it holds them for every node at once.
  On an 11.5M-node 8-max game: tables 14.5 GB, ranges 7.3, values 4.6, multiway
  2.0, tree 1.6, learned flop values 0.9, blockers 0.6, 31.5 GB in all. Before a build the same figure
  comes from the size walk's counts (`gpu::minimum_need_of`); a test keeps the
  two equal.
- The game solves on the GPU when that need fits the card's free memory less
  the 512 MB margin, the budget the solve itself gets. The solve still checks
  the card when it starts and falls back to the CPU if the game does not fit.

The RAM limit for a game is 40% of the RAM free at that moment for the solver
tables, which leaves room for the tree and for a GPU solve's second copy.

## Historical early optimization pass

This records the first optimization pass. The subsequent three-hour
[autoresearch results](../research/autoresearch/report.md) use this improved
implementation as their baseline and document the additional gains.

Measured on the local RTX 3090, native Windows release build. The changes
reduce redundant computation and improve GPU memory access; tree shape,
equity values, precision, discounting, iteration order and convergence
targets are unchanged.

## Changes

1. Store the GPU equity table opponent-major. Neighboring threads evaluate
   neighboring hero classes, so they now read adjacent floats. Each dot
   product still multiplies and accumulates the same values in the same order.
2. Skip the terminal reduction of the traverser's own reach mass, which
   counterfactual values never read.
3. Reuse average-strategy reach and sigma across all seats during a
   convergence check. Reuse each seat's terminal values between best-response
   and average-EV aggregation. These passes do not modify learning state.
   An N-seat check now does one down sweep instead of 2N, N terminal passes
   instead of 2N, and the same 2N up sweeps.

## Measurements

The baseline is commit `1f6c630`, with the same benchmark harness added.
Each case warms up for five iterations, then times three blocks of 20
iterations, convergence measurement and full CPU synchronization separately.
The table reports the median of each set of three timings. Initialization,
tree construction and equity-cache loading are excluded. Solves reach 65
iterations in both runs. There was no active server solve or report.

| Game | Nodes | Iteration before / after | Convergence check before / after | CPU sync before / after |
|---|---:|---:|---:|---:|
| 2 seats, calibrated, 100bb | 40 | 0.213 / 0.189 ms | 0.414 / 0.268 ms | 0.029 / 0.028 ms |
| 6 seats, static, 100bb | 166,090 | 40.448 / 33.558 ms | 131.328 / 34.790 ms | 62.980 / 60.605 ms |
| 8 seats, calibrated, 150bb | 434,350 | 197.557 / 155.655 ms | 586.482 / 142.709 ms | 158.758 / 161.531 ms |

On the two larger games, iterations take 17–21% less time and convergence
checks are 3.8–4.1 times faster. Using these component medians, a block of
20 iterations plus a check and CPU sync falls from 1003 to 767 ms (6 seats)
and 4696 to 3417 ms (8 seats): approximately 24% and 27% less time. These are
estimates for that checkpoint cadence, not a universal end-to-end speedup.
Transfers, initialization, small trees, other GPUs and frozen-seat games
have different proportions of work.

## Accuracy checks

All three cases produced identical before/after arena fingerprints and
identical printed per-seat EVs and best-response gaps. The fingerprints
cover every f32 bit in both the regret and cumulative-strategy arenas:

| Seats | Before and after fingerprint |
|---|---|
| 2 | `6d4781fae03e3474` |
| 6 | `b70284af63586e3f` |
| 8 | `e01dd7a18632644d` |

`cached_evaluation_matches_full_sweeps_exactly` compares every gap and EV
bit against the original independent full-sweep calculation, including
repeated checks, two- and three-seat trees, raw/static/calibrated realization,
point locks, profiles and frozen seats in hero mode. It also verifies that
evaluation leaves both learning arenas and the iteration count unchanged.
The existing six postflop GPU tests and five preflop CPU/GPU equivalence
tests pass, including calibrated realization, profiles, locks, hero mode
and push/fold anchors. The full CPU suite passes all 123 tests, and
`cargo check --release -p server --features gpu` succeeds.

## Reproduction

From the repository root in PowerShell:

```powershell
$env:PATH = "$PWD\.cuda-nvrtc\nvidia\cuda_nvrtc\bin;" + $env:PATH
$env:RAYON_NUM_THREADS = '16'
cargo test --release -p solver --features gpu --test preflop_perf -- --ignored --nocapture
cargo test --release -p solver --features gpu --lib --test gpu --test preflop_gpu -- --test-threads=1
cargo test --release -p solver
cargo check --release -p server --features gpu
```

The benchmark uses the existing deterministic equity cache and requires
the calibrated fit. Baseline and modified runs must use identical caches,
hardware and benchmark settings. Normal launches via `GTOpen.cmd` rebuild
the server with these changes; an already-running server retains its old
executable until restarted.
