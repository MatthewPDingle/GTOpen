# How solves start, stop and compare sizes

Size sweeps, warm starts, the quick first pass, accuracy checks, re-solves after a change, and how the graphics card is made ready. Part of the notes for agents; the rules for every change are in [AGENTS.md](../../AGENTS.md).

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
round 20 a solve of two players, or of three from the flop, still forgets fast
(`Discounts`). The solver then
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
Preflop Lab, where Leafnet has just refreshed). From the last checks it works out when
the gap will reach the target (a straight line in log round / log gap), goes 85%
of the way there, and never further than half the rounds done or four grid
steps. So a solve ends at the round where a check at every grid point would end
it. Rounds and gaps are all it looks at, never the clock, so a solve ends at the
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
  from after the flop). Since 2 January 2027 the nets run ten times as often and a
  game needs about half the rounds. The powers still fit: off by 1.20 on average on
  two games where they say anything, and by 1.17 and 1.06 on the same two before.
  (On the processor. What the next section measured on cards was before that too.)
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
  (`Run::new_pace`). In the Preflop Lab a game with pots of four players and more
  (of three, too, in a game from before January 2027)
  learns on a share of the sample deals, and on more of them as it gets closer (see
  the next section; `Run::learns_on`). A round takes about as long as 128 deals more
  than it reads (`BESIDES`), and under 0.015 bb, after round 500, the gap falls to
  about the power 1.25 (`HELD_UP`). On ten games on a T4 the time was off by a
  factor of 1.4 on average. At worst it was 3.4 times too long or a quarter of the
  truth, both in a bounty game that stood still before it read more deals. (All
  measured while pots of three were on sample deals too.)
  An accuracy check goes through all samples too, but it does not say how long
  such a round will take: a round skips the lines nobody plays, so it took 0.13
  to 0.7 of a check.

To judge a change: solve with `check_every` 10 (50 in the Lab), which records the
gap at every grid point, and play the rule on what came out.

## How many sample deals a round reads

In the Preflop Lab, pots of four players and more are priced on 1,024 fixed sample
deals. (Pots of three, too, in a game from before January 2027, and in the table
below.) Accuracy checks read all of them, so the gap on screen is exact. A learning
round reads a share, a different one every round. On a card each seat goes through all
deals before it reads one again (`preflop/gpu/sample_rotation.rs`). `SampleSteps`
(`preflop/sample_steps.rs`) says how many:

- BY THE GAP. 32 from 0.015 bb on, then 64, 128 (from under 0.006), 256, 512, and all
  under 0.0008. A game for prizes never reads fewer than 64.
- WHEN IT STANDS STILL. Noise makes a gap fall to about the power 0.3 to 0.9 of the round
  count, where a healthy game shows 1.4 to 2.5. So a game under the power 1.2 since its
  last step reads twice as many from there on. Mystery bounties need it: two of three
  on a T4 never got to 0.005 bb before (0.011 and 0.031 after all 6,000 rounds). A
  solve that goes on after STOP keeps what it learned; one opened from a save does not.

Seconds to 0.005 bb on a T4, with 64 deals and then all (before) and with the steps:

| Game | Before | Steps |
|---|---|---|
| Cash, six seats, 100 bb | 90 | 24 |
| Progressive knockout, six seats | 48 | 14 |
| Final table, six seats | 14 to 17 | 5 |
| Mystery bounty, six seats, 12 / 20 / 30 bb | never / never / 28 | 7 / 28 / 8 |
| Final table, eight seats | not in 205 (0.0056) | 106 |
| Cash, eight seats, 150 bb, few raises | 32 | 11 |
| Mystery bounty, eight seats | not in 424 (0.046) | not in 435 (0.025) |

Starting bounty games at 128 was up to twice as fast for two of them and up to 70% slower
for a third. Starting them at 32 was worse in both tried (20 and 76 seconds instead of
13 and 31): the first rounds lead them astray.

Like the checks it goes by rounds and gaps, never by the clock. To judge a change:
`large_game_bench` with `BENCH_SAMPLE_STEPS=1`, or `check_trace`, which records how
many deals each round read; try a mystery bounty as well as a cash game.

