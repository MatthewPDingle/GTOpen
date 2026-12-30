# Exact four-player postflop on CPU

The public entry point is [`solver::multiway4`](mod.rs). Its Rustdoc example
builds a spot, runs CFR and reads the root. The four seats are always in
postflop action order. The API is independent of the three-seat solver.

## Game and queries

- Create `Mw4SpotConfig` with a 3–5 card board, four weighted ranges,
  optional known `dead` cards and `Mw4TreeConfig`. Pass the config to
  `Mw4Spot::new_with_limit`. The limit counts nodes
  after expanding public runouts. `spot.arena_bytes(storage)` estimates
  regrets and average strategies. PCFR+ adds 50% for the last deltas.
  Board tables and per-thread scratch are separate. Spot construction
  checks the addressable size of each arena and its scales, and rejects
  non-finite tournament prices before building the runout tables.
- The root pot is a single main pot, split equally for reference EV.
  Stacks are positive chips **behind**. Each street uses a seat's `bet`
  and `raise` lists. The all-in threshold is a fraction. The effective
  ceiling is the largest amount another active seat can cover. Short
  all-ins only reopen action after the player faces a full increment.
- The topology is shared across runouts. Every ordered public history
  has distinct strategy blocks. The two orders of the same turn and
  river share sorted strength tables. With betting, chance probabilities
  divide by 41 and 40, respectively, minus known dead cards. For flop
  all-ins and check-down equity, the two orders pay the same. Enumerate
  unordered pairs and divide by choose(41 − dead, 2). All eight private
  cards remain unavailable even after a fold.
- A suit permutation must preserve the board, the dead cards and all four
  weighted ranges exactly. At each chance node only permutations fixing
  the ordered path can share a branch. `ensure_symmetric()` fills skipped
  blocks, including the predictions and raw quantization scales.
- `Mw4Solver::new(Arc<Mw4Spot>, Storage)` defaults to DCFR. Set `algo`
  before iterating. At `u32::MAX`, `iterate()` returns false and leaves
  the last complete profile intact. `run` uses an absolute iteration limit,
  reports the last completed iteration on stop and evaluates the average
  strategy. `exploitability()` returns the four EVs and four unilateral BR gains.
  `progress().exploit_chips` is their summed gain divided by four.
  Divide by the **starting** pot for the fraction of pot. Four-player
  CFR has no general guarantee of convergence to Nash.
- Threads share the cards still to come and, on the street the spot starts
  on, the actions of a decision: a river has no cards left. The accuracy
  check also does its four seats side by side. Values are added up in the
  order of the actions, so the thread count never changes a bit. In training
  `fade` replaces the walk where an opponent never comes: every value there
  is zero, but regrets are discounted and averages grow all the same.
- Regret increments are in chips per compatible root deal for each
  hand. The divisor is fixed across all its actions and iterations,
  so fold frequencies and opponent action reach still affect regret.
  Average strategy uses the player's action reach conditional on holding
  that hand. This prevents small priors from stalling regret matching or
  underflowing stored averages. Traversals and queries multiply reaches
  in f64. The public `eval::compatible_mass` and `eval::terminal_cfv`
  take four f64 slices in root combo order and return `Result`. They
  check all lengths, indices and weights before pricing. Terminal CFVs
  are unnormalized. Internal traversals use the same kernels directly.
- `node_view` and `exploit_view` accept concrete `PathStep` actions and
  cards, including suit twins. Hand EV is measured from giving up the
  pot now, so a fold is 0. Players who are out get none.
  Weight range averages by `reach * valid`. If tiny priors underflow the
  shared f32 `reach` or `valid` fields, use the averages from
  `exploit_view` and `solver.compatible_mass(path, seat)` for the f64
  normalizers. Equity is check-down equity in the main pot. `Freeze`,
  `Range` and `Hands` lock a full strategy at one decision. Best responses
  obey locks. An edit materializes suit twins and disables suit reduction
  so asymmetric edits stay local.
