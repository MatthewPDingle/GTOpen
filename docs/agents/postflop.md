# Postflop API and player models

The two-, three- and four-player endpoints, player models after the flop and position names. See [AGENTS.md](../../AGENTS.md) for the rules that apply everywhere.

Only one postflop spot can be open. The build and load routes under `/api/`,
`/api/mw/` and `/api/mw4/` validate first, then use `replace_postflop` to stop
the previous worker and install the new session. Keep the replacement under
the same gate even across player counts. GET `/api/saves` lists all formats
as `{name, players, bytes, saved, rev}`, the newest first. Two files with the same
name can have different counts. The page also reads older servers' separate lists.

## Two players

`/api/spot` (build; refuses over-budget trees), `/api/solve`, `/api/status`,
`/api/node` (per-hand strategy/EV/EQ; `valid` = blocker-adjusted opponent mass —
weight range aggregates by reach×valid or EV_OOP+EV_IP≠pot), `/api/exploit`
(best response), `/api/lock` (node locking; `lock_path_own: true` also keeps the
locked player's own earlier decisions on the line as solved, `lock_path: true`
keeps both players'), GET `/api/locks/list` (every lock with its path, player,
actions and reach-weighted frequencies; the Browse tab's list of locks) and
POST `/api/locks/clear` (one undoable edit), `/api/save`|`load`, `/api/runouts`,
`/api/resize` (solve on from one decision with other bet sizes,
[details](browse-and-page.md#the-other-bet-sizes-box)),
`/api/reports/*` (batch flop reports; `/api/reports/lines {name, line}` reads a
finished report at any node — `a<i>` per action, `c` per any-card step). The
web UI at :3737 drives all of it. `/api/stop` returns when the solve has ended;
a stopped solve measures its exploitability once more, so `exploit_pct` and the
last `history` point belong to the iteration it stopped at. `iters_per_sec` is
the speed of the solve that runs or ran last, without the rounds a save or a
warm start brought along; SPEED shows it when the solve is over
(`node tools/test_solve_speed.mjs`). `/api/node` answers
while a solve runs, and `shown_pct` in the status says how accurate what it
reads is ([Browse while a solve runs](browse-and-page.md#browse-while-a-solve-runs)).
With `also_without_locks: "if_quick"` or `"yes"` it also has the same decision
before the locks, as `without_locks`, and `/api/hand_runouts` reads that play with
`without_locks: true` ([LOCKS ON / OFF](browse-and-page.md#locks-on--off)).

## Bet sizes

A size list (`parse_sizes`, `crates/solver/src/tree.rs`) reads the same with two,
three and four players: `33` (% of the pot, a raise counted after the call),
`2.5x` (raises only), `a` (all-in), `a300` (all-in where that is at most 300% of
the pot, `BetSize::AllInUpTo`) and the geometric `e`, `2e`, `e150`
(`BetSize::Geometric`: a number of streets, 0 for all that are left, and the most
it may be in % of the pot). Its rule: a bet and one call on each of these streets
are the same share of the pot every time and put the last chip in.
`geometric_to` works it out for all three tree builders at each decision, from
the pot and from what can still go in there (with different stacks, what the
deepest opponent can call). It counts one caller a street with three and four
players too, leaves the rake out, and with one street left gives the all-in
amount itself, not a sum that comes close to it. `2e` stays two streets on the
river.

A save holds the size, not its chips, and builds its tree from it again. A change
of what a size comes to therefore needs a switch, as under
[Three players](#three-players). An older GTOpen that does not know a kind of
size refuses the file (`unknown variant`) and keeps the open spot.

The data pool knows no `e` and no `a300` (`tools/datagen/relay/space/check.py`), so
`OwnTree::check` (`crates/solver/src/share.rs`) keeps such a solve here. The boxes
that compare bet sizes take numbers only and refuse a word (`typedSizes` in
`web/js/best_size.js`). The rest of the tree keeps its `e` there. Tests:
`cargo test --release -p solver --test geometric_sizes`,
`cargo test --release -p server --bins -- geometric` and
`node tools/test_best_size_box.mjs`.

## Solve further from a node

For heads-up play, POST `/api/subgame/solve` with the Browse `path`, optional
`max_iterations` (500 extra rounds), `target_exploit_pct` (0.05) and `engine`
(`auto`, `cpu`, `gpu`). GET `/api/subgame/status` gives the path, label,
pot, number of suit twins, engine, iteration, elapsed seconds, `before_pct`,
`subtree_exploit_pct`, `applied`, `can_undo` and any error. Both numbers are
the mean of the two best-response gains against the ranges reaching this
node, as a percentage of the pot **here**, including any outstanding bet.
The host measures what was actually downloaded from the card.

`solver/src/subgame.rs` cuts the depth-first subtree and both players'
arena intervals out of the parent. The board and reach weights come from
the average strategy on the canonical path. Keep the original chip origin,
contributions, actions, hand indices, rake, prizes and ICM/PKO payoff tables.
Rebuilding from the pot here loses information such as a prior raise, the
last aggressor and what a player gives up by folding. A shared card and its
suit twins are one decision. Only permutations fixing the dealt cards remain
inside the cut. On publication, copy the changed orbit back with the composed
card and hand permutations. With symmetry off, change just the chosen deal.
Freeze, range and hand locks stay in force. Refuse an active fit, a second
villain strategy, an unreachable line, the root or a line with no play left.

The private solve goes on from the regrets and averages it was cut with, unless
a step on the way is taken under 15% of the time (`RARE`, locked steps
included): then it starts from nothing (`begin_clean`). On a rare line the old
regrets belong to other ranges and 500 rounds do not wear them off. Measured
on 236 lines (flop, turn, river, both storages), rounds to 0.05% going on and
from nothing: under 5% 282 and 62, 5 to 10% 122 and 50, 10 to 15% 75 and 47,
over 30% 53 and 100. Either way only play better than what stood there is
applied.

POST `/api/subgame/look` with `path` measures the same `before_pct` without
solving: `pct`, `hands` (why the hands here are leftovers, or empty) and the
`state` of the solve it belongs to, as in `/api/node`. `pct` is null while
other work runs. `Look` measures in parts and lets go of the session between
them, so Browse goes on; it ends when the browser hangs up or the solve
changes. With four threads it takes about 10 ms on a turn and 1 to 2 s on a
flop of 3.5 million nodes.

`server/src/subgame_api.rs` uses the session's one worker and stop flag.
The RAM check includes working data and mirrors. The card checks its plan
against the VRAM budget before allocation. A main solve, another refinement,
edits, saving, WHY and undo conflict with a running refinement. Browse keeps
reading the parent. POST `/api/subgame/stop` or the shared stop discards the
private work. Stopping, missing an improvement or already meeting the target
preserves the previous undo. A better result at the iteration limit can apply
even above target. The exchange retains only the original native blocks for
POST `/api/subgame/undo`. Applying clears the whole-spot accuracy and history,
preserving its round count. Undo restores those measurements as well as play.
Both change WHY's generation. A fresh main solve, lock or model edit, build,
load or player-count change retires the undo. Saves hold the resulting play.
An edited tree can already carry regrets. Start their discount clock only in
the private solve. After a refinement before the first whole-tree round,
keep the parent at round zero and mark its averages as populated. Restore
that marker on load so the GPU cannot skip uploading the studied line.

Run `cargo test -p solver --lib --release --locked -- subgame::` and
`cargo test -p server --bin gto-server --release --locked -- --test-threads=2 subgame`.
On a CUDA host also run `cargo test -p solver --lib --release --features gpu --locked -- subgame:: --ignored --test-threads=1 --nocapture`.

## Seven-deuce

`seven_deuce: {gain, pay, suited?}` in `/api/spot` and `TreeConfig` (two
players only, not with `icm`; server level 46). The prize goes with the
winner's cards, so it is not a payoff table: call `Spot::fold_values` and
`Spot::showdown_values` (`crates/solver/src/seven_deuce.rs`), never
`fold_cfv`/`showdown_cfv` directly, wherever a terminal's value for a hand is
wanted, or the prize is lost there. On the card `GpuSolver::add_prize` runs
after the terminal kernels of a sweep. WHY adds it pair by pair
(`HandPrize::pair`), and `Solver::display_ev` takes off what a fold pays the
other player's 7-2 (`Spot::prize_given_up`), hand by hand. Every page path
that fills Setup from a spot calls `postflopSide.set(spot)`. Tests: `crates/solver/tests/seven_deuce.rs`,
`tests/reasons.rs`, `gpu_seven_deuce_matches_cpu` and
`node tools/test_preflop_side_game.mjs`.

## Three players

Three-player postflop (`crates/server/src/multiway_api.rs`, solver in
`crates/solver/src/multiway/`): `/api/mw/spot` takes `{board, ranges[3],
starting_pot, stacks[3], sizes[3 streets]{bet, raise} or seat_sizes[3 seats][3
streets]{bet, raise}, rake_pct, rake_cap, max_raises, allin_threshold (a
percent), add_allin, seats[3]?, icm?, side_gains?}`;
`/api/mw/solve` (adds `engine`: `auto|gpu|cpu`, `algorithm`), `stop`, `status`
(echoes `spot_request`, `solves`, `locks_moved`, `shown_pct`), `node {path, strategy_only?}`, `exploit {path, exploiter}`,
node locking (`/api/mw/lock`, `unlock`, `locks`, `locks/list`, `locks/clear`, `locks/history`,
`locks/undo`, `locks/redo` — matching the heads-up request/reply shapes, rejecting mutations
with `409 Conflict` while a solve runs; supported on CPU and CUDA F32/Q16/SmallNumbers while
preserving suit isomorphism), `profile_locks` ([player models](#models-with-three-players)), `save|load {name}` ([Saves](#saves)), `saves`, `why`
([why.md](why.md#three-players)), `practice/deal|act|why` ([practice.md](practice.md#three-players)). No full least-exploitable fits, runouts. Flop reports: [reports.md](reports.md#flop-reports-of-three-players). STOP leaves the round
it comes in ([solving.md](solving.md#stop-in-the-middle-of-a-round-and-the-solve-after-it)). ONE postflop spot is
loaded at a time: `spot` and `load` under `/api/`, `/api/mw/` and `/api/mw4/`
each drop the other kinds' session. Per-hand `eq` is showdown equity against
both other ranges. Unraked chip EVs add up to the pot. On big trees EVs at root-street nodes are cut back (`ev_skipped`:
`others` = actor only, `all` = none). The page (`web/js/api.js`) routes the
same calls by which kind is loaded; the Players switch on Setup/Solve Postflop picks
the kind to build (`node tools/test_three_players.mjs`).

Bet sizes with three players: one menu for all (`sizes`), or one per seat in
the order they act (`seat_sizes`); a request with both or neither is refused.
- The tree always kept a menu per player (`MwTreeConfig.sizing`), so nothing
  that reads the tree (the card's planner, the first pass, locks, player models,
  warm starts) knows the difference. `shared_sizing()` says whether the three
  are the same. Max raises, the all-in threshold and "add all-in" stay one for
  all.
- A size that cannot be read says whose it is, the street and the row ("BTN
  turn raise: ...", `street_sizes`; a player without a seat name is "player 2").
  Four players and the menus of My Hands go through the same function and get
  the street and the row.
- `status` echoes the form that was sent, with all three streets. A loaded save
  comes back as `sizes` when the menus are equal, else as `seat_sizes`. The page
  does the same: equal menus go out as `sizes`, which every server takes
  (`web/js/seat_sizes.js`).
- A save with different menus has a first line of its own
  ([list](../technical_reference.md#save-lines)), whatever else it holds: an
  older GTOpen would show the spot with the first seat's menu for all three and
  build it again that way, so it must refuse it. Equal menus are saved under
  the lines they always had, to the last byte.
- Setup has the rows of four players for it (`createSeatSizing` in
  `web/js/four_players.js`). Under server level 73 the box cannot be ticked for
  three players, with a note to restart.
- My Hands still solves and opens a flop of three with its own menus:
  OPEN IN BROWSE fills in one list for all three (`browseThree`) and unticks
  the box.
- Tests: `cargo test --release -p solver --lib multiway::seat_size_tests`,
  `cargo test --release -p server size_tests`,
  `cargo test --release -p server --test three_player_sizes`,
  `node tools/test_seat_sizes.mjs`; on a card `gpu_matches_cpu_menu_per_seat`.

Anything that changes which actions `multiway/tree.rs` offers breaks saves: a
`.gtomw` file holds numbers in the order of its tree and builds that tree again
from its settings. So such a change needs a switch in `MwTreeConfig` that
`save::read_head` sets for files that do not have it, as `old_unequal_stacks`
does (issue 347: the all-in threshold and short all-ins with different stacks)
and `old_chip_limit`. With the latter unset "no chips left" grows with the
amounts (`eps`): from 8.4 million chips on, rounding leaves more of an all-in
than any fixed limit that suits a spot in bb, and that player would act for ever.
With two players it is the same: a switch in `TreeConfig` that the loaders set
(`single_action_rows`, `old_chip_limit`). There the limit (`chip_limit`) keeps an
all-in of millions from being raised by what rounding leaves of it.

`/api/mw/node` with `strategy_only: true` leaves out equities and EVs, which
take nearly all of its time (0.6 s against 3 ms on a turn of a flop with 1.3
billion entries): use it wherever only the strategy is read. `next` says what
each action leads to (`action`, `chance`, `terminal_fold`, `terminal_showdown`).
The [turn and river reports](reports.md#turn-and-river-reports) need both.

## Four players

`crates/server/src/multiway4_api.rs` connects [the exact four-player solver](../../crates/solver/src/multiway4/README.md)
to Setup and Browse. The page offers 4 when server level is at least 48
and GET `/api/mw4/status` exists. The loaded spot and the form can differ
until a build or load succeeds.

- POST `/api/mw4/estimate` and `spot` take four ranges, four stacks behind
  and optional seat names in acting order. Use the same board, pot, sizing
  rows, raise cap, percentages and optional ICM/bounties as for three players.
  Pass `sizes` as one array of three street rows or four such arrays in
  acting order. Preserve the latter when loading a native checkpoint.
  Optional `dead` is a string of cards. There are no side gains. The algorithm
  is `dcfr` or `pcfr+`. The latter needs a third arena.
- Estimate builds the betting tree and showdown tables without the arenas.
  Count ordered runouts against the node limit. Budget exact arena bytes
  plus an allowance for retained tree data, in decimal MB. Thread scratch
  is separate. Build chooses F32, then compressed if needed. Try turns,
  rivers or short stacks first. A deep flop can exceed RAM even compressed.
- Four-player Setup offers Auto, GPU and CPU under Advanced when an NVIDIA
  card is available. `four_players.js` shows it from server level 85 on.
  Earlier servers still take the original request without an engine. POST
  `/api/mw4/solve` accepts `engine` set to `auto` (default), `gpu` or `cpu`.
  Auto checks memory, street, ranges, tree size, round count and the number
  of solver threads; rivers for chips stay on the CPU. A machine without a
  supported NVIDIA card uses the CPU quietly with no GPU selector or memory
  note. A forced GPU request that cannot
  start returns HTTP 400 before standing down background work or changing
  the algorithm, iterations, locks or measurement. A running solve keeps
  its engine.
- Estimate, spot and status include `gpu_available`, `gpu_mb` (decimal MB of
  solve buffers), `gpu_fits`, `gpu` and `gpu_note`. Status describes the active
  or last run. The nested tree describes the memory plan. Changing a lock
  can expand skipped boards and changes the plan. Recheck free physical
  memory after compiling and before allocating, including the owner's
  `SOLVER_GPU_MEM_GB` and `SOLVER_GPU_MEM_MB` limits. See the
  [four-player CUDA measurements and checks](../four-way-gpu.md).
- `solve`, `stop`, `status`, `node`, `exploit` and the lock routes follow the
  three-player shapes. Player indices are 0 through 3. Use the actual card
  on a path, including a suit twin. Freeze, Range and Hands are available.
  A Range lock weights hands by reach times the three opponents' compatible
  mass (`valid`). Keep combo counts in units of hands.
- Status reports net cash EV (root pot share less a quarter of the starting
  pot) or ICM EV in chip equivalents. The four gaps are unilateral best
  response gains. Divide their arithmetic mean by the starting pot and
  multiply by 100 for `exploit_pct`. Editing locks clears that measurement.
  There is no `shown_pct` in it, so Browse neither opens by itself nor
  refreshes while a solve runs. A failed transfer can change stores
  without advancing the round. Mark the CPU stores dirty before copying,
  set `partial_round` on worker errors and never save the previous check
  as current, even if its iteration still matches.
- `save` and `load` use `saves/<name>.gto4` (GTO4PF01). Optional UI labels
  live inside the config. Native files can lack those labels. Load rechecks
  tree, memory and the full checkpoint before replacing the open solve.
- On a flop one round, one accuracy check or one look in Browse can take
  minutes, so all three can be left at any dealt card (`iterate_until`,
  `progress_until`, `node_view_until`, `exploit_view_until`). STOP leaves the
  round and skips a last check that cannot be done within `LAST_WORDS`. A
  first round that is left leaves the spot as built. Browse lets go of the
  game when the page hangs up (`fourNode` in `web/js/api.js` does so when the
  user goes on to another decision) or another spot replaces it. The GPU
  polls between batches and levels. Copy back raw stores after each round
  and on STOP. After STOP allow up to 100 ms for a final GPU accuracy check
  and skip it if the last check or first round was already that long, or
  if a Browse reader holds the game between rounds.
  When `partial_round` is true the strategy changed after the last check
  even though the round counter stayed put. Keep the point in the chart
  but leave it out of the saved measurement until a new check completes.
  The CPU session serves Browse, locks and the same GTO4PF01 file on
  either engine.
- Nearly all of a round goes into folds and showdowns (`eval.rs`, `pairs.rs` and
  `ordered.rs` in `multiway4/`). Their sums are written once, for the trait
  `Four`: `Avx2` where the processor has it (looked up while the program runs,
  so the installed app has it too), `Plain` elsewhere and on Macs. Both add the
  same numbers in the same order, so the answers agree to the last bit. Between
  a function built for AVX2 and the sums everything has to be
  `#[inline(always)]`. What the compiler leaves apart makes the installed app
  far slower, and no test fails: after a change there, time a build with
  `RUSTFLAGS="-C target-cpu=x86-64"` too (`--example multiway4_bench`).
- The page speaks of memory only ("Needs about 43 MB of memory", "Too big for
  this computer"), not of arenas or precision. The choice of algorithm is
  under Advanced.

Run `cargo test -p server --bin gto-server --release --locked -- multiway4_tests::`,
`cargo test -p solver --lib --release --locked -- multiway4::`,
`cargo test -p solver --release --locked --test mw4_eval_oracle` (every deal
counted by hand), the same with `--test mw4_cpu_solver_parity` (the same bits
with any number of threads) and
`node tools/test_four_players.mjs`. With CUDA, repeat the first two with
`--features gpu` and `--test-threads=1`. Also run the three-player tests and
the full server suite after changing session replacement.

## Bet sizes and another solver's trees

A size list (`parse_sizes`, `crates/solver/src/tree.rs`) takes `33` (% of the
pot; a raise is measured after the call), `2.5x` (raises only), `a` (all-in)
and `a300` (`BetSize::AllInUpTo`: all-in where it is at most 300% of the pot,
counted like a percentage). The builders for two, three and four players ask
the same `allin_within`. With different stacks an all-in is what another
player can still match. The data pool does not know `a300`, so a solve with
one is never shared (`OwnTree::check` in `crates/solver/src/share.rs`). An
older GTOpen does not open a save with one.

Setup reads a tree given as `#Key#Value` lines (`web/js/tree_text.js`, no DOM; the
window and the line under the ranges are `web/js/tree_import.js`). `isTreeText`
tells them from a range, in which nothing is written with a `#`: the range box
opens a tree and never parses it. The spot goes in through `applySpotToSetup`,
so payouts, a side game and position names of the spot before are gone. The
notes are in the tip of a link under the ranges (the owner's rule for notes);
only `missing`, a row left without any size, is written out. They go with the
next spot: every path that fills Setup calls `treeWindow.hideNotes()`.

This was made without the solver such trees come from: how it builds a tree is
known from its manual and from two public scripts that hold a tree's settings and
all its lines (408 and 3,824 bets and raises), compared on 2026-12-28 with the
trees built here from the same settings. "Add all-in" goes in as `a300` (or `a` when the stacks
never pass the limit), only where a row has a size. The two trees are the same
but for these differences, each said in the notes where it applies:

- The all-in threshold counts from the whole stack there, here from the stack
  a street starts with.
- Every bet is rounded to whole chips there. With 40 in the pot that came to 1
  chip by the river, with 12 to 5, so the notes say it for a small pot only.
- The cap on raises is not carried over (with a cap of 4 the fourth bet or
  raise of a street is only an all-in there), nor are rules such as "no
  3-bet", lines changed by hand and sizes GTOpen does not have (`20c`).
- From the manual only: a re-raise of `3x` counts from what is left to call
  there (a bet of 50, then raises of 2x and 3x in turn, are 100, 200, 300 and
  500), here from the whole bet (100, 300, 600 and 1800).

An all-in of exactly the limit is within it here; no tree seen so far says how
it is taken there. A setting that is not carried over needs a note of its own
in `readTreeText`; one that is not in its `KNOWN` list is named in the notes by
itself. There is no way back, for the same reason.
Tests: `node tools/test_tree_text.mjs`, `node tools/test_tree_import.mjs`,
`cargo test -p solver --test build_validation`.

## Browse EV with payouts or a side game

[Issue 346](https://github.com/MatthewPDingle/GTOpen/issues/346#issuecomment-8131983994)
uses Fold = 0.00. Heads-up, `Solver::given_up` reads the loss for that
player's contribution in constant time, including on check-only lines.
Show an EV only through `Solver::display_ev`, which also counts the
[seven-deuce](#seven-deuce) prize a fold gives away. On the page
`evMode(spot)` must know every setting `TreeConfig::chip_ev` knows. `extraLabel`
beside it names such a setting where the pot and the stacks of a spot are
named: the SPOT line, the form of a report and the heading of one (`moneyText`).
With three or four players use the actual fold value per hand when available.
Otherwise average the outcomes of each live opponent taking the pot now.
See the [payoff and EQR rules](../technical_reference.md#postflop-icm).
`worth` in the reply of `/api/node`, `/api/mw/node` and `/api/mw4/node` is what
winning the pot as it lies is worth to each player over giving it up, a bet that
is not called yet included, as in `pot` (`pot_worth`). In chips it is left out. An
EQR divides by it.
What the chips of an action cost when they are lost, and what the pot they are
in is worth: `Solver::prices` and `multiway::query::prices`. A call and a bluff
break even at the one over the other ([ODDS](my-hands-replay.md#odds)).
Keep the fit's common offset unchanged for bit stability. Test with
`cargo test --locked -p solver --release --lib browse_` and the lock tests.
Four players: `Payoffs::given_up` and `prices` in `multiway4/`.

## Saves

With two and three players SAVE writes a small file (`Solver::save_small`,
`multiway::save::save_small`; the packing is `crates/solver/src/pack.rs`, the
numbers are in the [technical reference](../technical_reference.md#small-saves)).
There is no setting, and the full kind stays for the CLI and for tests that go
on to the last bit. [Four players](#four-players) keep their own save, which
holds the whole solve.

- It holds the play, not the regrets. Anything else that has to live through a
  save goes in the JSON header, or it is gone.
- Writing and reading are one walk (`Street::decision`, `Coder`). A change to
  what is packed, to the order of the walk or to the odds makes every older
  file unreadable: give it a first line of its own and keep the old walk for
  old files.
- The walk also packs how rare an action is that comes to no step (`trace`). A
  player model needs it: it multiplies the shares it finds, so a 0 stays a 0.
  Files for three players from before 1.104 go without it, and so do two-player
  files of the fork `gag0712/GTOpen`, which had this kind first. Those are
  opened and never written.
- With three players the play of the models that are on is a list of its own in
  front of that of the players (`ModelPlay`), and the header's `models` names
  their decisions. It is rounded like all play in the file. The user's own locks
  stay in the header, to the last digit. Two players have all locks there.
- It also packs how large each hand's regrets are (`Desk::sizes`; the header
  says `regret_sizes`). One size for all hands that play alike, as in the fork's
  files, looks as good from 0.3% of the pot, but an accurate solve then gets up
  to 5 times worse before it gets better. Check a change here from 0.05% too.
- The play from before the locks (`without_locks.rs`) is packed behind all that,
  like the play of the solve, and the header's `without_locks` says so. Four
  players have it in the same field, as the 16-bit numbers it is. A full save
  does not hold it. Without room for it a save opens all the same, less that play.
- The first line of a small save ends in a letter
  ([list](../technical_reference.md#save-lines)). Full saves go on counting.
- With "trust the read" below 100% the play of the free villain (`rnr.rs`) is a
  second list behind that of the two players, and the header's `trust` says
  whether it is there (`SavedTrust`).
- `peek_save` and `multiway::save::check` read the whole file before the loaded
  spot is dropped: every block has a checksum.
- On the page BUILD TREE and SOLVE wait for LOAD, and LOAD for BUILD TREE
  (`state.loading`, `state.building`). The server's gate alone does not do it:
  a big file is checked for seconds before the gate, and a tree built meanwhile
  would be dropped.
- Saving a loaded solve again must give the same bytes, or a solve would wear
  out by being opened and saved.
- The lists and DELETE are in `crates/server/src/saves.rs`, for solves and for
  Preflop Lab games: POST `/api/saves/delete {name, players, rev}` and
  `/api/preflop/saves/delete {name, rev}`. `rev` in a list is another one once the
  file is written again, and a delete that names an old one is refused (409). Code that writes or reads a save holds its
  file (`saves::writing`, `saves::reading`, before `still_there`), and a delete is
  refused (409) as long as somebody does: a load reads the file twice, and the open
  solve is gone by the second time. What a save that was cut off left behind goes
  with the save: `leftovers` knows the temporary names, so a new kind of save needs
  its own there. The page reads the list again before it asks, and before it lets
  go of a solve that counts as saved: another window may have written over the save
  or deleted it. Tests: `cargo test --release -p server --bin gto-server saves`,
  `--test delete_saves` and `node tools/test_delete_saves.mjs`.
- `pack.rs` works out many hands at once and takes shortcuts by tables. Whatever
  is made faster there, the bytes stay: `pack_parity` compares files, and the
  solves that open from them, with what 1.121.1 made.
- Tests: `cargo test --release -p solver --test save_small --test pack_parity
  --test rnr --test save_compat --test cli_save_load`, `cargo test --release -p solver
  --lib pack::`, the same with `small_save`, `cargo test --release -p solver
  --test multiway_profile save`, and `cargo test --release -p server save_`.

## Player models after the flop

Player models after the flop (`PostflopStats`, `crates/solver/src/query.rs`;
used only by Play as model, `/api/profile_locks`, `/api/mw/profile_locks` and
vs-villain reports):
`cbet[3]`, `fold_to_bet[3]`, `raise_bet`, then `lead` (bets first into the
player who made the last bet or raise and has not checked since) and `stab`
(bets without the initiative once that player checked, this street or by
checking the last one through, or when nobody raised), and `bet_pct`, the
usual bet in percent of the pot: all bet and raise mass goes to the size on
the menu nearest to it (a raise is measured against the pot after the call;
a tie goes to the smaller size), and each hand first moves all its solved
betting onto that size, so who bets follows the solve at any size. All three
are optional: without them `donk` serves both rates and `bet_size`
("min" / "max") picks the smallest or largest size, which is how every
profile saved before 2026-11-29 keeps playing until it is edited. The
built-in types carry all three (judgment, not measured); the "Data ·" types
do not. Page logic: `web/js/postflop_context.js`,
`node tools/test_postflop_context.mjs`; solver tests in
`crates/solver/tests/postflop_profile.rs`.

A model, like the Scale way of locking a node, only moves hands the solve
mixes (`rake_to_target`). A hand the solve plays one way every time keeps doing
so: in 16-bit numbers, where memory is short, that is any share under 1 in
65,535, and other hands move than in full ones (see WHICH hands under three
players).
Where those hands leave no room, the model misses its percentage and
`ProfileLockSummary` says by how much. Until 1.73.3 such a hand was given the
target mix instead: on K72 rainbow a model folding 70% folded such hands in one
river spot out of four.

`fold_to_bet` is for a bet of the usual size of today, `USUAL_BET`. Every other size
moves the folds, for all profiles, old ones too (`fold_at`): more to a bigger
bet, fewer to a smaller one. An all-in counts as half its size and a raise of
the player's own bet as 27% of it (`counts_as`), and the raises follow the hands
that stay (`raise_at`). The numbers are counted, not judged:
[bet_sizes.md](../bet_sizes.md). Change them there, in `query.rs` and in
`postflop_context.js` together (the page's test compares the two). `fold_to_pot`
(optional) is one player's own fold to a pot-size bet, the average of the
streets. The same number as `fold_to_bet` gives a player who does not look at
the size at all, which is how every model played until 1.85.1. A solve or a save
keeps the locks a model gave it; only putting a model on uses these rules. For
Browse's other bet sizes a heads-up solve also keeps the stats, aggressor and
pot type (`PlayerModel`, optional in the save header and carried through lock
undo and redo): each new menu gets its own model locks through the same
`profile_from` walk, and older saves with model locks need the model applied
again to compare sizes. Spots for four players have no models.

### Models with three players

`MwSolver::lock_profile` and `lock_profile_context`
(`crates/solver/src/multiway/profile.rs`) put the same `PostflopStats` on one
player of a solved three-player spot, by the rules above. In Browse it is the
same Play as model as with two players, with a button for each seat that has a
model in the Preflop Lab hand (`Browser.seatModel`, `modelOn`). Trust the read is
for two players only; comparing other bet sizes while a three-player model is on
is not yet supported (`MwSolver::branch_at` refuses it clearly).

- POST `/api/mw/profile_locks {player, stats, aggressor?, pot_type?, name?}`,
  players 0 to 2 in acting order. The reply is the heads-up one: `locked`,
  `rows` (target and achieved), `root_evidence?`, `history`.
- Each player has a model of their own. A new one replaces that player's alone,
  so two can be modeled while the third answers both. Locks the user set win and
  stay (their labels do not start with `profile:`).
- DELETE `/api/mw/profile_locks` takes all models off, with `?player=` or
  `{"player": …}` that player's alone (`clear_profile_locks`,
  `clear_profile_locks_for`). Both routes are one undoable edit and answer 409
  while a solve runs. `profile` in `locks/list` has three counts here.
- What a third player adds: players fold more while all three are in
  (`THREE_LEFT`, [counted](../bet_sizes.md)). Only a raise of the player's OWN
  bet counts as 27% of its size, for who comes in cold it is a bet like any
  other. A player who is all-in no longer has the initiative. Everyone who acts
  before the last to bet can lead into them.
- Read `achieved`, not the profile. In 16 bits a model misses as heads-up (a
  river after 1,000 rounds: folds 51% of 73%, heads-up 47% of 70%).
- WHICH hands a model moves is told by what they hardly ever do, and 16 bits
  round that to nothing: other hands move and the values go astray. On Ks8d4c7h
  with two callers the third player's EV read 19 of a pot of 30 instead of 29.
  With two players it was up to 10% of the pot, and it moved with how closely
  the spot was solved before; in 32 bits it stays put.
  So a solve is kept in 32 bits where they fit, on a card and on the processor
  (`keep_in` of both solvers; `has_room` says so for three players,
  `solve_in_full` for two; times: `solving.md`). It has to be the solve the
  model is put on: 32 bits after that change nothing. A small save keeps enough
  of it, whatever it is opened in.
- To check a model's values, compare with a solve in 32 bits (`Storage::F32`,
  or a card): `SOLVER_MEM_MB` too small for them gives the 16-bit answer.
- Saves: see [Saves](#saves). The locks of a full one go in the header, which may
  take 128 MiB here: a turn with a model on can be over it.
- A model's locks take about a third of the memory of the solve, and as much
  again while they are put on. What does not fit is refused (`room_for_model`).
- `profile.rs` shares the bet-size and fold/raise formulas of `query.rs` directly,
  and `PostflopStats::validate` checks all base rates (`cbet`, `fold_to_bet`,
  `raise_bet`, `donk`) are finite and in `0..=100`.

Tests: `cargo test -p solver --release --test multiway_profile`, `cargo test -p
server --release --bin gto-server -- profile_lock_api`, and with a card `cargo
test -p solver --release --features gpu --test multiway_profile -- --ignored`.

## Setup and the held spot

RE-SOLVE goes on only while Setup describes the spot the server holds
(`spotFingerprint` in app.js); else it builds anew and the solution, the locks
and the trust level are gone. A held or saved spot can write the same thing
another way, so whatever fills Setup from one passes `{ saved: true }` to the
range editor, which then gives that text back until the range is edited. The
raise cap of a two-player spot is kept the same way, since Setup has no field
for it. The ranges of a spot go in together (`putRanges`): with one that cannot be
read Setup has none, not the ones of the spot before. Tests:
`node tools/test_range_editor.mjs`, `node tools/test_open_in_browse.mjs`.

After a page load Setup shows the spot the server holds, whoever built it: this
browser, another one or a program (the last lines of app.js). So `spot_request`
in the status names the settings a request left out (`MwSpotRequest::complete`
with three players), and what a program may write in its own way is the same
spot: a board with spaces or commas (`boardCards`), and sizes for a lead nobody
can make. Test: `node tools/test_setup_follows.mjs`.

## Position names

Position names of a two-player spot (BB, BTN; `web/js/positions.js`,
`node tools/test_positions.mjs`): `/api/spot` takes an optional
`positions: [first to act, last to act]`. They are labels only, never part of
the tree or the page's spot fingerprint. The server keeps them on the
session's `spot_request` (echoed by `/api/status`), `POST /api/spot/positions
{positions}` renames the loaded spot without a rebuild, and `/api/save` writes
them to the save header (`Solver::positions`; older saves load without). The
page fills them from a Preflop Lab export or the two SETUP boxes, and Browse
(`posLabel`) falls back to OOP / IP for a player with no name.

## Names of saved things

Windows and macOS keep "BTN vs BB" and "btn vs bb" as one file. Before the page
saves under a name it looks for the one that would be written over with
`writtenOver` (`web/js/file_name.js`), never letter by letter: solves, Preflop
Lab games and reports then ask, a session of My Hands gets a number. Test:
`node tools/test_file_name.mjs`.
