# Four-Player CUDA GPU Solver

Exact four-player postflop CFR on NVIDIA GPUs (`crates/solver/src/multiway4/gpu/`),
wired into `/api/mw4/*` (`crates/server/src/multiway4_api/engine.rs`) and Setup.

## How it works

The GPU solver mirrors the CPU's four-player alternating DCFR / PCFR+
traversal, including ordered runouts, dead cards, suit isomorphism, rake,
ICM/PKO/side-pot payout tables, and all three lock modes (freeze, range,
hand edits).

- **All-FP32 terminal and traversal kernels (`kernels.cu`):**
  every kernel runs in single-precision `float` (0 `.f64` instructions across
  `compute_50`–`compute_120`, 0 `ptxas` register spills on `sm_75/89/120`).
  Consumer RTX GPUs execute FP32 at 64× their FP64 rate, which keeps wide
  turns ahead of the CPU.
- **Exact blocker exclusion and tie handling:** `mw4_ranked` excludes blocked
  opponents with an analytical inclusion-exclusion pass and falls back to an
  exact free-hand recount when cancellation approaches `float` precision or
  when a third seat is fully/nearly blocked. `mw4_prizes` evaluates all 75
  weak orders (`<= 64` threads/block, `__launch_bounds__(64, 2)`).
- **Session isolation (`engine.rs`):** `Engine::preflight` checks explicit
  `engine: "gpu"` requests against the GPU memory cap before standing down
  background work. Between rounds, `sync_to_cpu` keeps the session's
  `Mw4Solver` ready for Browse, locks, and saves without blocking readers.
- **Auto engine (`worth_upload` in `engine.rs`):** chooses the card where it
  finishes first with the upload, the copies back and the checks counted.
  - Rivers for chips stay on the CPU. It shares their bets among its cores
    and needs a few milliseconds a round, whatever the ranges.
  - Rivers for prizes (ICM/PKO) go to the card from 40 hands in the second
    smallest range and 2,560 entries on.
  - Turns and flops go to the card from 4 hands and
    `threads.clamp(4, 48) * 256` entries on (`* 384` for one or two rounds).
  - The card program is loaded when a four-player spot is set up. Until it is
    ready a small tree starts on the CPU. A large one (`street < 2`,
    `entries >= 200,000`) waits rather than run for minutes on the CPU.

## RTX 5090 against a 16-core CPU

Windows, RTX 5090, Ryzen 9 5950X, GTOpen 1.130.6's CPU code, 31 December 2026.
Everything is on the clock: solver, upload, a copy back after each round and a
check every 10. Cash is F32/DCFR, prizes are Compressed/PCFR+. Both sides reach
the same accuracy. GTOpen uses one thread per core, so the first column is what
a player gets here. Middle of 2 to 5 runs in turn.

| Spot (hands a seat, rounds) | Card ms | 16 threads | 32 threads |
|---|---:|---:|---:|
| River cash, 24 to 250 (20) | 31 to 215 | 0.3 to 0.7x | 0.3 to 0.8x |
| River prizes, 16 (20) | 24 | 0.6x | 0.9x |
| River prizes, 50 / 100 (20) | 33 / 57 | 1.3x / 1.9x | 1.5x / 1.9x |
| Turn cash, 20 / 50 / 100 (20) | 72 / 200 / 522 | 3.1x / 3.3x / 2.9x | 2.2x / 2.4x / 2.1x |
| Turn cash, 150 / 250 (20) | 745 / 2217 | 3.5x / 2.2x | 2.7x / 1.7x |
| Turn cash, 156/467/249/197, one bet (10) | 949 | 2.3x | 1.7x |
| Turn cash, the same ranges, all-in only (20) | 576 | 1.7x | 1.3x |
| Turn prizes, 50 (20) | 359 | 6.9x | 5.0x |
| Turn prizes, 156/467/249/197, all-in only (10) | 6145 | 2.9x | 2.0x |
| Flop cash, 20 (10) | 220 | 4.9x | 3.6x |

The table below is older. GTOpen 1.130.3 and 1.130.6 made the CPU faster since,
most of all on rivers.

## Benchmarks (32-thread AVX2 CPU vs FP32 GPU)

Alternating paired runs (`n = 5`, end-to-end including GPU upload, sync back
to CPU, and accuracy checks) on i9-13900KF (32 threads, `#608` AVX2 CPU) vs
RTX 5060 (NVRTC 12.9). Arithmetic mean `[min..max]` and sample `σ` in ms:

| Case | Entries | CPU 32t (ms) | GPU FP32 (ms) | Speedup | Wins | Max \|dEV\| |
|---|---:|---:|---:|---:|---:|---:|
| River cash, 24h no-raise (10r) | 1,536 | 5.9 `[5.8..6.1]` σ 0.1 | 8.3 `[7.6..9.2]` σ 0.6 | 0.71× | 0/5 | 4.23e-7 |
| River cash, 48h no-raise (10r) | 3,072 | 15.5 `[14.0..16.8]` σ 1.2 | 8.5 `[7.9..8.9]` σ 0.4 | 1.83× | 5/5 | 1.75e-7 |
| River cash, 24h 1-raise (10r) | 8,160 | 23.2 `[22.5..24.5]` σ 0.8 | 11.1 `[10.9..11.4]` σ 0.2 | 2.09× | 5/5 | 2.47e-6 |
| River cash, 100h (60r) | 34,000 | 720.5 `[643.7..776.1]` σ 52.3 | 113.9 `[113.2..115.3]` σ 0.8 | 6.33× | 5/5 | 2.24e-4 |
| River cash, 490h (10r) | 31,360 | 376.9 `[321.5..395.3]` σ 31.1 | 42.4 `[41.9..42.8]` σ 0.4 | 8.90× | 5/5 | 4.00e-6 |
| River ICM, 12h no-raise (10r) | 768 | 6.0 `[2.7..6.9]` σ 1.8 | 8.5 `[7.6..9.4]` σ 0.8 | 0.70× | 0/5 | 2.18e-7 |
| River ICM, 16h no-raise (10r) | 1,024 | 10.1 `[4.2..12.1]` σ 3.4 | 8.4 `[8.0..8.9]` σ 0.4 | 1.19× | 4/5 | 3.62e-7 |
| River ICM, 50h no-raise (10r) | 3,200 | 82.5 `[64.7..93.2]` σ 13.5 | 11.0 `[10.6..11.6]` σ 0.4 | 7.48× | 5/5 | 9.01e-7 |
| Turn cash, 6h all-in (10r) | 18,816 | 331.9 `[321.1..342.1]` σ 9.3 | 14.6 `[13.5..18.2]` σ 2.0 | 22.77× | 5/5 | 4.30e-7 |
| Turn cash, 32h all-in (10r) | 100,352 | 470.5 `[444.1..491.7]` σ 21.8 | 30.5 `[29.9..31.3]` σ 0.7 | 15.40× | 5/5 | 6.11e-7 |
| Turn ICM, 12h all-in (10r) | 37,632 | 577.2 `[574.0..584.9]` σ 4.5 | 16.1 `[15.6..16.4]` σ 0.3 | 35.80× | 5/5 | 1.84e-6 |
| Turn cash, 50h 1-raise (30r) | 1,692,800 | 2674.6 `[2593.6..2727.4]` σ 52.9 | 1010.8 `[1004.9..1017.0]` σ 5.1 | 2.65× | 5/5 | 7.18e-5 |
| Turn cash, 150h 1-raise (10r) | 5,078,400 | 2054.4 `[2037.8..2081.0]` σ 16.8 | 1380.5 `[1373.8..1387.8]` σ 6.0 | 1.49× | 5/5 | 1.72e-6 |
| Turn ICM, 50h 1-raise (10r) | 1,692,800 | 1728.5 `[1677.2..1753.3]` σ 31.2 | 900.9 `[894.3..908.9]` σ 5.4 | 1.92× | 5/5 | 6.39e-7 |
| Turn PKO, 50h (10r) | 310,400 | 1665.6 `[1622.2..1696.7]` σ 28.0 | 404.4 `[401.0..409.6]` σ 3.3 | 4.12× | 5/5 | 1.51e-5 |
| Flop cash, 20h (20r) | 3,074,560 | 10897.1 `[10074.0..11431.9]` σ 508.6 | 1408.7 `[1385.2..1430.7]` σ 21.2 | 7.74× | 5/5 | 1.40e-5 |

## Verification

- NVRTC 12.9 across `compute_50/61/75/89/120` (0 warnings, 0 `.f64` instructions)
  and `ptxas -O3 -v` across `sm_75/89/120` (0 warnings, 0 spills).
- `solver` `multiway4::gpu::` suite (39/39 passed on RTX 5060, including
  blocked/near-blocked tie regression, huge-pot scaling, all 75 weak orders,
  suit isomorphism, rake, ICM/PKO, and all three lock modes) plus
  `gpu::programs::tests::no_program_is_forgotten`.
- `server` `multiway4` suite (27/27 passed on RTX 5060) plus 5/5 web JS test
  suites (`test_four_players.mjs`, `test_setup_follows.mjs`,
  `test_page_parses.mjs`, `test_page_names.mjs`, `test_version.mjs`).
- Feature matrix: default, `gpu`, `rocm`, `gpu,rocm`, and `clippy -D warnings`.