- `save(writer)` and `load(reader, max_nodes, max_arena_bytes)` round-trip
  local `GTO4PF01` checkpoints with lock frequencies, compression scales
  and PCFR+ predictions. IEEE bits preserve fractional stacks and prices
  when rebuilding the game. Loading checks decoded blocks, verifies
  suit symmetry within representative boards and restores all dependent
  boards from the representatives. The header limit is 16 MiB. Keep this format
  separate from existing HU and three-seat saves.

## Terminal evaluator

For each hero hand, sum over all **mutually disjoint** opponent triples
compatible with hero and the board. Omit hero's own reach. A folded hand or a
hand ineligible for a side pot still blocks its two cards with its full current
reach.

For each pot, give an eligible opposing hand multiplier 1 below hero, `t` on a
tie and 0 above. A deal tied with k opponents contributes `integral(0..1, t^k)
= 1/(k+1)`. The polynomial has degree at most three, so Simpson's rule at 0,
1/2 and 1 is exact. Half weights are exactly representable in binary. Linear
cases need only the midpoint.

[The pair kernel](pairs.rs) maintains totals, per-card and per-combo weights,
and the cross terms of the two card-incidence vectors. For excluded cards D,
the mass of pairs is the product of the remaining totals minus the dot of the
remaining card counts, plus the same-combo dot. The last term corrects hands
counted as conflicting twice. Expanding this identity gives O(1) queries for up
to four blockers and O(C) updates, where C = 52.

Let `P_i(D)` denote the compatible pair mass of the two opponents other than i,
excluding D. Inserting a hand xy of weight w into i adds `w P_i({x,y})` to
total triple mass T. For hero ab, remove triples containing a, then those
containing b **and no a**. Each removed triple has a unique seat holding the
specified card.

```text
T(ab) = T - sum_i sum_x       W_i(a,x) P_i({a,x})
          - sum_i sum_{x != a} W_i(b,x) P_i({a,b,x})
```

With H hands per seat, the [strength sweep](eval.rs) costs O(CH + C²) time and
O(H + C²) scratch per layer, after sorting the hands once. For fewer than 36
hands in any range, enumerate hero against a short opponent and query the other
two beside four cards. This path costs O(H_hero H_outer + CH + C²).
Both paths evaluate the same polynomial. An extra rank above every hand
prices the investment against the full compatible mass without rebuilding the
tables.

These are the costs of the main kernels. When the exclusion sum would cancel
almost all the mass, the code resums the remaining hands instead of rounding
small probabilities to zero. A recomputed pair costs O(C+H) extra. A recomputed
triple scans one surviving range and queries one pair per hand. In the
pathological case in which all these rescans nest, the conservative bound is
O(H²(C+H)) per layer. No path enumerates all four hands.

Form matched pots at contribution levels. Levels with the same contenders, as
after a fold to a bet, are one pot: each pot costs a showdown. With four seats
there can be a main pot and two contested side pots. A fourth, single-payer
level is uncalled and returned in full. Rake is taken once on matched chips,
capped once and split pro rata. No flop means no drop. All supported roots have
already seen a flop.

ICM uses the existing tournament pricer in bb equivalents, including the finish
ordering of simultaneous busts. PKO takers are winners of the last contested
pot containing the eliminated seat's chips. With a single set of contenders, a
sweep over the strongest live opponent recovers each winner mask by finite
differences in O(H² + CH + C²) before cancellation rescans. When two
opponents can tie that rank, a second increasing sweep prices the remaining
subset. Neither pass subtracts previously inserted weights. With nested pots,
[ordered.rs](ordered.rs) splits every deal by (strength, seat) into its two
lower and two upper hands. Seat order only makes the partition unique. The two
within-pair comparisons plus a tie across the cut select an exact price from
the 75 weak orders. Both directions use subset inclusion-exclusion on the four
blocked cards. Time O(H² + C³), scratch O(H + C³) with about 581 KiB of subset
tables per worker. The separate compatible mass check uses the chip kernel. If
a legal hero hand keeps less than `sqrt(f64::EPSILON)` of the independent mass,
split each inner range's weights into base-8192 digits. Each pair of digits
then admits exact subset arithmetic in f64 (26 product bits, at most 21 bits
for pair counts and 4 for inclusion-exclusion). This protects conditional EV
when a high-weight hand is blocked and a tiny hand survives.

