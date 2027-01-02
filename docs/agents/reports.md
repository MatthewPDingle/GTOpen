# Reports

In short, as CSV, the queue and time estimate, what does not fit on the graphics card, overlapped flops, turn cards, WHY, turn and river reports, flop reports of three players. Size comparisons are in [solving.md](solving.md). Part of the notes for agents; the rules for every change are in [AGENTS.md](../../AGENTS.md).

## In short

REPORTS "In short" (`web/js/report_short.js`, `node tools/test_report_short.mjs`):
the block on top of an open report that says its main points in words at the
ribbon's decision. It is page only and reads what the report already stores
per flop (action frequencies, the actor's EV, the `made` hand classes), each
flop weighted like the page's other aggregates, so it works on old reports
and solves nothing. `inShort(rows, {names})` returns lines made of pieces
(`t` text, `b` stressed, `tex` a kind of flop that is also a flop filter key,
`board` a flop), and the page turns `tex` and `board` into links. A kind of
flop needs three flops (and 5% of the report's) to be named, and a line shows
only when its two extremes differ enough; keep the wording plain. Ordinary
reports name the players with `posName` (the report's `spot.positions`, else
OOP / IP): never write OOP or IP into a Reports label.

A report keeps equity at every flop decision, on the turn only for the
first decision and the replies to it, on the river only for the first, and never
where a card is still to come. The page shows "—" there, never a 0 (`hasEq`).
With prizes or a side game EQR goes by what winning the pot is worth (`worth` in
a node's reply), not by its chips. The file says so (`eqr_worth`, server level
99). One without it divided by the chips or has no EQR, so the page shows "—" for
it, and with a prize for 7-2 (`eqrKept` in `postflop_ev.js`). Such EVs are never
compared as shares of the chip pot. Winner-take-all without cash bounties counts
as chip EV. A size sweep keeps its internal
scale for convergence and restores bb for display. Rebuild old reports to
refresh stored EVs. See [Browse EV](postflop.md#browse-ev-with-payouts-or-a-side-game).

## As CSV

FLOPS AS CSV / HAND CLASSES AS CSV at the top right of an open report
(`web/js/report_csv.js`, `paintCsv` in `reports.js`,
`node tools/test_report_csv.mjs`): the flops on show at the ribbon's point as a
file, a line per flop, or per player and kind of hand in the Hand classes view.
Page only, from what the report stores, so old reports have it too. The button
lies over the free end of a line that was there: nothing below moves for it.

- The file says what the page says. Its first line is the page's own average
  (`aggregate`, `poolClasses`), and a click saves what was painted last, not a
  point that is still on its way.
- "Weight %" is what a flop counts for in that line: its weight in the report,
  times how often the hand gets to this point there.
- An EV that is not in chips is named in its heading (`evMode`). EQR is left out
  where the report has none (`eqrKept`). The last columns say which report, which line and whose model.
- What a report does not have is an empty field, not a 0.
- Two sizes less than a hundredth apart have the same label. `apart` numbers
  the larger one ("Bet 3.33 (33%) #2"), in all four files: never look an action
  up by its bare label.
- No button in Compare, which shows two reports, or where the hand is over,
  where a report keeps no numbers. Size comparisons and turn and river reports
  have views of their own, without one.
- People type names. `field` puts an apostrophe before text that a spreadsheet
  would run as a formula.

The arrow beside that button offers two more tables for heads-up flop reports.
Keep the original two files available on older reports and servers.

- `combosCsv` reads the two `node_view` results that `board_read` already needs
  (root and after a check). `crates/server/src/report_combos.rs` saves only
  hands with reach and compatible opponents. The optional `combos` key on
  `root` or `vs_check` names a `.combos` file in the same `.lines` directory
  as the summaries. The key checks the content so a replaced report cannot
  silently supply another run's hands. Leave hands out of `LoadedReport`.
  A click asks `/api/reports/combos` for up to eight files at a time. Keep
  the little-endian GTC1 writer and `comboLines` reader in step. Each
  decision takes 10 bytes plus 16 per live hand and 6 per action for each
  hand of the player to act. Reach, opposing mass and EV use the solver's
  `f32` values. Equity and frequencies round to 0.01 percentage points.
  Each hand's share of the range is proportional to `reach * valid`. Run
  `cargo test -p server --bin gto-server report_combos` and the page test above.
- `aggregateCsv` has the layout of the aggregation table other solvers write.
  Keep the three physical lines before the header, fixed OOP/IP names, chip
  amounts, percentages and two-space average label at the end. `Global %`
  divides the line's matchup mass by `root_w` from `/api/reports/lines`.
  The average uses flop multiplicities in both sums. Pool EV and equity
  before computing EQR. The player facing a bet uses the matched pot.
  It is a single table. It contains no solver tree.

## Queue and time estimate

The report queue and time estimate (`crates/server/src/report_queue.rs`,
`web/js/report_form.js`, `node tools/test_report_form.mjs`): one report runs
at a time. `POST /api/reports/queue` takes the body of `/api/reports/run`; it
starts the report when nothing runs and otherwise keeps it in line (`{ok,
queued, position, id, behind_hands}`; 409 for a name that is running or
waiting). A My Hands check holds the line up in the same way
(`behind_hands`): the status then says that nothing runs, which ends no
report. A report's old files go only after it has claimed the slot. A report
worker starts the next one as its last step, `/api/reports/status` lists the
line in `queue`, `POST /api/reports/queue/remove {id}` takes one out, and STOP
stops only the running report. The line is in memory only. `/api/reports/run`
itself still answers 409 while a report runs (Browse's best size box relies
on it). `POST /api/reports/estimate` (same body, the name may be empty)
answers `{flops, estimate?: {seconds, basis, from, why_unknown?}}`: the flops
times the mean seconds per flop of the newest report of the same spot
(`basis: "same"`; the spot without board and seat names), else of the newest
report (`"other"`, rough; always for a sweep). The paces are taken when the
library is listed. The New report form shows the spot it runs, the estimate,
and ADD TO QUEUE while a report runs.

## What does not fit on the graphics card

The New report form warns before a run whose flops the card cannot hold
(`crates/server/src/report_card.rs`, `cardWarning` in `web/js/report_form.js`),
and RUN REPORT then asks. `POST /api/reports/card` (the body of a run, the
name may be empty) answers `{short}`: null when all of it fits or there is no
card, else `{flops, over, after, step, need_gb, room_gb, room}`. A warning
about a report that would run on the card is worse than none, so the count
follows what `board_play`, `board_why` and `GpuSolver::new_auto_from` do.
Change them together.

- `over`: flops whose own solve goes to the processor. That is one that fits
  neither whole, nor in small numbers, nor a part at a time.
- `after`: other flops where the next `step` does. Play is locked there, and
  that runs whole only: the answer to a player model ("model"), or WHY's
  second solve ("why"). Only a flop with a bet made nearly always gets the
  second solve, so the page says "up to". The copies that "trust the read"
  keeps are counted. A model's locks are not: how many there are is known only
  after the solve. They came to 9 to 21% of the need, so a report that barely
  fits can still end up on the processor without a word.
- Nothing is solved. One flop of each kind (`suit_swaps`: rainbow, two-tone or
  paired, monotone) is built and measured with the engine's own plans
  (`estimate_low_memory_bytes`, `estimate_locked_bytes`,
  `estimate_read_bytes`), and the others follow from the hands they leave. A
  size comparison is measured at its smallest size, the biggest tree.
- `room`: a report starts with what is free on the card. When an empty card
  would do better, that is "others" (other programs) or "beside" (a solve of
  GTOpen's). When it would not, "most". A report that waits for another one or
  for a My Hands check, and one that ends a shared solve, is held against an
  empty card. The flops of a batch overlap, but only one at a time has the
  card.
- The page asks when the form is opened or changed, and once more at RUN
  REPORT, with what is free by then. A new spot takes the server some seconds
  (1.5 to 6 for the standard sizes, on a busy Mac), and the last one is kept.
  No answer in ten seconds, an error or an older server: no warning. A time
  stands beside the warning only when it is that of the same spot on a card
  that never holds it.
- Browse's best size box does not ask. Turn and river reports are read from
  the open solve and have nothing to ask about.

Tests: `cargo test -p server --features gpu report_card` and `cargo test -p
solver --features gpu --lib estimate`. They need no card, except the three
that compare with what the card allocates (`..._allocation`). The words are in
`node tools/test_report_form.mjs`, the form and the question in
`node tools/test_report_run.mjs`. To see the warning with any card, start the
server with `SOLVER_GPU_MEM_MB=1200`. The log names each flop that went to the
processor ("report: no GPU solve of ..."). When GTOpen does not use an AMD card,
the report's `cpu_because` says why, and the page shows it above the table.

## A batch's steps overlap (reports and My Hands)

A batch's steps overlap (`crates/server/src/pipeline.rs`; reports and MY
HANDS): a flop is set up (`board_set_up`, `set_up_job`), solved (`board_play`,
`solve_job`) and read out (`board_read`, `read_job`), and with a usable card
the next flop is set up and the last one read out while the card solves. Only
when things run changes, never an answer: `Room` holds a flop back until it
fits the memory cap one flop was judged against (it is not stored smaller
instead), and `Card` lets one of the batch's solves on the card at a time and
measures the card's budget while none is on it, so anything a read-out solves
on the card must go through `Card::alone`. The set-up also works out the
card's start (`GpuReady`: the plan, and arenas the card zeroes itself; only
for a solver nothing has touched), and `KeepStaging` keeps the pinned buffer
for the batch. Without a card the flops go one after the other. A row's
`seconds` is the time spent on the flop, `wall_seconds` its share of the
report's clock, which the estimate goes by. `tools/research/batch_timing.py`
times two servers on the same reports and hands and says whether every answer
is the same; `crates/solver/examples/report_phases.rs` times the steps of a
flop on the card.

## Turn cards

Turn cards in reports (`TURN_KINDS` / `turn_kinds` in
`crates/solver/src/report.rs`, `web/js/report_turns.js`,
`node tools/test_report_turns.mjs`): at a flop board's first turn decision and
the replies to it, a line summary also holds `turns`, the node's numbers once
per kind of turn card (over, pair_top, pair_low, flush, straight, blank; a
card can be several). The page pools them over flops in the Turn cards view
and adds a line to In short. The JS test reads the Rust test's cases, so the
two rules cannot drift apart. Reports from before 1.18 have no `turns`.

## WHY in reports

WHY in reports (`why_summary` / `STORY` in `crates/solver/src/reasons.rs`,
`board_why` in the server, `web/js/report_why.js`,
`node tools/test_report_why.mjs`): a run with `"why": true` also runs Browse's
WHY at each player's first bet on every board (the root, and the reply to a
root check) and keeps it by kind of hand as SUMS (`why` on those two line
summaries), so the page pools flops by adding and reuses `why.js` for shares
and words. `STORY` must match `GROUPS` in `web/js/why.js` (the test checks).
The explained bet is each flop's most used size. It is skipped for sweeps and
with a trust dial, costs run time (`why_seconds` per flop, which the estimate
counts when a report of the spot has timed it), and STOP is heard between its
steps.

## Turn and river reports

Turn and river reports (`web/js/street_report.js` the arithmetic and words,
`web/js/street_report_view.js` the page, `node tools/test_street_report.mjs`):
Browse's TURN REPORT / RIVER REPORT button at the card picker
(`browser.onStreetReport`) hands its path to REPORTS, which reads ONE decision
of the new street on every card over `/api/node` (four at a time, seconds) and
keeps it as a "level" per line of the street (`''` the first to act, `'0'`
after action 0, ...), with the node's `worth` for EQR. It is PAGE ONLY: no endpoint, no file on the server; a
report lives in the browser's IndexedDB (`gtopen-street-reports`, a small row
for the library and a big one with the numbers) and the library lists it
before the server's reports. Everything read later (another level, WHY per
card for KIND OF BET and Compare, the rivers of Barrel paths, the size sweep)
needs the same solve to be open still (`sameSolve`: the spot, the iteration
and what the user settled in it), else the page says so in one sentence. A card
opens in Browse while its spot is open, however long that was solved
(`sameSpot`). Reading goes on while the user moves to another line, and `pathOf`
means that line from then on: a loop that reads by it looks at `S.seq` before
each read and stops (`node tools/test_page_solves.mjs`). A report is in the
library from its first save on (`save`), not while it is still read. A
report's key (`reportName`) is its line, its spot and what was settled
(`settledOf`: the locks and the seats with a player model, from
`/api/locks/list`, and the model's name from `/api/locks/history`): made again
from the same it takes the old one's place, and the same cards in another pot,
with play locked or against another model are a report of their own, with its
pot and "locked play" or "player model" (`settledTags`) in the library and over
the report. The key holds how each HAND plays at a lock (`playAt`), not the
range's frequencies there: those follow how often each hand gets there, which
moves while the solve runs on. A lost reply about the locks is an error, never
"no locks", or a report of locked play would pass for GTO and take its place.
After the last lock is removed, pending edits give the report a separate key
and a "locks removed" tag until the spot is solved again.
Rules worth keeping: every
card is exactly ONE kind (`cardKind`: pairs the board, flush, straight,
overcard, high card T+, blank, in that order; the pair, flush and straight
rules are `report_turns.js`'s and the test holds them together) so a grid per
kind adds up to the whole; hand kinds are `handGroup` (coarser than WHY's
list; a pocket pair under the top card is split at the board's second rank,
"KK to 88" against "Low pairs (66 to 33)") as held BEFORE the new card by
default, and the sentences of In short count a hand only on the cards that
did not change its kind (55 on a 5 is a set); range numbers weight a hand by
reach x valid like the rest of the app, the bar height of a grid cell is reach
alone; WHY is asked only on cards where the range takes both actions at
least 5% (`whyAsk`), never on the others, because the server would solve a
private copy per card; bets are a ramp of reds by size (`actionColors`) and
not Browse's four fixed shades, since two sizes side by side must be told
apart. "Try sizes that are not in the solve" builds the street as a spot of
its own (`streetSpot`: both ranges as their reach at the street's first
decision, the pot and stack there, the same menus) and runs the ordinary
size sweep on that one 4- or 5-card board, saved as "Best size <board>
<seat>, pot <pot>", with "(2)" after it where a report of another spot has that
name (`freeName`; two players only). Layout rules Pan set
while testing: the Chart is ONE CSS grid with a track per card, so columns
cannot overlap at any width; every hand grid is the same box in every view
(`.sr-grids`, four to a row, never under 330 px, text in a line that cannot
widen it); Chart, Grids and Barrel paths share one grouping (`S.by`: kind of
card, rank or suit); a river read keeps one sum per river card and its kind
(`rivers[..].v === 2`) so it can be grouped any way when drawn; a card in a
name or a menu is written in its suit colour (`cardsHtml`, `SUIT_COLOR` in
cards.js). The hand filter of the Grids is a FILTERS panel beside them that reuses
Browse's `.filter-row` look and rules (point to preview, click to keep,
INCLUDE / EXCLUDE, `S.hands`), not a row of chips. Browse's old runouts report was removed for these reports.

With three players (server level 70) the same report comes from the same code;
`three()` in the view tells. Its `positions` are the three seats, its `v` is 2 (a
page from before that refuses it instead of showing two of the three), and a
player who folded is `out` in a card's `p`.
- WHY (KIND OF BET, Compare's reasons) and trying other sizes need the
  two-player solver: they are greyed with one tooltip (`twoOnly`), where a
  report of two players has them.
- A player model is named as the server's list of lock edits names it: by the
  seat, or P1 to P3 in a spot without names (`historySeats`), not OOP and IP.
- Which action leads to another decision of the street comes from the node's
  `next`; two players keep their rule (`goesOn`).
- Barrel paths: a bet can be called by either of the others or by both
  (`callLines`), so a menu picks who calls. All others checking to the bettor on
  the river is walked over, one check or two.
- What needs no EV is read with `strategy_only`: the way there, the earlier
  streets and the rivers.

## Flop reports of three players

A run request with `three` (a three-player spot request) instead of `spot` is
a three-player report (server level 77). Only the three steps of a flop are
its own (`crates/server/src/three_reports.rs`); the run, queue, STOP, files,
estimate, `Room` and `Card` are the two-player reports'. Each flop's lines come
from `MwSolver::report_lines` (`crates/solver/src/multiway/report.rs`), with the
keys, depths and weights of `crates/solver/src/report.rs`, whose accumulators
both share (`Lines<N>` / `Line<N>`). For speed the two-player walk works out
showdowns, folds, equities and average strategies of several ranges at once, in
its own copy of the solver's sums: change both together. `cargo test --release -p
solver --test report_plain` compares every number with a plain read-out by the
solver's own functions.
- The file has `kind: "three"`, `lines: 3` and the three-player request as
  `spot`. A GTOpen from before level 77 wants `lines: true` and answers that it
  cannot read the report by node, instead of showing two of the three players.
- A player who folded is `out` in a line's `players` (no EV, no equity) and in
  the ribbon's `history`. A line nobody plays is kept at zero, so it opens.
- EVs count from giving up, as in Browse (`multiway::query::display_ev`). Every
  seat with any equity has an EQR, as in Browse (two players: from 2% equity on),
  and the average leaves out flops without.
- The file is written after every flop (two players: every eighth), since one
  flop can take minutes, and the open report follows it.
- Sizes per player (`seat_sizes`) work too. The settings line, Compare and the
  library name them by seat (`seat_sizes.js`).
- In a CSV file every player has columns of their own. A flop's weight is that of
  a player who is still in the hand: one who folded has none.
- Refused with 400: `sweep`, `villain`, `why`. The page greys them, and
  Standard report sizes too: that menu makes about 23 GB of solver data at 100
  big blinds, so a three-player report uses SETUP's sizes.
- The estimate goes by three-player reports only, as theirs says nothing about
  two players; without one the form says so. SHARE SOLVES gets none of them.
- A flop too big for the memory cap ends the report with that message, as with
  two players; the finished flops stay.
- Reading a flop out is mostly the three-way equities. On a busy M1 Max with
  three threads: about 4 s for a small spot, 6 minutes for a 5.5 GB flop, where
  one round with its accuracy check took nearly 10.
- Tests: `cargo test --release -p solver --lib multiway::report_tests`,
  `cargo test --release -p solver --test report_lines`,
  `cargo test --release -p server --test three_player_reports`,
  `node tools/test_report_form.mjs`, `test_report_turns.mjs`,
  `test_report_labels.mjs`.