ON THE PROCESSOR the steps are the same, but not every pot reads as many
(`preflop/sample_share.rs`): one that counts reads four times the step's deals, and one
that hardly ever comes up 8 of them. A round then takes hardly
longer when it reads more: 256 deals instead of 128 cost 10% in small games and nothing
in big ones (`BESIDES_ON_PROCESSOR`, for the time left). The
checks leave out deals of the rarest pots as well, which moved no gap
near the target by more than 0.000001 bb (eight games of four to eight seats; far from it,
0.00004 of a gap of 2.3). Seconds to 0.005 bb on an M1 Max that did nothing else, checks included:

| Game | Every deal | Share | Rounds, every deal and share |
|---|---|---|---|
| Cash, four seats, 40 bb | 1.7 | 1.1 | 275 and 275 |
| Cash, five seats, 40 bb, limps | 7.2 | 3.5 | 350 and 350 |
| Final table, six seats | 11.3 | 5.1 | 200 and 175 |
| Mystery bounty, six seats, 20 bb | 10.5 | 3.8 | 125 and 125 |
| Cash, six seats, 100 bb | about 470 (a round 0.60) | 195 (a round 0.19) | 750 with the share |

Time such a thing with the repository's own release profile. A build without link-time
optimization prices these pots several times slower and makes the share look better than
it is.

Reading twice or eight times the step's deals in the pots that count instead of four
times made no clear difference: to 0.001 bb the three smaller games took 750, 975 and 425
rounds with twice, 775, 950 and 450 with four times, 700, 950 and 475 with eight times,
and 850, 925 and 400 on every deal.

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

Those sums exist twice. `Pairs` is for every processor; `wide::Table` in
`eval.rs` is the same for processors with AVX2 and FMA (nearly all PCs, picked
while the program runs, so the plain build of the installers has it too) and
reads four hands at a time. The walks are written once, for the trait `Sums`.
Whoever changes the arithmetic of one changes the other: both have to add the
same numbers in the same order, and `both_tables_give_the_same_bits` fails when
they do not. That test needs a processor with AVX2, and Macs use `Pairs`.
`cargo test --release -p solver --test mw3_eval_perf` counts every kind of end
by hand; with `--ignored` it times spots instead, for two versions in turn.

With tournament prizes, or a side game, it also matters which of the two
opponents is ahead. That takes one or two more walks (`side_in_order`,
`Order`), and a player who has folded walks the rest of the hand too, so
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
  the others still do. Not with ICM, where it matters who wins the chips. On a
  card a solve that begins after a fold (Other bet sizes) makes the walks of a
  round for the two who are left only (`learners` in `multiway/gpu.rs`).
- The accuracy check prices the best response and the average strategy in one
  walk per player (`EvalMode::Both`).
- Threads share out big action branches near the top of a walk (bounded so
  nested splits stay shallow) as well as the cards of a chance node, so wide
  rivers and turns use more than one core while small spots stay on at most four
  threads. Those four are a pool of their own (`FEW`), also on a small processor:
  among the threads of a big flop that solved beside it, a river waited up to a
  second for its turn.
- With two players the cards and the bets of a turn are shared out, and a river
  runs on one thread. `Sweep` in `scratch.rs` limits the threads by the size of
  the spot: 4 for a small turn, 16 for the others, all of them for a flop. On a
  5950X with 16 threads (31 Dec 2026) turns took 11 to 26% less time than with a
  limit of 8; 32 threads were no faster than 16.
- With two players every walk that comes to a river prices its endings four at a
  time (`river.rs`). A new kind of walk can do the same: `Solver::way` takes the
  opponent through the river, `Way::pays` prices what comes out, and the walk then
  asks for the endings in the order of the tree. What an ending pays is still
  written once, in `game.rs` and `seven_deuce.rs`. The test
  `a_solve_is_the_same_however_its_rivers_are_taken` holds it to the walk decision
  by decision, which bigger rivers still take.