## Reproduction

```powershell
$env:CARGO_TARGET_DIR = "$PWD\target"
$env:CARGO_BUILD_JOBS = "2"
$env:RAYON_NUM_THREADS = "4"
$env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "8"
$env:CARGO_PROFILE_RELEASE_LTO = "off"
# In a fresh PowerShell on the measurement host
(Get-Process -Id $PID).PriorityClass = 'BelowNormal'
(Get-Process -Id $PID).ProcessorAffinity = 0x555
cargo run --release --locked -p solver --example multiway4_bench -- all 5
```

The single `all 5` invocation produces all eight evaluator comparisons,
four solve reports and four convergence traces below. All reporting
modes require at least three samples. Adjust the affinity mask for other
machines. Wall times depend on the machine and other work running on it.

[The benchmark](../../examples/multiway4_bench.rs) builds deterministic
per-seat subsets of a broad preflop range with overlapping hands and 20–100%
weights. H counts each seat's actual unblocked root combos. The evaluator
returns **all H unnormalized CFVs of seat 0** on `Ks9d4c2h8d`. Both sides have
ranks and tournament prices ready. The quartic reference loops over all legal
private deals, with no rank buckets or sampling. It independently settles the
PKO layers 32, 9 and 6 using the shared ICM pricer. Cash is a checked-through
pot of 20. PKO uses the same starting pot and an all-in for 3/6/9/9 behind.

These figures are from before the evaluator read four hands at a time and kept
the masses of folded ranges (PR 601). It takes about half the time since.

2026-12-27, Windows x86-64, i9-13900KF, rustc 1.100.0, GNU target, release with
native CPU, 8 codegen units, LTO off. Measurements are wall time on a shared
CPU at below-normal priority with four Rayon workers and a Windows
affinity mask of `0x555` (six logical CPUs). Times are arithmetic means
[min..max], five samples each with no trimming. The program alternates which evaluator goes
first and reports repetitions, sums, population standard deviations and
individual samples. Speedup is mean oracle time divided by mean fast time. The
bound for every raw value is `1e-5 * 20 = 0.0002`.

| Settlement | H | Fast ms | Quartic ms | Ratio | Max abs. error |
|---|---:|---:|---:|---:|---:|
| Cash | 20 | 0.006368 [0.006316..0.006453] | 0.21560 [0.21269..0.21872] | 33.856× | 7.275958e-12 |
| Cash | 50 | 0.019361 [0.019029..0.019707] | 7.16349 [7.10476..7.19744] | 370.004× | 1.164153e-10 |
| Cash | 100 | 0.048021 [0.047718..0.048698] | 98.98910 [98.22250..99.46780] | 2061.384× | 2.095476e-9 |
| Cash | 200 | 0.146509 [0.143688..0.151057] | 1434.70278 [1431.95820..1438.01870] | 9792.596× | 3.352761e-8 |
| PKO | 20 | 0.077114 [0.075947..0.078785] | 0.24229 [0.24010..0.24566] | 3.142× | 3.637979e-12 |
| PKO | 50 | 0.391978 [0.381669..0.407598] | 9.03201 [8.90152..9.14866] | 23.042× | 1.455192e-10 |
| PKO | 100 | 1.516006 [1.489800..1.554136] | 128.68602 [127.73880..130.64290] | 84.885× | 1.280569e-9 |
| PKO | 200 | 5.828367 [5.725333..5.941467] | 1931.57438 [1915.77760..1942.24560] | 331.409× | 2.607703e-8 |

