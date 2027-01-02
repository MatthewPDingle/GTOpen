# Solving on an Apple silicon GPU

On an Apple silicon Mac `start.sh` builds with this (feature `metal`). The Mac
app that is downloaded (`installer/build.py`) does not have it yet: it waits for
a few people to run it on their own Macs.

## What it covers

- Two-player postflop: Solve Postflop, "Other bet sizes" in Browse, reports, size
  comparisons, My Hands and the hidden solve of WHY.
  Node locks, player models, rake, ICM, bounties, side games, suit symmetry,
  DCFR and CFR+.
- Three-player postflop, since January 2027: Solve Postflop, "Other bet sizes",
  reports and My Hands. Unequal stacks and side pots, rake, ICM, bounties, side
  games, a menu per seat, node locks, player models, a flop solved on after a
  lock, suit symmetry, DCFR and CFR+.
- The Preflop Lab, since January 2027, with two to nine seats: every game the
  page builds, and seven-deuce ([below](#the-preflop-lab)).
- Not covered after the flop, and solved on the CPU: the seven-deuce prize where
  somebody can win it, PCFR+, least-exploitable locks, "trust the read" below
  100%, four players, SIZES in My Hands, shared solves, and trees that do
  not fit in memory (there is no small-number layout as for CUDA). With three
  players also ranges too wide for the memory next to the GPU's cores: on a turn
  all three may hold any two cards when they play for chips, and for prizes 65%
  of all hands each still fit and 80% do not. My Hands' "GPU only" still asks for
  an NVIDIA card.
- The server picks the engine by the size of the tree, `WORTHWHILE` in
  `crates/solver/src/metal/mod.rs` (nodes times the hands of both ranges) and in
  `metal/three/mod.rs` (entries a round walks). Most rivers stay on the CPU.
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

## Three players

`crates/solver/src/metal/three/` has a plan of its own (`plan.rs`): lists of
work per level, over the cards the CPU engine walks. A round goes through them
once per player: the reaches of the player who learned last, all leaves of the
one who learns now, then the values from there up.

Folds and showdowns are nearly all the work. The CPU walks the hands from weak
to strong and keeps running sums. On the GPU no hand may wait for the one
before, so the kernels (`leaves.metal`) add up an opponent's hands by card,
weakest first, and tables per river (`showdowns.rs`) say where each hand of the
player finds what it beats and ties with. All sums stay in the 32 KB next to the
cores. The wider the ranges, the fewer leaves fit there at a time (4, 2 or 1),
and when not even one does the solve is refused before it starts.

A leaf has one of four kernels: `mass` (nothing depends on the player's hand),
`heads_up` (one opponent left), `one_pot`, and `payoff_table` for everything
else a showdown of three can pay. The last costs more than twice the one before.

Prizes also depend on which of the two opponents has the better hand, and a
player who has folded walks the rest of the hand too. That is added in one or
two more kernels, `side_in_order` and `all_in_order` (`orders.metal`, with
tables of their own in `orders.rs`): over the pairs of the opponents' hands that
both beat the player's hand, over those that both lose to it, or over all once
the player has folded. All such pairs are worked out once, then what shares a
card with the hand is taken off. A round takes about 1.7 times as long as for
chips.

- The work goes out in command buffers of about 7 ms, eight at a time, and STOP
  is asked between them. A round that is given up leaves every decision as it
  was or as the whole round leaves it.
- Memory: 18 to 19 bytes an entry, 8 of them for what the solve learns and the
  rest for a round's reaches and values. The one-suit flop below takes 2.9 GB,
  the rainbow one 9.7 GB, beside the CPU solver's copy. `estimate` tells it
  before anything is made, within 5%.
- My Hands picks the widest bet menu that fits (`Gpu::Mac` in the server's
  `hands_three.rs`). An M1 Max is as quick at a flop of three as the limits for a
  graphics card assume, so there the memory decides.
- A new way to pay a leaf goes into `Pay::of`, or into `Pay::by_order` when it
  depends on the opponents' order. `leaves_are_worth_what_the_cpu_says` and
  `prizes_are_worth_what_the_cpu_says` hold every leaf of a tree, at random
  reaches, against the CPU's 64-bit sums.

## The Preflop Lab

`crates/solver/src/metal/preflop/` plays the rounds of the CPU engine
(`preflop/mod.rs`): the same tree, the seats learning in turn, the same averages
and the same accuracy check. The server's side is
`crates/server/src/metal_preflop.rs`.

Covered is every game the page builds: side pots, antes, straddles, splash pots,
rake, blockers and folded cards, the learned flop values, payouts and bounties,
side games, and the older ways to value a flop or a pot of three that saved games
still name. So are frozen seats, player models, locks and the restart after one,
HERO and "trust the read" at any percentage. Seven-deuce has a kernel of its own
(`seven_deuce.metal`), which adds the prize to the chips at each ending.

The CPU solves, and the page says so before the solve:

- games too small to gain (`WORTHWHILE` in `size.rs`, nodes times pairs of
  seats);
- games that do not fit in the memory that is free. The GPU's buffers take about
  twice the game's tables, three to four times with payouts, beside the CPU's own
  copy. There is no large-game mode as for CUDA;
- games with more than 32 choices at a decision (`MOST_CHOICES` in `plan.rs`).

An all-in for payouts with more than eight pots, and a game of more than about
25 million nodes, are refused when the solve starts.

How it works:

- `plan.rs` lays the game out once. A range is a block of 169 weights for each
  action, a value a block for each spot, and every seat has lists of the pots,
  endings and spots it takes part in. `kernels.metal` does the sums.
- A seat's pass prices its pots, carries the values up the tree, updates the
  seat's strategy and sends its new ranges down. Nobody else's ranges have moved
  then, so a round goes down the tree once in all.
- A pot of three is priced with all three hands dealt from one deck, by the short
  form of the exact table (`preflop/three_way.rs`): a range becomes 48 numbers,
  those of both opponents 48 of the seat's, and these every class's part of the
  pot. `exact` does it, 16 pots at a time, because the GPU multiplies fastest in
  squares of 8 x 8 numbers. Where a pair is much of the opponents' ranges,
  `put_right` takes the deals with it from the exact table
  (`preflop/three_way/blocked.rs`). A round and a check do the same.
- Pots of four and more players, and pots of three in games saved with the older
  way to price them, take most of the time. In each of the coupled deck's 1,024
  samples the classes that tie share one integral, worked out by a Gauss rule
  with as many points as the number of opponents needs. A check reads all of the
  samples and a round a share of them, as many as on a card
  (`preflop/sample_steps.rs`) and the very same ones (`preflop/sample_window.rs`).
- How well the cards of the other seats go together, those that folded too
  (`folded_cards`), is one number for each ending of a seat, the same for all its
  hands. `fits` works it out before the pots are priced, and for each decision
  where the seat can fold. `chance` multiplies by it wherever a kernel asks how
  likely the others get here.
- With payouts a seat's value is linear in its chances of the pots. `prizes`
  works out what each pot is worth before the pots are priced. Where it changes
  nothing for a seat which of the others win, that is done once for the whole
  solve; for the rest `matchups` weighs the ranges asked for against each other
  every round, with blockers only the deals that go together. What a split pot of
  two all-in players is worth beyond that comes on top: `split` adds it for the
  two, `prizes` for those who folded. How often the two split is worked out with
  the other matchups, for the ranges of such all-ins only (`tie_rows`).
- A side game other than seven-deuce goes the same way: a pot is worth its chips
  net of rake and the side game's money. The nets' corrections are shares of the
  pot before rake, so for them `gross` puts the rake back (1 with payouts, which
  have none).
- The leaf nets run on the GPU as well (`nets.rs`, `nets.metal`), every 5 rounds
  (`REFRESH_EVERY`) and at a check. Everybody's ranges go down the tree under the
  average strategies, the flops go through a net 256 at a time, and the CPU's
  solver gets what it says of each. It keeps that as it keeps what its own nets
  say (`preflop/leaf_model.rs`, `leaf3.rs`): when they are due, what a check is
  priced with and what a finished solve is left with is decided there, for both
  engines. So the prices are right for whoever browses during a solve, after
  STOP, in a save, and for the CPU should the GPU fail.
- The CPU asks the nets itself with "trust the read" below 100%, where they hear
  about the player that was read and the GPU has the ranges of the mixture, with
  the settings of the research examples, and where a game only fits without them
  (they take 15 to 21 MB). That takes as long as some of the GPU's rounds, so it
  is every 25 then (`REFRESH_EVERY_APART`).
- A command buffer holds about 40 ms of an M1 Max. STOP is looked at between
  them.
- The CPU's solver gets the strategies about every second. Browse shows those,
  and the CPU goes on from them should the GPU fail.

Change what a round, an ending or the accuracy check does in all three engines,
the CPU's, CUDA's (`preflop/kernels.cu`, `preflop/gpu/icm.cu`) and this one, and
run `tests/preflop_gpu.rs` and `tests/preflop_metal.rs`.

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

Three players (`tests/metal_three.rs`): every leaf is within 0.0000004 of the
weight times the chips in play, and the first round of a solve within one part
in 100,000. After as many rounds both engines are as close to equilibrium: a
river after 300 rounds 0.037% of the pot on either, a turn with side pots and
rake after 200 rounds 0.029% (CPU) and 0.031%, a paired turn after 240 rounds
0.046 to 0.049% and 0.047%.

The Preflop Lab (`tests/preflop_metal.rs` lets both engines go on from the same
strategies): after one round regrets differ by 0.00001 bb at most, and the
accuracy check of the same strategies agrees to 0.0001. Later, hands with nothing
to choose between drift apart as they do between any two orders of adding up;
after 66 rounds gaps and values differ by 0.002 at most. How many rounds a whole
solve takes on each stands [below](#speed). What the leaf nets say of a flop is
within 0.00002 of the pot of what they say on the CPU
(`metal/preflop/nets_tests.rs`). The three-player net is told in thousandths how
often a hand is played. Now and then such a number falls on the other side of a
step: in a game with 2,226 flops of three players one correction was 0.00012 apart.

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

Three players, the same M1 Max, 2027-01-02, one pair with little else running (the
CPU's solves had 6 to 9 of its 10 cores), milliseconds a round and for an accuracy
check. The app's solves on the CPU are the 16-bit ones.

| Spot | Nodes | Entries a round | CPU, 16-bit | CPU, f32 | Metal | Metal against the faster one | Check, CPU | Check, Metal |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| river | 187 | 0.06 M | 0.39 | 0.38 | 0.41 | level | 0.7 | 0.9 |
| `turn-tiny`: few hands, short stacks | 1,657 | 0.14 M | 2.6 | 2.5 | 0.82 | 3.1 times | 2.5 | 1.5 |
| `turn-small`: few hands | 7,417 | 0.85 M | 3.3 | 3.2 | 1.4 | 2.3 | 3.8 | 2.0 |
| `turn-side`: side pots | 45,259 | 12.6 M | 48 | 37 | 11 | 3.4 | 83 | 11 |
| `turn` | 64,603 | 18.5 M | 44 | 42 | 13 | 3.3 | 118 | 13 |
| `turn-big`: two bet sizes | 269,698 | 79.6 M | 161 | 155 | 50 | 3.1 | 601 | 46 |
| `flop-small`: one suit, one bet size | 1,837,427 | 153 M | 429 | | 104 | 4.1 | 1,225 | 98 |
| `flop`: rainbow, one bet size | 1,837,427 | 532 M | 1,167 | 1,144 | 339 | 3.4 | 3,645 | 299 |
| `turn-prizes`: `turn-side` for tournament prizes | 45,259 | 12.6 M | 50 | 50 | 18 | 2.8 | 99 | 18 |
| `flop-prizes`: `flop-small` for tournament prizes | 1,837,427 | 153 M | 602 | 581 | 177 | 3.3 | 1,784 | 162 |

A solve takes 0.1 to 0.2 s more to start on a turn and 1 to 2 s on a flop.
`tools/metal_bench.sh 3 3` measures it again.

The Preflop Lab, the same M1 Max, 2027-01-03: whole solves in the app to a gap of
0.005 bb in seconds, GPU and CPU in turns with little else running. Where two times
stand, the game was solved twice or three times on each.

| Game | CPU | GPU | GPU against CPU | Rounds, CPU and GPU |
| --- | ---: | ---: | ---: | ---: |
| four players, 40 bb | 0.8 | 0.7 to 0.9 | level | 200 and 250 |
| six players, 100 bb | 288 to 302 | 133 to 175 | 1.6 to 2.3 times | 900 and 1,050 |
| six players with 40 to 150 bb | 429 | 107 | 4.0 | 700 and 700 |
| final table, six players with 11 to 40 bb | 7.9 to 8.1 | 6.0 to 7.6 | 1.0 to 1.4 | 200 and 200 |
| mystery bounties, six players, 20 bb | 8.4 to 9.2 | 3.2 to 3.8 | 2.2 to 2.9 | 150 and 150 |
| bubble, eight players, 25 bb | over 252 | 142 | over 1.8 | stopped at 359 (0.0067 bb) and 400 |

The very first solve took 2 s more, in which macOS gets the kernels ready. The
example `preflop_metal_bench` times the rounds of a game on both.

## Tests

GitHub checks with every pull request that the engine compiles for a Mac. The
tests need a Mac. GitHub's `macos-15` and `macos-26` machines can run them, but
their virtual GPU calls itself older than it is (family Apple5, no Metal 3):
take that check in `Device::open` out for the try, and expect a queue.

```sh
cargo test --release -p solver --features metal --test metal -- --test-threads=1
cargo test --release -p solver --features metal --test metal_three -- --test-threads=1
cargo test --release -p solver --features metal --lib metal::three
cargo test --release -p solver --features metal --test preflop_metal -- --test-threads=1
cargo test --release -p solver --features metal --lib metal::preflop
cargo test --release -p server --features metal -- metal_ card_lock_tests --test-threads=1
```