`multiway_bench` on an M1 Max with the spots in `bench/multiway/`, billions of
cycles before and after: `river_srp.json`, 100 rounds, 84 and 0.9;
`turn_srp.json`, 30 rounds, 771 and 56, and 5 rounds with prizes of 50, 30 and
20, 379 and 195 (from when the order was still counted hand by hand);
`flop_srp_lean.json` with stacks of 160 (904M entries), 1 round, 3,450 and 258.
Each with the check at its end. `/usr/bin/time -l` counts cycles, which hold on
a busy machine where seconds do not.

On an NVIDIA card the same work is in `multiway/kernels.cu`. A check is one walk per
player there too (`up_both` in `multiway/gpu.rs`): the values of his average lie in his
own reach buffer meanwhile, which nothing reads while he is priced, and his reaches are
worked out again after it. `gpu_one_walk_checks_like_two` compares it with a walk for
each. Time a change to it
on wide ranges too, a turn and a flop: a look-up (`card_sums`) that looked fine
on narrow ranges made wide turns 15 to 20% slower, until it skipped the sums
nobody asks for.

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
- THREE PLAYERS: a solve is kept in full numbers (`Storage::F32`) where they fit,
  on the card and on the processor. They take twice what the build checked, so
  `has_room` in `multiway_api.rs` asks again as the solve starts, and without the
  room it stays in 16 bits (`full` in the reports and My Hands, for the card
  only). `tree.arena_mb` then says what is held, and `arena_credit_mb` goes by it.
- TWO PLAYERS: the open spot too goes over to full numbers as its solve starts,
  where the cap has room for two copies of them, as WHY's private copy takes one
  (`solve_in_full`). On a card that is after the solve is there, and only if it
  runs in full. The new arrays are made in the background while the card works
  (memory is handed out page by page at the first write, on Windows slowly), and
  its first copy fills them whole: nothing goes over from the old ones, which
  come back if the copy breaks off (`FullNumbers`). Before 1.126.10 both cost the
  first solve of a flop 0.2 to 0.4 s of 1.6 to 2.7 on a 5090; what is left is
  less than 0.1, for writing twice the bytes. An opened save waits for its next
  solve too: it loses nothing in 16 bits. Reports, size comparisons and My Hands
  pick by the same policy before they start (`StoragePolicy::choose`).
- THREE PLAYERS ON THE CARD: the answer comes back in the numbers the card solved
  in. A copy fills the arenas the solver already has
  (`MwGpuSolver::sync_to_cpu`). Do not fill a second solver beside the open one:
  until 1.124.2 a solve took four times what Setup said that way, and Linux
  ended the app. `to_cpu` is for a solver that has no copy yet.
- Tests: `sysmem`, `tests/mac_memory.rs`, `memory_cap_tests` and `room_tests` in
  the server, `gpu_copies_into_the_arenas_there_are` on a card.

## Decisions with one action

A player who can only check has nothing to learn, so with two players such a
decision has no entries in the arenas: its `data_offset` is `NO_DATA`
(`tree.rs`). It is still a decision with one child, which Browse shows and which
can be locked. Everything that reads or writes arenas by node, on the processor
or on any card, asks `Node::has_data()` first and passes reach and value straight
through. In a kernel that is `node_na[n] == 1`; the plan's `node_data_off` holds
`u64::MAX` there. A new engine that forgets it writes over another decision.
A fit there (Least exploitable) has nothing to do, so the card gets none
(`GpuSolver::update_fits`): until January 2027 it refused the whole solve.

After a street that ends where nobody can bet any more, the rest of the board is
dealt as after an all-in call (`any_bet_possible_from`), so Browse goes on to the
next card without showing Check, Check. Saves from before 1.119.1 keep the shape
they were made with (`TreeConfig::single_action_rows`), and so does the data
pool's memory estimate, which decides what a job draws. Programs before 1.119.1
refuse newer saves ("does not fit its tree"). With 16-bit numbers on the card the
two shapes round differently, because the rounding is drawn by node number.

The bench flop takes 2.9% less arena memory, and a spot whose turn and river are
checked down hardly any. The answers are the same. Tests: `tests/single_action_nodes.rs`,
`tests/metal.rs` on a Mac, and `a_fit_where_there_is_one_action_changes_nothing` on
a card.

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