Each solve starts from scratch. Time includes range generation, game setup, all
iterations and exact BR checks every ten rounds. Stop on the first check at or
below 0.49999% of pot. Each solve reached the same iteration, EVs and gaps on
all five runs, so the minimum and maximum for rounds and gap equal the value
shown. Cash uses DCFR and F32. PKO uses PCFR+ and compressed storage. All use
pot 20. The cash river and turn have 32 behind, a half-pot lead on each street
and at most one 2.5× raise in the game that starts on the river. The turn-start
game has no raises on either street. The flop has 10 behind and check/jam
choices on all three streets. The PKO river has 3/6/9/9 behind, a half-pot menu
and no raises. The outside stack also has prize equity, so the four PKO EVs
need not sum to zero.

| Game | Board | H | Strategy entries | Seconds | Rounds | NashConv/4, % pot |
|---|---|---:|---:|---:|---:|---:|
| River | Ks9d4c2h8d | 100 | 34000 | 0.6207 [0.6188..0.6221] | 60 | 0.34259014 |
| Turn | Ks9d4c2h | 50 | 1692800 | 3.9321 [3.9194..3.9534] | 30 | 0.49969146 |
| Flop | Ks9d4c | 20 | 3074560 | 9.9506 [9.7250..10.1251] | 20 | 0.20020529 |
| PKO river | Ks9d4c2h8d | 50 | 3200 | 0.3062 [0.3013..0.3127] | 20 | 0.45184733 |

<details>
<summary>All five samples and per-seat controls</summary>

Each evaluator time in ms is one batch divided by the repetitions shown. Sums
and population standard deviations use five per-call samples. Solve statistics
use the unrounded times. EV and BR rows list seats 0–3.

```text
cash H=20 fast/15000  0.00634014, 0.00638625, 0.00631619, 0.00645335, 0.00634585   sum=0.03184177  sigma=0.00004810
cash H=20 enum/225  0.21268756, 0.21363600, 0.21461867, 0.21835511, 0.21872267   sum=1.07802000  sigma=0.00247565
cash H=50 fast/2400  0.01970692, 0.01912821, 0.01902917, 0.01947588, 0.01946271   sum=0.09680288  sigma=0.00024799
cash H=50 enum/5  7.19454000, 7.10476000, 7.12978000, 7.19744000, 7.19094000   sum=35.81746000  sigma=0.03861550
cash H=100 fast/600  0.04785617, 0.04774150, 0.04771750, 0.04809033, 0.04869800   sum=0.24010350  sigma=0.00036347
cash H=100 enum/1  98.94210000, 99.17360000, 99.13950000, 99.46780000, 98.22250000   sum=494.94550000  sigma=0.41849699
cash H=200 fast/150  0.14395267, 0.14786667, 0.15105733, 0.14368800, 0.14598000   sum=0.73254467  sigma=0.00273142
cash H=200 enum/1  1433.75470000, 1431.95820000, 1437.36760000, 1438.01870000, 1432.41470000   sum=7173.51390000  sigma=2.52045536
pko H=20 fast/625  0.07783872, 0.07878544, 0.07594736, 0.07683200, 0.07616592   sum=0.38556944  sigma=0.00106380
pko H=20 enum/225  0.24009644, 0.24296533, 0.24565867, 0.24108844, 0.24161956   sum=1.21142844  sigma=0.00192400
pko H=50 fast/100  0.38166900, 0.40759800, 0.38958700, 0.39106700, 0.38996700   sum=1.95988800  sigma=0.00849530
pko H=50 enum/5  9.01284000, 9.01692000, 8.90152000, 9.14866000, 9.08010000   sum=45.16004000  sigma=0.08190569
pko H=100 fast/25  1.52269600, 1.55413600, 1.48980000, 1.51920000, 1.49420000   sum=7.58003200  sigma=0.02311325
pko H=100 enum/1  130.64290000, 127.73880000, 127.84580000, 128.36470000, 128.83790000   sum=643.43010000  sigma=1.05440872
pko H=200 fast/6  5.77346667, 5.72533333, 5.80980000, 5.94146667, 5.89176667   sum=29.14183333  sigma=0.07846753
pko H=200 enum/1  1915.77760000, 1937.70850000, 1934.58030000, 1927.55990000, 1942.24560000   sum=9657.87190000  sigma=9.23246692

river seconds   0.618753, 0.622025, 0.620544, 0.622147, 0.619868   sum=3.10333620  sigma=0.00129235
river EV         -1.225588907, -0.031972640, 0.026731522, 1.230829945
river BR gains   0.068072102, 0.069597902, 0.067629854, 0.068772253
turn seconds   3.953375, 3.929998, 3.925886, 3.919389, 3.931869   sum=19.66051560  sigma=0.01146546
turn EV         -0.587241128, -0.114881881, -0.188051556, 0.890174482
turn BR gains   0.103386486, 0.114777029, 0.084767258, 0.096822398
flop seconds   10.062109, 9.894061, 9.724989, 9.946622, 10.125074   sum=49.75285390  sigma=0.13927546
flop EV         -0.463859353, 1.132051640, -1.166554298, 0.498362881
flop BR gains   0.072998097, 0.035398895, 0.022007503, 0.029759738
mtt seconds   0.312654, 0.308958, 0.304525, 0.303402, 0.301267   sum=1.53080570  sigma=0.00410399
mtt EV         -0.582223963, -1.174280098, -0.540603459, 1.421502062
mtt BR gains   0.117761564, 0.067933285, 0.081516137, 0.094266881
```

