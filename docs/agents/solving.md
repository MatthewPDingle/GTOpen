# How solves start, stop and compare sizes

Size sweeps, warm starts, the quick first pass, accuracy checks, and re-solves after a change. Part of the notes for agents; the rules for every change are in [AGENTS.md](../../AGENTS.md).

## Size sweeps

Size sweeps ("dynamic sizing", `crates/server/src/sweep.rs`,
`crates/solver/src/size_sweep.rs`): `/api/reports/run` with
`"sweep": {"player": 0|1, "sizes": [25,33,50,75,125], "target": 0.15,
"refine": 3, "max_iterations": 1000, "keep_variants": true}` solves one
single-size tree per candidate size of that player's FIRST bet on the root
street (IP's = the bet after a check), everything else keeps the Setup menu.
Best = highest root EV for that player; up to `refine` golden-section solves
(log-size, 0.5% steps) between the best grid size's neighbours; sizes TIE when
the EV gap is within the two solves' summed exploitability. The sweep file has
`"kind": "sweep"`, per-board `points` + `verdict` (`best`, `ties`, `band`,
`edge` = best grid size is the smallest/largest, no refinement) and a
`summary` (EV lost by always using each grid size). `keep_variants` also writes
`<name> size <label>` ordinary reports (`sweep_parent` set); deleting the
sweep deletes them. `"boards": [...]` replaces the canonical flop subset (any
report; Browse uses it for one board). A villain lock works (`villain.player`
must not be the swept player): the hero re-adapts on every size.

## Warm starts

Warm starts (`crates/solver/src/warm.rs`, `Carry` in `sweep.rs`): a size's solve
does not start from nothing. `Carry` keeps the regrets of the latest solve and
of the best-EV solve so far on the board (at most two, counted against the
memory cap), and `Solver::warm_start` copies the nearest one's regrets into the
new solver: trees walked together BY ACTION (fold/check/call alike, all-in with
all-in, other bets in size order; where the trees part the new one is cold),
average strategy empty, discount clock at `WARM_CLOCK` (20). The regrets fade
as those of a solve 25 rounds older do (`WARM_AHEAD`, not on the river): at
round 20 a two-player solve still forgets fast (`Discounts`). The solver then
runs as always to the same target, on the CPU or the GPU, so the result is a
solve of the new tree to the usual accuracy, in fewer rounds. Measured: clock
0 / 10 / 20 / 40 gave 1710 / 1330 / 1260 / 1270 rounds against 2240 cold;
scaling the carried regrets up or down is worse than cold; a source more than
twice or less than half the size (`WARM_REACH`) is about break-even, so it
starts cold. With a villain lock the copy is taken before the lock goes on.
Only the branches the new solve walks are filled (one card of each group its
suit symmetries make alike, the same choice as `cfr.rs` and `gpu/plan.rs`);
on the GPU a filled twin branch would count as held data and be snapshotted.
On the 5090 (eight flops, grid + refine, 0.15%): warm-started solves 11,020 to
6,280 rounds, 232 s to 170-177 s; whole run 289 s to 237-248 s; rounds repeat
exactly run to run. About 2 s of each GPU report solve are not rounds (set-up,
download, read-out), which is why seconds fall less than rounds. A solve that
saves no rounds costs about 0.5 s more than cold (1 solve in 41).
`"warm_from"` in a detail row says which size a solve started from (null =
cold). `SOLVER_WARM=0` solves every size cold: a test switch for
`tools/research/size_sweep_timing.py` (run it against a cold and a warm server,
then `compare`), not a setting. Tests: `tests/warm.rs`, the `Carry` tests in
`sweep.rs`, `tests/gpu.rs::gpu_warm_start_is_a_head_start`; manual bench
`tests/warm_bench.rs`.

## The quick first pass

The quick first pass (`crates/solver/src/first_pass.rs`, card only; the idea is
Thomas-MMJ's, #291): before a flop is solved from nothing, a much smaller game
is, in which similar turn cards and similar river cards are one card
(`clusters.rs`). Its regrets go to every card (each hand takes them from the
hands that play alike on the card that was solved: suit for suit where that is
the same hand, else the nearest equities), and the real game then starts as
every warm start does, with an empty average and the clock at `WARM_CLOCK`.
- The regrets keep the clock of the rounds they come from (`regrets_ahead`);
  only the average starts at `WARM_CLOCK`. With both at 20, 6 of 16 flops
  slipped back after 60 to 170 rounds, to as much as three times their gap: one
  flop decision starts to swing, a little more each round. A plain solve can do
  that too (Tc7c3d with rich sizes, after round 280, just past its target), so
  a rise late in a solve is no proof of a fault in the pass.
- `Plan::of` / `Plan::of_three` decide by themselves whether a solve gets one:
  never a setting. Not with locks, fits, a player model or a saved solve, and
  not in reports, My Hands or the pool generator. It goes by how many strategy
  entries a round walks, suit twins left out (`walked_entries`): a smaller
  solve is over before the pass pays. 5090, to 0.3%, 2026-12-23: two players
  22 flops 65.6 to 58.3 s and four with rich sizes 60.5 to 57.6 s; three
  players Ks9d4c 236 to 183 s, Td9d6h 129 to 92 s. Three players from 400
  million entries since 1.72.4 (800 before; #322): 5090, 2026-12-26, mean of
  two, Ks9s4c and Td9d6h with 20 bb in the pot and 90 behind (420 million) 24.3
  to 22.5 and 24.2 to 22.2 s, Ks9d4c 30:85 (630 million) 40.4 to 34.5 s.
  Smaller ones are not timed. A pass of 200 rounds or with 30:24 groups is no
  better.
- The small game's own accuracy means little (it called itself 0.3% where the
  real game stood at 2.2 and 2.9%): never show it. So the server shows no
  accuracy before the real game is measured, and STOP during the pass still
  plays and measures one round of the real game.
- With three players that round is given up 10 seconds after STOP, and the spot
  is back to unsolved (see STOP below).
- `iteration` in the status runs from 0 to 20 during the pass and goes on from
  there; the time includes the pass. If anything about the pass fails, the
  solve starts from nothing.
- `SOLVER_FIRST_PASS=0` leaves it out and `1` gives one to every flop, however
  small: a test switch, not a setting. Tests:
  `tests/first_pass.rs` (card), those in `clusters.rs`; manual bench
  `tests/first_pass_bench.rs`.

## STOP in the middle of a round, and the solve after it

- THREE PLAYERS ON A SMALL CARD. A big flop is solved a few turn cards at a
  time there, and one round can take ten seconds and more. STOP used to wait
  for the round, then for the last accuracy check (two rounds of work at least,
  much longer where the turn cards take turns) and the copy (#326): 116 s on a
  rented T4 with 7.4 GB free, where a round took 7 to 15 s. It takes 3 now, 15
  during the first pass. Now a round of half a second or more waits for the
  card between its parts and asks for STOP there
  (`MwGpuSolver::iterate_until`); a shorter one is played to its end, because
  the waiting would cost it time. The last check, and the one round a warm
  start needs before it has anything to show, have to be over 10 seconds after
  STOP (`LastWords`); a check that cannot be, going by the quickest round so
  far, is not even begun. What part of a round had changed stays changed and
  does not count as a round. Without a last check, `exploit_pct` is still the
  one of the last check in `history`.
- THREE PLAYERS ON THE PROCESSOR (`on_cpu`). A round of a big flop takes some
  seconds to a minute there and an accuracy check about two rounds. Both can be
  left at any dealt card (`iterate_until`, `progress_until`; `exit.rs`, which
  four players use too). No decision above a card that was left out learns from
  the round, so each one is as it was or as the whole round leaves it
  (`a_round_that_is_left_teaches_nothing_wrong`). `LastWords` holds as on the
  card: for the last check, and for the first round of a solve whose first pass
  was on a card without room for the rest (`bare`).
- A SOLVE THAT STARTS WHILE ANOTHER IS STOPPING waits until that one has given
  back its graphics memory (`crates/server/src/card.rs`; the Preflop Lab says
  so, `phase: "waiting"`). Before, it could find the card full and stay on the
  processor. It does not wait for a solve that simply runs: on a card with
  room for both, they share it. Whatever takes graphics memory for a solve the
  user starts takes a `CardUse` first, and drops it last.

## When a solve checks its accuracy

When a solve checks its accuracy (`crates/solver/src/check_plan.rs`): a check
changes nothing in the solve but costs as much as a few rounds, so
`CheckPlan` leaves out those that cannot be the last one. Checks stay on the
old grid (every 10 rounds after the flop, two or three players; every 50 in the
Preflop Lab, where Leafnet refreshes). From the last checks it works out when
the gap will reach the target (a straight line in log round / log gap), goes 85%
of the way there, and never further than half the rounds done or four grid
steps. So a solve ends at the round where a check at every grid point would end
it. Preflop has a second mark, `SWITCH_GAP` (0.01 bb), where the card goes from
rotating samples to all 1,024: missing that round would change the digits.
Rounds and gaps are all it looks at, never the clock, so a solve ends at the
same round on every machine; keep it that way. `check_every` in `/api/solve`,
`/api/preflop/solve` and `/api/mw/solve` is a test switch: a number brings back
fixed spacing. Reports, My Hands and size comparisons still check every 20
rounds (the plan would save them 0.4%).

## How long a running solve still takes

`left_secs` in the four status replies (`/api/status`, `/api/mw/status`,
`/api/mw4/status`, `/api/preflop/status`) is about how many seconds a running
solve still takes, null while nobody can say. `crates/server/src/time_left.rs`
works it out when a page asks, from the rounds, gaps and times of the solve's
checks. It reads the clock, so nothing in a solve may go by it. The page says it
in the strip, in the run line in Setup, and as a chip in the Preflop Lab
(`solveLeft` in `web/js/time_left.js`).

- THE ROUND IT ENDS AT. After the flop the gap falls with the round count to
  about the power 2 until round 100, and to about 1.6 from there. That holds for
  two, three and four players, with payouts, a lock, a player model or a save, and
  it says more than the solve's own slope, which jumps from check to check. On 32
  solves with a check at every tenth round the guess of the rounds left, at a
  quarter, half and three quarters of the way, was off by this factor on average:
  1.19 with this rule, 1.25 with a fixed power of 1.9, 1.63 with the slope since
  half the rounds. Mixing the slope in was no better. Only a solve whose gap fell
  much less than usual lately goes by its own slope, and one that gets no nearer
  takes the rounds it may.
- A FLOP OF TWO PLAYERS that is solved from nothing falls faster, as a game in the
  Preflop Lab does, and takes its powers (`Run::flop`). On eight flops (solved to
  0.3%, on the processor) the guess of the rounds left was off by 1.21 with them
  and 1.35, always too long, with those of a turn; on four flops that did not help
  to choose, 1.07 and 1.20. Not after a quick first pass or from an earlier answer.
- IN THE PREFLOP LAB the powers are 2.2 and 1.8, with the turn at round 500. On
  the nine games they were chosen on that is off by 1.17 (1.28 with the powers
  from after the flop).
  A game with six seats is hardly nearer at round 150 than at 100, so a new game
  says nothing before its third check, at round 250: from the second one the
  guesses were 2 to 4 times too long.
- THE TIME. A round takes what it took over the second half of the rounds so far,
  checks included. In the Lab rounds get quicker, because the solver skips the
  lines nobody plays any more: a round of one game with six seats took 0.95 s of
  processor time at round 250 and 0.43 s from round 300 on. So there it is the
  last 50 rounds or more, up to the round the solve is at. What is left of
  the error in big games comes from this, and makes the guess too long. Between
  two checks the number counts down by rounds, so every solve loop has to publish
  its round (`iteration`), not only its checks.
- WHEN IT SAYS NOTHING. After the flop until 20 rounds after the first check.
  After STOP. While a least-exploitable lock is being fitted and before the last
  level of a trust sweep, which do not end at the target. After a lock that is set
  while the solve runs it begins again, because the checks do.
- ON A CARD. If the card gives up, only checks on the processor count
  (`Run::new_pace`). In the Preflop Lab a round takes up to four times as long
  once the gap is under `SWITCH_GAP`, so with pots of three players and more it
  says nothing before that.

To judge a change: solve with `check_every` 10 (50 in the Lab), which records the
gap at every grid point, and play the rule on what came out.

## How often a running solve is copied off the card

`CopyPace` (same file) says when a running solve is copied off the card so that
Browse can show it: at least a second apart and at most about 5% of the time.
This one does go by the clock, because a copy changes nothing. On a 5090 a copy
of a big flop costs as much as 17 rounds, more than all the checks. To
judge a change: `examples/check_trace.rs` records a solve's gap at every grid
point and replays a plan on it; `tools/research/check_timing.py app` runs
two builds of the server on ten spots and compares rounds, times and strategies.

After the flop (`due_to_read`) the first copy waits until the solve is within
10% of the pot or was checked three times. A later one comes after 8 instead of
20 times the copy's length when the gap is a quarter of what the last copy had,
or when Browse may open now. Before 1.85.0 the first came after a second,
however far off the solve still was, and with a copy of six seconds the next
one two minutes later.

## Three players on the processor

Nearly all of a three-player solve goes into folds and showdowns
(`multiway/eval.rs`). A showdown is one walk over all hands in strength order;
`multiway/pairs.rs` keeps the weight of the other two's pairs of hands while
hands are added, so each hand of the player is read in constant time. Do not go
back to sums over 52 cards per hand: that was ten times the work.

With tournament prizes, or a side game, it also matters which of the two
opponents is ahead. That takes one or two more walks (`side_in_order`,
`all_in_order`), and a player who has folded walks the rest of the hand too, so
a round with prizes takes 1.3 to 1.5 times as long as for chips. To check a
change there, `icm_terminals_count_the_opponents_order` counts every three
hands by hand.

- A solve adds up in f32, as the card does. The numbers shown (`node_values`,
  `compatible_mass`, `showdown_equity`) use f64. An f32 price is off by a
  rounding error of the pot. Where two actions win as much, that decides which
  one a hand plays, so a solve is not the same to the last digit when things are
  added up in another order (`use_isomorphism` off).
- Hands that turn into one another when suits swap get one price (`mirrors` in
  `game.rs`), so they play the same to the last bit, and so do cards that mirror
  each other. A lock has to mirror too, which `locks.rs` sees to.
- A player who folded is priced at the fold (`folded_cfv`), without walking what
  the others still do. Not with ICM, where it matters who wins the chips.
- The accuracy check prices the best response and the average strategy in one
  walk per player (`EvalMode::Both`).
- Threads share out the cards of a chance node and nothing smaller, as with two
  players, so a river spot runs on one.

`multiway_bench` on an M1 Max with the spots in `bench/multiway/`, billions of
cycles before and after: `river_srp.json`, 100 rounds, 84 and 0.9;
`turn_srp.json`, 30 rounds, 771 and 56, and 5 rounds with prizes of 50, 30 and
20, 379 and 195 (from when the order was still counted hand by hand);
`flop_srp_lean.json` with stacks of 160 (904M entries), 1 round, 3,450 and 258.
Each with the check at its end. `/usr/bin/time -l` counts cycles, which hold on
a busy machine where seconds do not.

## How much memory a solve may take

`mem_cap_mb` in the server (80% of what `solver::sysmem` finds, 48 GB at most)
is for a solve that takes the place of the open one. The tables of the open spot
are added (`credit_mb`), since they go first. `mem_cap_beside_mb` is for memory
on top of all that is open: a report, a size comparison, Browse's other bet sizes,
the check of My Hands, WHY's private copy, PCFR+'s third arena, a four-player save (read before the open
spot goes). A new caller has to pick one of the two. `SOLVER_MEM_MB` stands in
for both. The Preflop Lab takes 40% for its tables, and no more than 80% of what
there is beside all that is open (`limit_arena_mb`, never under 2,000 MB for that):
the open game stays until the new one is built.

- LINUX AND WINDOWS say what is free, without what GTOpen holds, so there the
  two caps are the same number.
- A MAC keeps little free and squeezes what lies unused in its programs when
  one asks for more. `avail_mem_mb` is what GTOpen can have in all there: what
  Activity Monitor leaves out of "Memory Used" plus what GTOpen holds, and at
  least five eighths of the machine unless they are wired or squeezed already.
  What GTOpen holds is in the number, so a Mac's credit is nothing
  (`gained_mb`). Counted twice, the next spot could be larger than the open one
  by 80% of it. An open game of the Lab is in the number too, but it stays, so it
  is taken off for a spot after the flop (`lab_game_mb`).
- Not to be used on a Mac: the "inactive" pages as free memory (half of what a
  program has just written is among them), the purgeable ones on top of the
  inactive (they are among them), the resident size as what GTOpen holds (memory
  the allocator gave back stays in it).
- Tests: `sysmem`, `tests/mac_memory.rs`, `memory_cap_tests` in the server.

## Re-solves and edited spots

Re-solves and edited spots go on from the last answer (same file, `warm.rs`):

- AFTER A LOCK. `Solver::locks_moved` is set by every change of the locks (and
  by a fit) and cleared by the next round; saves keep it. The solve loops then
  call `restart_after_locks`: the averages are scaled so that the old answer
  counts as `WARM_CLOCK` (20) rounds and the clock goes back to 20
  (`Solver::restart` in `rnr.rs`, `Kept`; the card does the same in
  `GpuSolver::update_locks`). Going on with every old round, as before 1.62,
  took two to three times the rounds, often more than a solve from nothing. A
  solve that still meets its target with the lock goes on as it was (a restart
  would cost it rounds). Scaling the regrets down is worse. So the iteration
  count RESTARTS with a re-solve: use `solves` in `/api/status`, not
  `iteration`, to tell whether a solve ran since (`solvesEnded` in
  `web/js/browse.js`).
- AFTER A PREFLOP POINT LOCK the same happens in the Preflop Lab
  (`PreflopSolver::restart_after_locks`): `/api/preflop/solve` checks the
  accuracy before its first round (`pf_restart_for_locks`) and restarts only
  when the old answer misses the target, on the card in place
  (`PreflopGpu::scale_averages`). The iteration count restarts at 20 too, and
  saves keep `locks_moved`. Three seats, Leafnet, target 0.005 bb: a big lock
  580 rounds in place of 2,550; a spot locked as solved 50 rounds, and about
  500 if it restarted too, hence the check. 50 rounds in place of 20 do about
  as well, 100 and 200 worse. A lock binds the table and the hero alike: one
  changed just before or during hero mode restarts the hero's solve, and the
  table's own when hero mode is off again (`table_locks_moved`). Without that
  the table took 3,800 rounds in place of 730 in the game above.
- LEARNED FLOP VALUES belong to the play they were computed for. What changes
  that play without a round (a lock, hero mode, the trust dial, `keep_learned`)
  calls `leaf_mark_moved`, so the next accuracy check runs the nets again; a
  changed table starts them from nothing (`leaf_reset`), like a new game.
- AGAINST A PLAYER MODEL (`read_villain`) only the hero learns. His regrets
  start from nothing at clock 0 and the averages keep a thousandth, so a line
  nobody plays still shows how it was played. On flops that takes 15 to 20
  rounds in place of 500 to 800, and ends nearer to a long solve than a start
  from his equilibrium regrets. `board_play` (reports) and WHY's private copy
  (`play_sometimes`) restart through the same call. Putting the model on the
  tree is a read-only walk over all cores (`ProfileWalk` in `query.rs`): on
  one thread it took longer than the solve (16 s on a flop of 1.1M nodes).
- AFTER AN EDIT of the spot. `build_spot` hands the regrets of the session it
  replaces to the new solver (`last_answer`) when `Solver::is_near` says so:
  same board, two thirds of both ranges in common, stack-to-pot ratio between
  two thirds and twice the old one, DCFR, no locks, no prizes, and room in
  memory for both. `carry_regrets` leaves the new solver at iteration 0
  ("ready"); `begin_carried` in `start_solve` puts the clock at 20. Hands are matched by their cards (new
  ones start cold), regrets scale with the pot, and when the number of sizes
  differs each new size starts from the nearest old one, sharing its positive
  regret. Very different ranges are WORSE than a cold start, hence the gate.
- NOT for a tree with many sizes: starting it from a few rounds of the same
  spot with fewer sizes gained nothing at 1.1M nodes, lost 15 to 30% on one of
  two flops at 3.4M and won 4 to 16% at 5.6M (RTX 5090).
- Tests: `tests/restart.rs`, `tests/warm.rs`, `resolve_tests.rs` in the server,
  `tests/gpu.rs::gpu_lock_change_restarts_the_averages_in_place`; before the
  flop `preflop_lock_tests.rs` in the server and the tests with `lock` in their
  name in `tests/preflop.rs`, `preflop_gpu.rs`, `preflop_gpu_rnr.rs`. Manual bench,
  old against new with a long solve as the judge: `tests/resolve_bench.rs`.