## The card's programs after an update

- NVIDIA's compiler (NVRTC) and the card's driver turn each `.cu` file into the
  card's own code the first time a solve needs it, and keep that on disk, in the
  folder `CUDA_CACHE_PATH` names. So the wait is there once: after an update that
  changed the files, after a new driver, on a new PC.
- `card_ready.rs` in the server makes them all right after the start, in a second,
  hidden run of the same program (`gto-server --prepare-card`, and
  `programs::make_ready` in the solver). Seconds to the end of the first round on
  a Tesla T4 in the cloud, January 2027, with nothing on disk:

  | | built here, before | after | installed, before | after |
  |---|---|---|---|---|
  | six-max Preflop Lab game | 14.4 | 0.4 | 6.6 | 0.07 |
  | the same, 10 s after the start | 14.4 | 6.5 | 6.6 | 0.3 |
  | the same, at once | 15.1 | 15.3 | 6.9 | 7.1 |
  | river | 1.4 | 0.07 | 0.6 | 0.01 |
  | the same, at once | 1.4 | 1.5 | 0.6 | 0.7 |

  All 25 programs take 66 s there (installed 30 s), the ones most games need first.
  When all is on disk the second run ends after 1.5 s (0.2 s), and every other
  start is as quick as before. On Windows with an RTX 5090 the first run took 65 s by
  hand, and 99 s behind a server on a busy PC (it has less priority than the rest).
- It is not done in the server itself. Pull request 677 began that way: the driver
  let a solve started meanwhile wait for its other work (an installed GTOpen's
  river 2.6 s instead of 0.6), a program that could not be made stayed missing
  until a restart, and on AMD a crash of the compiler closed GTOpen.
- `share::make_way` ends the second run before anything the user starts. The solve
  makes what is still missing, the next start the rest. A new way to start a solve
  must call `make_way`, as for what is solved in the background.
- NVRTC before CUDA 12.9 keeps nothing, so nothing is prepared with it in a
  checkout: every start would do all the work again. The files of an installed
  GTOpen only need the driver. AMD cards are left alone (next section).
- To see it: `gto-server --prepare-card` in a terminal prints every program and its
  time, or why nothing was prepared. An empty `CUDA_CACHE_PATH` is a PC after an
  update.

## Random games for the GPUs

`tests/random_postflop.rs` (two players) and `random_three.rs` make up spots by
number and give each to the processor and to the GPU. From the same strategies one
round has to do the same sums on both, and both have to measure the same accuracy.
The spots mix what the other tests try one by one: locks, player models, the trust
dial, solving on from a spot, prizes, side games, side pots, rake, suits alike,
both storages and every way a card has to save memory.

```sh
cargo test --release -p solver --features gpu --test random_three -- --ignored --nocapture
```

- `rocm` for AMD cards, `metal` for a Mac (two players). Run them by hand after a
  change to that engine: a kernel, a plan, a table the host sends to the card. The
  300 games take two to five minutes, `SOLVER_RANDOM=1000` plays more. Fewer find
  little: a rare mistake shows in one game of 300.
  A new option of a spot belongs into their `spot`, or nobody throws it.
- They come on top of the other GPU tests and replace none. Not covered: a lock, an
  edit or a restart while the card solves, the quick first pass, four players and
  the Preflop Lab.
- A game that goes wrong is printed with its number and its settings, and
  `SOLVER_RANDOM_FROM=number SOLVER_RANDOM=1` plays it alone.
- Side games and the prize for 7-2 are thrown with dice of their own, so a number
  is still the game it was before there were any. `SOLVER_RANDOM_SIDE_GAMES=1` and
  `SOLVER_RANDOM_PRIZES=1` give one to every game without payouts.
- Two numbers may differ without a fault. A hand with nothing to choose between
  has regrets of exactly zero in one engine and of next to nothing in the other,
  and so plays another way; whoever learns after it is not compared (`same_round`).
  And a hand that holds a card of the board has numbers that nothing reads.
- Where a card keeps its numbers in steps, the processor starts from what the card
  has of them: what is too little for a step is gone, and such a hand plays evenly.