</details>

### Convergence past the stopping point

The program checks an untrained solver at round 0 outside the timer,
records every timed check, then continues the last sample for 20 untimed
rounds. The table shows NashConv/4 as a percent of the starting pot.
On the cash river the gap rose from 0.716718% at round 30 to 0.876036%
at round 40.

| Game | Start | 10 rounds before | Stop | 10 after | 20 after |
|---|---:|---:|---:|---:|---:|
| River | 58.782445 | 0.527473 | 0.342590 | 0.251288 | 0.190154 |
| Turn | 68.834490 | 1.215030 | 0.499691 | 0.286780 | 0.185233 |
| Flop | 17.474312 | 1.196773 | 0.200205 | 0.083708 | 0.043374 |
| PKO river | 13.847699 | 1.335741 | 0.451847 | 0.295715 | 0.222852 |

## Verification and integration

The unit tests price concrete four-hand deals using a separate pot-peeling
oracle and compare both the masses and every seat's raw CFV. Coverage includes
all 15 live masks, the 75 weak orders, weighted overlaps, dead and board cards,
equal and unequal stacks, ties, capped and uncapped rake, simultaneous bust
ordering and split bounty takers. A separate recursive oracle carries concrete
deals through the betting game and maximizes only after grouping by hero hand.
It checks EV and BR with and without locks. The full-deck board chop also
checks the exact count of 792,432,887,400 ordered private deals. The all-in
flop test compares unordered suit orbits with two literal, ordered public
draws. A PKO test divides a tiny raw counterfactual value by the compatible
mass before comparing prices. Other tests exercise a three-way WTA chop
with only a 1e-22 compatible tail, the half-probability jam of AA:1e-45,
malformed public calls, allocation limits, overflowing payouts and damaged
checkpoints.

For an HTTP follow-up add a distinct session variant, use the same
one-postflop-session rule and apply node and arena budgets before allocating.
Map the existing action/card paths to the four-seat views and version the
four-seat checkpoint separately. For GPU work, batch independent public boards
and payoff tables, preserve the blocker and tie semantics, and compare per-hand
values and whole-game BR against these CPU controls before changing automatic
engine selection.