## AMD cards

- The card engines (`gpu/` for two players after the flop, `multiway/gpu.rs`
  for three, `preflop/gpu.rs` for the Preflop Lab) speak to `crate::device`,
  not to cudarc. With feature `gpu` alone that IS cudarc; `rocm` puts AMD's HIP
  behind the same names (`hip/`); with both, the card that is there decides at
  run time (`device_either.rs`). What the two share is behind feature `card`.
  The kernels are one text for both, with `hip/prelude.h` in front on AMD.
- Six cards passed `hip-check`, as their owners report (issue 483,
  December 2026): an RX 6800 XT (switz, the first commit of PR 498), an RX 6800
  (FakeGodMTT, v1.121.0), an RX 5700 XT with 8 GB (sietseromijn, v1.121.1, and
  the first of the test commands in amd-cards.md) and an RX 9070 XT (gag0712,
  v1.121.0 with PR 562, and the server's tests too) on Windows, and an RX 9070 with
  ROCm 7.2 (juanda-097, v1.126.1, and the second of those commands) and an RX 6800S
  laptop with 8 GB and Ubuntu's HIP 7.1 (AV3RG, v1.126.12) on Linux.
  All that follows is from that RX 9070 XT with an earlier version, in the fork
  gag0712/GTOpen: every check and test, at the speeds in
  [amd-cards.md](../amd-cards.md). "Solve further" in Browse and `solve-cli upi`
  came later: nobody has reported them from a real card yet.
- On Linux `start.sh` chooses the build and `sdk_folders` in `hip/library.rs`
  loads the libraries. Both have to look in the same places. ROCm 10 installs to
  `/opt/rocm/core-10.2` and leaves nothing in `/opt/rocm/lib`, as its users say.
  Ubuntu's `libamdhip64` has no RUNPATH, so in a folder of its own the loader does
  not find `libhsa-runtime64` beside it: `start.sh` adds the folder that
  `HIP_PATH` or `ROCM_PATH` names to `LD_LIBRARY_PATH`.
- `hip::check::passed` makes a card prove itself before its first solve, once for
  every set of kernels; one that computes something else is not used and the CPU
  solves, with the reason. Do not take that out: the other cards are untried. A
  card that gets the two-player check wrong is used for nothing, one that gets
  another wrong only not for that. The checks solve boards with like suits too:
  a kernel of its own copies what those branches learn.
- AMD's libraries can end the program that calls them, and what a user has not
  saved with it. So the server first has a second run of itself
  (`--try-amd-card`, `hip/apart.rs`) do whatever is new to this driver and this
  build: load the libraries, compile, check. What that one does not live through
  within five minutes is not used. `cache/amd_card_tried.txt` notes what went
  well. `solve-cli` and the tests go without it, but for `tests/hip_apart.rs`.
- The kernels need waves of 32 threads. A card or a build with 64 is refused in
  words, for every engine.
- An AMD card gives a block 64 KB of shared memory, NVIDIA's newer ones more and
  its GTX 900 and 1000 series 48 KB. Three players with any two cards each need
  47 KB for a showdown and 56 KB with tournament prizes
  (`plan_blocks_fit_the_shared_memory`). A spot that needs more than the card has
  is solved on the CPU and the note says why. The Preflop Lab needs at most
  10 KB.
- The ends of a three-player hand are in `multiway/ends.cu`, which comes after
  `multiway/kernels.cu` in the text the compiler gets. What makes such kernels
  slow on an AMD card:
  - Reads of an address that can lie in shared memory or not. A kernel that
    chooses its layout while it runs has nearly all of its reads of that kind.
  - Searches, where every number is waited for before the next one is asked for.
  - Much shared memory for a block: fewer blocks run at the same time.
- Tried there and left out: 128 threads instead of 256 for a showdown (slower),
  `-mcumode` (two players 2 to 5% faster, three no difference) and stores past
  the caches (`__builtin_nontemporal_store`: up to three times as fast in a
  kernel that only writes, slower in a solve).
- For RX 5000 and 6000 cards AMD's compiler (ROCm 7.2) fails on
  `gpu/kernels_q.cu` with its usual optimization, so `hip/nvrtc.rs` asks once
  more with `-O1`.
- The kernels are compiled on the player's computer by the compiler that comes
  with AMD's driver (comgr, `amd_comgr_3.dll`), asked in the two steps AMD's own
  hipRTC takes (`hip/nvrtc.rs`). hipRTC and HIP's headers come with AMD's SDK
  only, so `prelude.h` has the names the kernels use. A kernel that needs one
  more of CUDA's names needs it there too.
- Two pairs of AMD's libraries work: runtime 7 with compiler 3, and 6 with 2.
  The second is all that drivers from before May 2026 have, and the ones AMD
  still makes for RX 5000 and 6000 cards. That compiler has other numbers for
  what it is asked and does not know every word 3 knows, so after a change of
  the kernels both have to take them. The one in the driver of December 2026
  calls itself 2.9 and goes by the numbers of 3: asked with the old ones it ends
  the program. `Compiler::new_numbers` finds out which it is, not the version. A
  new driver on Windows has both pairs, and the RX 9070 XT passes with either:
  `SOLVER_HIP=6` takes the older one, for tests. On Linux the compilers run
  without a card, in a container with the packages `comgr`, `hip-runtime-amd`
  and `rocm-device-libs` of ROCm 6.2.4 and 7.2:
  `--lib amds_compiler_takes_every_kernel -- --ignored`.
- When Windows restarts the driver, AMD's runtime says nothing: every call goes
  on to succeed and does nothing (its waits report it since November 2026, in
  HIP's source). So after every copy to the host the card has to write a number
  and give it back (`Pulse` in `hip/driver.rs`).
- After a change of the kernels or of `prelude.h`: `tools/hip/compile_kernels.sh`
  (any clang with the amdgcn target, no card). After a change of the host code:
  `tools/hip/standin/README.md` runs it on a Mac without a card, for either make.
  A new cudarc call in one of the engines needs its twin in `hip/driver.rs` and
  `device_either.rs`. The parts for Windows (`hip/windows.rs`, `gpu/wddm.rs`)
  are compiled by `tools/check-windows.sh` on any other system.
- Tests: `tests/hip.rs` and, on the card, `tests/gpu.rs`, `gpu_fit.rs`,
  `gpu_kernel_parity.rs` (the first to run after a change of `gpu/kernels.cu`),
  `gpu_kernels_q_parity.rs` (the same for `gpu/kernels_q.cu`, small numbers),
  `gpu_rnr.rs`, `first_pass.rs`, `river_games.rs`, `river_oracle.rs`,
  `preflop_gpu.rs`, `preflop_gpu_rnr.rs`, `--lib gpu::` and
  `--lib multiway -- --ignored --skip write_the_small_save_of_today`, with
  `--features rocm` and `--test-threads=1`; and the server's with `-p server
  --features rocm`. That took about half an hour on the RX 9070 XT.
  `solve-cli hip-check` is what a user runs.

### The Preflop Lab on AMD

- **Sets of kernels.** `allowed` in `preflop/gpu.rs` lists the ones a game can
  use: `Lab` for every game, and one each for different stacks, blockers,
  prizes, seven-deuce, the trust dial, the two-player net, the three-player net
  and the payout net. A new kernel file needs a set, a small game that uses it
  (`hip/check/lab.rs`) and a line in `kernel_texts`, which the check compiles.
  Every text has to be the same for all games, so that they can be compiled
  before anybody plays one. The test `no_program_is_forgotten` finds a file that
  is in no list.
- **Games of the check.** A small game always gets the fastest plan. The plans
  for a card with little room are asked for by name (`new_packed`, `new_bare`,
  `new_unpacked`, `new_large_pinned`). Together the games run every kernel the
  app can start.
- **What stays on NVIDIA**: the research engines (`preflop-research` does not
  build together with `rocm`), the research programs in `examples/`, and the
  tests that measure time or memory with CUDA's events, pools and error names.
- How the work is cut up was measured on NVIDIA cards. On the RX 9070 XT the
  plans come out in the same order of speed.

### The time limit of Windows

- Windows restarts a graphics driver whose card does not answer for about two
  seconds, and what the card was doing is lost. AMD's runtime collects up to 256
  launches and hands them over as one piece. In a big Preflop Lab game that can
  be more than ten seconds of work (an estimate).
- So `hip/driver.rs` waits for the card after a number of blocks of threads
  (`Piece`), for all three engines and on every system. How long a block takes
  depends on the card and the kernel, so it begins with 250,000 blocks, takes
  half as many after a piece of more than 0.25 seconds, and twice as many, up to
  2 million, after one of less than a quarter of that. The wait costs less than
  a hundredth of a piece.
- The longest piece on an RX 9070 XT was 0.08 seconds on a three-player flop of
  8.3 GB and 0.05 in the Lab (the two speed lines of `hip-check` say it), and 0.5
  and 0.15 while another program kept the card busy. No launch is cut in two, so
  a card many times slower can still get near the limit. That PC allows its
  driver 20 seconds (`TdrDelay` in the registry). The usual two held in
  `hip-check` on the RX 6800 XT (longest piece 0.09 seconds), the RX 6800 (0.12)
  and the RX 5700 XT (0.16); a long solve with them has not been reported. The
  RX 6800S took up to 0.56 seconds under Linux, on the three-player flop.
- AMD's runtime asks Windows not to watch the time, and Windows can interrupt a
  launch when hardware scheduling is on. Nobody has seen either hold here, so
  do not count on them.

### Memory other programs use

- On Windows AMD's driver calls everything free that this program has not taken
  itself, a game's memory too. Windows gives a solve what it asks for all the
  same and moves what does not fit to the computer's own memory, which slows the
  card many times: with 13 of 17 GB taken by another program a two-player flop
  took 373 ms a round instead of 49.
- So `hip/windows.rs` asks Windows how much others use, and every engine first
  plans with the rest (`left_by_others` in `gpu/mod.rs`): in more card groups or
  in smaller numbers, which cost much less. Only a spot that does not fit into
  the rest gets the old budget. DXGI's answer to the same question is no use: it
  promises nearly the whole card.
- Only a 16-bit store can be solved in smaller numbers, so a flop of a report or
  of My Hands that does not fit beside other programs gets one (`beside_others`
  in the server). The open spot, kept in full numbers since its last solve, goes
  back to one when the card no longer takes it whole (`needs_16_bits`). Never
  without a card, and not for good when the card refuses that too: the processor
  goes on from the full numbers, or a player model moves the wrong hands.
- What is free need not be in one stretch, and `hipMalloc` on Windows wants each
  block in one: with 14.5 GB free there was room for 16 blocks of 512 MB, or for
  three of 2 GB. A block without a stretch lies in the computer's memory, and no
  call says so. The only sign is Windows' "Shared Usage" of this program, which
  grows by it. `hip/pieces.rs` looks there before and after each block of 16 MB
  or more, and makes one that went astray again: memory by the 16 MB
  (`hipMemCreate`), put behind one range of addresses (`hipMemMap`). Of those
  12.6 GB went into the same 14.5, and a solve of 12.1 GB takes 99 ms a round
  there instead of 434. Every piece is written and read once before it is used.
- `SOLVER_PIECES=<KB>` makes every buffer of pieces of that size and
  `SOLVER_PIECES=0` none, for tests. Run the engines' tests with 2048 after a
  change of it: a copy, a fill or a kernel that takes a buffer for one block of
  the driver shows then.
- AMD's runtime gets two settings before it loads (`settle_runtime` in
  `hip/library.rs`), unless the computer has them already.
  `GPU_NUM_MEM_DEPENDENCY=0`: it lets a kernel start before the last one is done
  when the two name different blocks, and two pieces of one buffer are different
  blocks to it. `GPU_RESOURCE_CACHE_SIZE=64`: it keeps freed blocks for later, up
  to an eighth of the card.
- NVIDIA's driver has the same blind spot on Windows. There `gpu/wddm.rs` asks
  NVIDIA's own library (NVML) what is really free, and that is what
  `device::memory` gives.
- `SOLVER_GPU_LEFT_GB` says how much is left, for tests, on any card.
