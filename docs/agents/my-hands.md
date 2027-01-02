# My Hands: the check, the list and its views

Reading files, checking hands, typed-in hands, tournaments, filters, leaks and charts. The opened hand is in [my-hands-replay.md](my-hands-replay.md). Part of the notes for agents; the rules for every change are in [AGENTS.md](../../AGENTS.md).

## Reading and checking hands

MY HANDS, played hands checked against the solve (tab `hands`; reader
`web/js/hand_history.js` with the sites of `web/js/hand_sites.js`, arithmetic
`web/js/hand_check.js`, words `web/js/hand_words.js`, page
`web/js/my_hands.js`, server `crates/server/src/hands.rs`;
`node tools/test_hand_history.mjs`, `test_hand_sites.mjs`,
`test_hand_check.mjs`, `test_hand_words.mjs`, `cargo test -p server hands`).
A hand history file is read IN THE BROWSER into plain hands (amounts in bb,
seats in preflop order, nobody's name kept) and stored as a session document
the page owns (`POST /api/hands/save {name, doc, fresh?}`, `get {name,
results_only?}`, `delete`, GET `/api/hands`; files in `saves/hands/`, which is
gitignored: a user's hands never go into the repo). A drop makes a NEW
session of only the hands no other session holds (Pan, 2026-12-17, picked
this over one growing session: his export is one growing file, and a second
drop used to solve every flop again): `addFiles` reads each session's
document for its hand ids (`knownHands`; the ids are nowhere else, and this
keeps it page only), `newHands` keeps the rest and `repeatsText` says under
the drop area how many were skipped and where they are; with nothing new no
session is made. A hand an older session could not read (`odd`) and this
reading can is taken again. CHECK has two parts.
BEFORE THE FLOP the page walks each hand down the game open in the Preflop
Lab (`walkPreflop`): a hand with fewer players than the game has seats is
played from the later seats (the first ones fold), a real raise takes the
tree's nearest raise, and at each decision of the user it reads the solve's
mix for the hand class and `POST /api/preflop/action-evs {path}`
(`PreflopSolver::action_values`: bb per action and class, the seat's best
reply afterwards against the others' solved play; a fold is minus what the
seat has in). AFTER THE FLOP (two players here; for three see "Three players on
the flop" below; four and more are not checked) the page builds one job per
hand (`flopJob`: the two ranges of `/api/preflop/export` at the line's end,
the real pot and stacks, the report menus with every real bet size put in
place of the nearest one, real raises as `N.NNx`) and `POST /api/hands/run
{name, jobs}` starts the hands worker: it solves each flop like a report
board (0.3% of the pot, 600 rounds), walks the hand and prices each decision
of the user with the best-reply values of `exploit_view`. Progress is GET
`/api/hands/status`, `POST /api/hands/stop` stops it; results are written
beside the session (`<name>.flops.json`) every few hands, so a stopped check
is picked up by CHECK THE REST. Reports and a hands run both want the solver,
so each refuses to start while the other runs (`claim_report`,
`hands::run`), and the worker starts the report queue when it ends. Rules:
a decision's loss is the best SOLVED action's value less the chosen one's
(solved: the range takes it 5% of the time after the flop, `PLAYED`, 1 in
1,000 before it, `RARE_STEP`, or it is the one chosen, or it is a fold, which
has no line after it; a check kept by 1.72.4 or older did not count such a fold
and is graded again when it is read, `regraded`), under 0.05 bb counts
as nothing (`NOISE_BB`), and so does an action the solve itself takes with
the user's very cards 5% of the time or more (`MIXED`, `inTheMix`: a solve of
finite accuracy does not price the two sides of its own mix alike, and
calling that a mistake would be wrong); the user's fold ends the check of the
hand; nothing is read behind an action of the OTHER player
that the solve does not make (the walk is cut and the row gets a grey tag
that says why); the user's own unsolved action after the flop is priced by
`play_sometimes` and solving on, as WHY does, and before the flop it is
priced roughly and ends the check; the user's cards are added to their flop
range at weight 0.05 when the solve never brings them there (`ADDED_WEIGHT`).

## The list, and how flops are solved

Keep the page in Pan's taste: one slim sortable line per hand, numbers in a
formatted tooltip at the pointer, progress beside the CHECK button, cards in
suit colours, grey tags with a tooltip instead of boxes. The list's first
two columns are the hand's number (its place among the session's hands, the
file's order; the site's own hand id is in the tooltip) and the day it was
played (`dayText`, the clock in the tooltip as the file has it, no time zone
change); sorted by either, unchecked hands keep their place instead of
going to the bottom. How the flops are solved is the user's choice, kept in
the browser (`readOpts`, shown beside CHECK only against a server of level 18,
`OPTS_LEVEL`): `order` "quickest" (the default; the worker sizes every flop
up first on a few threads, `size_up`, status `phase: "sizing"`, then solves
by `vram_estimate_bytes` ascending and reports `work`, the share of the
summed sizes done, which the page's time left uses; the bar itself goes by
the NUMBER of flops, `barShare`, so it agrees with the words beside it, and
the pace shown is the last minute's, `recentPace`, with the check's average
in its tooltip) or
"file"; and
`gpu_only`, which solves with `gpu_solve` alone and never on the processor.
A flop that fails on the card is judged by `card_verdict`: with no card
answering, under 2 GB free (full, or a stopped driver that reports 0), or a
flop that had plenty of room (under 60% of the free memory by the estimate)
the card itself cannot be used and the run ENDS with a sentence, because
going on would leave out every flop; any other flop is too big for what is
free now and is left out (`{ok: false, left: "gpu"}`, tag "too big for the
GPU", counted as not solved, tried again by CHECK THE REST, since closing
another program may make room). CHECK THE REST carries the number of hands
it is for, and beside it how many of them were left out as too big (Pan,
2026-12-11: "It's unclear to me how many of My Hands I can Check The Rest
for"). Pan's overnight check once crawled on the processor for hours
after a driver crash; that is what GPU only is for. A GTOpen without the part
for graphics cards has no such box (`card` in GET `/api/hands`): there it would
stop every check.

The line that names the game gets a yellow tag "rough solve" (`roughTag`, also
in Practice) when its seats could still gain more than `ROUGH_GAP` (0.05 bb a
hand) between them. `gameGap` reads that from the session. It says nothing with
a player model that rules only part of its seat's play, because what that seat
gives away is in the sum.

## Three players on the flop

Matt, 2026-12-28, of a 3-bet pot that three players saw: "Is it feasible to
include 3 way flop hands when checking My Hands?", and of the options "Yup
1&2": they join the normal check after the others, and each such hand has a
button that solves it alone. Page `web/js/hand_three.js` (pure,
`node tools/test_hand_three.mjs`), server `crates/server/src/hands_three.rs`
(a module of `hands.rs`; `cargo test -p server hands`), reading a solve
`crates/solver/src/multiway/played.rs` (`cargo test -p solver --lib
multiway::played`), server level 50 (`THREE_LEVEL`).

- THE JOB has `three` in place of `spot`: `{spot, menus}` with the three-player
  spot of `/api/multiway` (ranges from `/api/preflop/export3`) and a ladder of
  bet menus, the widest first (`THREE_MENUS`, the real sizes put into each). The
  WORKER picks the menu (`choose`): the widest whose work fits a few minutes
  and the memory there is, counted with `MwSpot::measure` without building
  anything. Which one it took is the result's `menu`. A flop too big at the
  narrowest is "too big for the GPU", as with two.
- TIME on the RTX 5090: about 0.6 ns a round for every entry the solve goes
  through (`MwSize::swept`), 40 to 60 rounds. `CARD_WORK` is set for about a
  minute and a half. It stops at 0.5% of the pot (`TARGET`), and a play the
  solve hardly makes is solved on for at most 60 rounds (`ASIDE_MOST`; what it
  earns stood still after 30 to 50). With 4 billion entries, 0.3% and no such
  limit, small pots with deep stacks took four to eight minutes. Six real hands
  (28 Dec 2026) then took 37 s to 3 min 40, 114 s on average, and graded the
  played actions the same. The results are saved after every flop of three.
- TIME on the processor goes by its threads: `CPU_WORK` and `CPU_MOST` are for
  each one the solver runs (`on_threads`). On an M1 Max (ten threads, 29 Dec
  2026) one needs 30 to 45 ns a round for every entry, the most in pots with
  tight ranges, and a flop takes 80 to 130 rounds. The limits are then about three
  and ten minutes. A normal raise with two calls 100 bb deep has 1,000
  to 1,250 million entries on the narrowest menu with ranges from the Preflop Lab
  (two suits), 1,700 to 2,050 with three suits, and wants 8 to 9 GB: 6 to 8 threads
  take the first, 9 to 12 the second, four neither. An Intel cloud machine (2.1 GHz)
  needed 47 to 54 ns. STOP leaves a round or an accuracy check where it is
  (`iterate_until`, `progress_until`).
- ORDER: flops of three come after all flops of two, in both orders
  (`solve_order`): they take many times as long, and a stopped check then has
  the most hands done.
- THE CHOICE "include 3-way flops" stands beside GPU only (`readOpts().three`,
  on unless the tick is taken away). The jobs are built and kept either way, so
  the button CHECK THIS FLOP (`threeButton`, `solveOne`) works without asking
  the Preflop Lab again. A session checked before this has no such jobs:
  `addThree` builds them from the game open in the Lab, which has to be the
  session's own (`isGameOf`), and says so when it is not. `rowsOf` takes the hands
  whose flops a check solves as its third argument (their ids, or true for a check
  another page started) and the choice as its fourth; `waits` marks a hand CHECK
  THE REST would solve.
- WHAT IS READ is as with two: the mix, what each action is worth to the user's
  two cards (their best reply afterwards against the others' solved play), the
  loss, the equity against BOTH ranges and how often both fold to a bet.
  `players` on a decision is how many were still in; two-player results have no
  such field. The accuracy asked for is 0.3% of the pot, but a solve of three has
  no guarantee that it is an equilibrium: the "?" beside THE SOLVE WITH
  (`THREE_TIP`) says to trust the big mistakes and not the small ones.
- The seven-deuce prize is left out with three players (the solver has none):
  `gameNotes` says so under the opened hand. With two it goes along (`flopJob`).
- WHY goes by what the two others do, as in Browse
  ([my-hands-replay.md](my-hands-replay.md#why)).
- NOT BUILT: which hands a line of WHY means, SHARE SOLVES, and four players or
  more.
- OPEN IN BROWSE fills the three-player Setup (`browseThree`): one list of
  sizes a street for all three, no wider than the menu the check used.

## Live hands, typed in

LIVE HANDS, typed in (Matt, 2026-12-22, from pictures: "Looks good, just
polish the look & professionalism of the phone view. Implement all of it.";
rules `web/js/live_hand.js`, page `web/js/live_page.js`, table
`web/js/hand_table.js`; `node tools/test_live_hand.mjs`,
`test_hand_table.mjs`). A DRAFT is the game, the user's seat and cards, odd
stacks and a list of events in CHIPS (never bb); `play(draft, upto)` runs
them and says whose move it is or which card is wanted, and everything else
is built on it. A changed step keeps what came after it as far as it still
fits (`refit`); a call carries no amount, so it follows a changed raise.
`toHand` makes the same hand object the file reader makes, plus `typed: true`
and `straddle: {seat, to}`, so check, replay, leaks and charts need nothing
of their own; `draftOf` is the way back for CHANGE THIS HAND. One place takes
every answer (the dock under the table; `stage()` says what is asked). The
draft lives in the browser's storage until it is saved. A typed session's
document has `title` (what people read; `name` is the file's, plain letters
only) and `live` (the table it was played at), and its summary `typed`. A
changed hand gets a NEW id in the old one's place, so nothing kept for the
old hand is read for it. `check('new')` checks only the hands without a
`pre` and keeps the others' results, unless the Lab has another game open
now: then it checks everything. `rules` in the session's `game` tells the
games apart, a number made from the config, the player models and the locks: as
many seats and chips has a game with other raise sizes or another rake too. The
locks are in it as `locks_mark` of `/api/preflop/session`, which goes by the
locked decisions and each hand's mix there. `locks` itself would not do: its
frequencies move while the same game solves on. The line that names the game has
the tag "locked decisions" then (`locks` in the session's `game`). `gameFit` compares straddles: a
hand with one needs a game with the same one, and the other way round. It takes
the game's own config, never `gameInfo`'s summary: that one has no `posts` and no
straddle, and up to 1.64.1 CHECK THIS HAND refused every straddle hand and every
game with a big blind ante. A hand has ONE ante, from each player;
a game's `bb_ante` is compared as each player's share of it.

## Tournament hands

TOURNAMENT HANDS (issue 216; made-up file tools/fixtures/hands_tournament.txt):
the reader gives such a hand `tour` (the tournament's number), and
`tourMisfit` in `gameFit` decides: the game takes no rake, it has no side game, and the stacks
that could be won or lost are within `FAR_DEPTH` (a quarter) of the game's,
the user's against the biggest other one and against every player who called
or raised before the flop. A site's stacks are before the ante, the Lab's
after it. With payouts that is not enough: `prizeMisfit` also compares how
often an all-in has to win to break even (`needToWin` in `web/js/icm.js`,
`node tools/test_icm.mjs`) at the hand's stacks and at the game's, within
`FAR_NEED` (5 points) against each player who put money in and on average
against those still in when the user first acts (10 bb beside 100 and 12 needs
69%, beside 56 and 56 it is 54%). Comparing every stack instead was tried on
the same solves: it refused nearly every hand and told good grades from bad
ones less well. A cash hand keeps its note instead: there the odd stack is the
exception, in a tournament it is every level. An ante the big blind
alone paid is `odd`: a check has no place for it yet. The replay has: where not
everybody paid the same (a dead blind counts here too), the hand has `antes`, one
per seat, beside `ante`, the biggest. In a
game with payouts `handIcm` gives the flop the hand's OWN stacks, for every
hand and not only a tournament's: the export's are the game's, and the
server refuses a flop played deeper than `behind`. How many players are left
is in no file, so the stage is what the user chose in the Lab.

## Knockouts

KNOCKOUTS: `ko` ('ko' or 'mystery') comes from the name, a buy-in in three
parts ("$4.60+$4.60+$0.80", the middle is the starting bounty) or the seat
lines; `heads` is each seat's bounty in STARTING bounties and needs both the
seat lines ("(1500 in chips, $6.90 bounty)", PokerStars) and the three parts.
GGPoker writes no bounties: no `heads`, the game's are used, `gameNotes` says
so. Betclic has the seat lines, and its start is worked out (site readers,
below). `bountyMisfit` is asked of EVERY hand in `gameFit`, not in
`tourMisfit`: a typed or cash hand has no bounties and may not be graded in a
game with them. With bounties `prizeMisfit` also takes the other player's side
(a big bounty on the user's head changes who calls them, not their own price).
In a stage preset a bounty of up to about 2.3 times the average stays within
`FAR_NEED`. `handIcm` sends the hand's own bounties; the shorter stack's
`behind` must be `effective_stack`, or an all-in leaves crumbs and no bounty
is paid: the server takes a difference in the sixth decimal as rounding and
refuses anything more.

## The phone

THE PHONE (`PHONE`, 760 px, the same line in app.css): the live hand is the
whole screen (`.lh` fixed), an upright table (`tableHtml` shape 'tall', the
replay uses it there too), and the answers as a sheet at the bottom; fields
are 16 px or the phone zooms in on them; a folded seat goes quiet by its ink
and not by fading, or the felt's edge shows through it. The tabs are one line
that slides. An unfolded folding phone gets the desktop page (viewport.js).

## A running check is shown everywhere

A RUNNING CHECK must be plain to see wherever the user is
(Pan, 2026-12-10: "my gpu is pegged", "i can't tell what's happening from the
UI"): the module asks `/api/hands/status` every 5 s on any tab (`watch`) and
follows a check it did not start (`attach`), the top bar's status pill shows
`busyText` ("checking hands · flop 13 of 2,104"; `handsBusy` in app.js, a
click opens the tab), the run line has STOP, the hand on the solver, the pace
and the time left, and the session list marks the busy session. A flop that
takes a while (three players: minutes) also says how long it still
takes, and its tip how close it is by now (`FlopClock` in `hands.rs` with the guess of `time_left.rs`,
`flop_pct`, `flop_goal` and `flop_left` in the status since server level 97,
`flopBits`, `checkLeft` and `leftText` on the page). Two GTOpen
programs can run from one folder (Pan has one on port 3737 for the phone and
one from the Start Menu, and looked at the one that was not checking): they
share `saves/hands/` but not their state, so the program that runs a check
keeps `saves/hands/checking.now` fresh (`keep_mark` in `hands.rs`: its
process id, the time, its status, every two seconds) and the other answers
`/api/hands/status` from it, refuses `run`, a fresh `save` and `delete`, and
passes `stop` on through `checking.stop`. The mark only SHOWS a check; it
cannot keep two apart (both programs asked at the same moment read "nobody",
both start, and on one session each writes the whole results file over the
other's: 77 of 100 tries in a test with two real programs). What does is
`RunLock` (`claim_in`): `run` takes an operating-system lock on
`saves/hands/checking.lock` (`File::try_lock`) before it starts the worker
and the worker gives it back when it ends. A program that crashes or is
killed loses the lock with its process, so there is never a stale lock to
clear; the file itself stays and holds nothing. The page needs nothing for this: it
follows that check like any it did not start, and reads the session again
when it ends (`finish`) instead of writing back its own copy. The same goes for
the page's own check: a hand typed in on the phone while the PC checked the
session was gone when that check ended, up to 1.72.4. `S.doc` and `S.results` are
of the session SHOWN, not of the one checked: the user may look at another one
and come back meanwhile. A check that ends with no page open leaves the numbers
in the list as they were; `select` puts them right. The page also reads the
session again before a check or a hand's WHY starts: CHECK THE REST on a page that had missed
a newer check solved the older one's flops, with that game's ranges. The same
before a typed hand is added, changed or deleted (`sessionNow`) and before the
endings a dropped file brings are filled in: never write a session back from
`S.doc`, another page may have added hands since. What goes wrong in a check is
said of its own session (`told`), which may not be the one on screen by then: a
message names it, and `select` says it once more when that session is opened. A
session that was deleted on another page is a 404, like an endpoint an older
program lacks: `isGone` tells them apart, the page takes it off the list, and a
hand typed in for it goes into a new one with the next SAVE. Dropped files are read one drop
at a time (`addFiles`), because the next one has to know the hands and the
session names the one before it took (`node tools/test_hand_run.mjs`).
Reports and solves are NOT told of each other across programs. The server's
`seconds` only moves when a flop ends, so until the first one has the page
counts the time itself.

## Filters

The list has FILTERS (Pan, 2026-12-11: "by date, spot type, lost bb, worst
decision street, seat, hole card type at least"; `web/js/hand_filter.js` the
pure part, `node tools/test_hand_filter.mjs`; the view is `filtersHtml` /
`popHtml` in `my_hands.js`): one line of buttons over the list, each opens a
small box (`S.pop`, one at a time; a click elsewhere or Escape closes it).
`S.filter` holds a set per kind; picks of one kind are alternatives, the
kinds narrow each other (`keeps`). The kind of spot is `spotOf(hand)`: the
pot by the number of raises before the flop, the user's part (the last raise
is theirs, they stayed in without it, they folded) and who saw the flop. The
hole cards are a 13 x 13 grid with groups (`SHAPES`). The line sits in
`#mh-filters`, outside `#mh-listbox`, so the list can be drawn again under an
open box while a check runs; typing in a box redraws only the list and the
words on the buttons (`filtered(true)`), so the box keeps the focus. The
tiles and In short stay the whole session's; the line gives the count and the
loss of what is left. Filters go back to empty when another session opens.
Page only. `.mh-chip` is the replay table's chips: the picks are `.mh-pick`.

## Tag and note

A hand can carry the user's own color TAG and NOTE (issue 226, PR 318;
`web/js/hand_mark.js` the pure part, `node tools/test_hand_mark.mjs`). The
place is the user's choice (Matt, 2026-12-26, "more elegantly and cleanly"):
ONE mark in front of the hand's number (`markHtml`, a dot for a tag, a page for
a note, in the tag's color; the note in its tooltip), and nothing in THE SPOT,
so the rows stay slim and in line. A click on it opens a small box with the
five colors and the note (`openMark`), without opening the hand. A hand with
no mark shows a faint ring while the pointer is on its row or the hand is
open; without a pointer that hovers only the open hand has it. The open hand
shows its note beside the table (`noteHtml`) and nothing when there is none.
The filter button (`mark`, "Tag") is there once a hand is marked. On a phone
the mark stands beside the seat. The tags leave out green, yellow and red,
which are verdicts against the solve.

The marks are NOT in the session's document: the page writes that back whole
(the end of a check, a typed hand), and a page open since before a phone's
note would take the note away. They are in `saves/hands/<name>.notes.json` by
hand id (server level 41, `NOTE_LEVEL`; hands.rs "tags and notes"), changed one
hand at a time by `POST /api/hands/note {name, id, tag?, note?}` (a part left
out stays, "" takes it off), and come as `notes` with every
`/api/hands/get`, so a running check brings another window's marks along
(`takeMarks`). Each row of the list has its hand's as `row.mark`. A change is
sent 0.7 s after the last key, or at once when the box or the page closes
(`keepalive`), and again every 5 s while GTOpen does not answer (`unsaved`).
The box hangs on `document.body`, so a list drawn again under it leaves the
typing alone (`placeMark`). A changed typed hand takes its mark along to its
new id (`saveTyped`); deleting a session deletes the file.

## Leaks

Under the tiles a switch picks the VIEW (`S.view`): HANDS (the list), LEAKS,
YOU VS THE SOLVE, PREFLOP CHART, OVER TIME or OPPONENTS. LEAKS came first
(Pan, 2026-12-11, after reading DriveHUD's manual: "My Hands is missing a lot
of potential analytics ... to help identify leaks"; he picked four views,
leaks first; `web/js/hand_leaks.js` the pure part,
`node tools/test_hand_leaks.mjs`; the view is `leaksHtml` in `my_hands.js`).
Every checked decision gets a place in words (`contexts(hand)`, one per
timeline entry: the spot, the street, the line that led there, what the user
held), and a group's mistakes of one kind of action are one leak
(`leaksOf(rows, by)`): `times` the decisions of the group where the action
could be taken, `you` and `solve` how often it was taken there by the user
and by the solve WITH THE USER'S VERY CARDS (the mean of `mixOf(d)`, counted
only where the solve holds those cards), `mistakes` and `lost` by `counted`,
so the leaks add up to the list's losses. "Too often" needs the user two
points over the solve (`OFTEN`); otherwise the line reads "the wrong hands",
and a bet where the best action is another bet is "the wrong size". A bet is
an aggressive action where a check is on the menu after the flop, a raise
everywhere else, all-ins included (`kindOf`). The filters narrow the hands
the leaks are counted from (`passing`). A click on a leak goes to the list
with only its hands (`S.leak`, shown as one more button of the filter line),
and the replay of such a hand opens at the deal like any other (`replayAt`;
`at` still names the leak's decision for each hand). No
letter grades, no radar chart, no "healthy range" taken from other players:
the yardstick is the solve of the user's own spots. Page only.

## You vs the solve

The third view is YOU VS THE SOLVE (`statsHtml`; the second of the four
views): a fixed list of known numbers (`STATS` in `hand_leaks.js`: VPIP, PFR,
raise first in, 3-bet, fold to a 3-bet, big blind defence, c-bet, fold to a
c-bet, turn and river bets, folds and raises), counted by `statsOf(rows)`.
Each context carries a `tag` for this (before the flop: what the user faced,
the seat, whether it is the hand's first choice; after it: the street, what
they face, who made the last raise or bet before, position), a number is the
decisions its `in(f)` takes and the kinds of action its `does` names, and
`you` / `solve` are counted like a leak's. Its cost is the mistakes that
moved the number (the user did the thing where the best action is not it, or
the other way round). VPIP and PFR go by the first choice of a hand, and a
walk in the big blind is no choice. A click goes to the list with those
hands, like a leak. Known poker terms stay (VPIP, PFR, 3-bet, c-bet), each
with plain words in the tooltip. Page only.

## Preflop chart

The fourth view is the PREFLOP CHART (`chartHtml`; `chartOf(rows, { pre,
vs })`, `chartSpots`, `chartWords`, `CHART_SPOTS` in `hand_leaks.js`): for one
spot before the flop (`tag.pre`; against an open also by the seat that
opened, `tag.vs`) two 13 x 13 charts, what the user did with each hand class
and the solve's mix WITH THOSE VERY DEALS (the mean of the mix over the times
the class was dealt there, so no Preflop Lab game has to be open and a class
never dealt is dark in both). A class is "far from the solve" (yellow frame)
with two mistakes or more that are at least half its deals (`FAR_TIMES`): one
spot gives a class only a few deals, so shares alone would mark noise.
WHERE YOU DIFFER adds the mistakes up by what was done and what the solve
likes best ("You fold, the solve raises") with the classes, costliest first.
A cell opens every deal of its class in the spot, a box its mistakes. The
SEAT buttons are the filter line's Seat (one seat or all; `cseat` writes
`S.filter.seats`), so there is one truth for the seat. Page only.

## Over time

The fifth view is OVER TIME (`timeHtml`; `web/js/hand_trend.js` the pure
part, `node tools/test_hand_trend.mjs`): `periodsOf(rows, by)` cuts the
checked hands that have a date into sittings (a break over `SITTING_GAP`
minutes starts a new one), weeks (from Monday) or months, on the file's own
clock, and the page draws one bar of bb lost per 100 hands for each (the
last 60 at most; the scale goes by the bars with 50 hands or more, a taller
one is cut and marked). `trendsOf(rows)` takes the costliest leaks by spot
and compares the first third of the hands with the last third, by the
NUMBER of hands so both sides weigh the same: `fixed` or `worse` only when
the count of mistakes moved by two standard errors or more and the cost
moved the same way, `early` under `TREND_MISTAKES` mistakes, else `same`.
Do not call a trend from the bb alone: a few big pots swing them. A bar and
a leak row open their hands like a leak. Page only.

## Opponents

The sixth view is OPPONENTS (`themHtml`; `web/js/hand_pool.js` the pure part,
`node tools/test_hand_pool.mjs`, on the page `tools/test_hand_them.mjs`): what everybody else at the table did, counted
the way a tracker counts it (`countHand`), beside the user's own numbers in the
same hands. A session keeps nobody's name, so it is all of them together, never
one player. It needs no check and no solve: a session that was not checked shows
the buttons HANDS and OPPONENTS alone (`NO_CHECK`). THIS SESSION or ALL SESSIONS
picks the hands, a hand in two sessions counting once. Cash games and tournaments are
never counted together: the open session says which (`mostlyTour`). `readPool` reads them: a
changed list makes what was read before it void (`S.pool.round`), and a session
that could not be read is named, with TRY AGAIN. Of the filters only Date
and Seat count and show (`POOL_KINDS`): one that picks hands by what happened in
them would bend every number. A gap to the user's number is drawn grey, because
another way to play is no mistake. A number counted under `FEW` times is grey.

Compare `countHand` with `tools/phh/analyze_phh.py` and `bet_sizes.py` when
changing how opportunities are counted. VPIP here excludes walks. The Date
and Seat filters apply to the same set of hands on both sides of the table.

MAKE A PLAYER MODEL opens the Preflop Lab's model editor with a draft
(`modelOf`, `newModel` in `preflop_lab.js`); it is saved there or not at all.
Every number leans on an average online player's by `LEAN` chances, the NL25
pool of `cache/archetypes.json` (`USUAL`; lead and stab are judgment), so a few
hands make a sensible player and a thousand make their own. The folds after the
flop are not the table's: `foldsOf` fits the line the models play by
([bet_sizes.md](../bet_sizes.md)) to every bet faced, with a raise of their own
bet, an all-in and a pot with a third player counted as the size they are folded
to like. The usual bets and the pace are those of `query.rs` (`USUAL_BET` and
`SIZE_SENSE` in `postflop_context.js`, `tools/test_postflop_context.mjs` compares
them). So the model's number is mostly lower than the table's: it is the fold to
the usual bet, 40, 55 and 50% of the pot, with two players. Which hands a player
picks (`flatten`) can not be counted: it is the value of the type their VPIP and
PFR make. The fold to a 4-bet follows the rule of `tools/coinpoker/analyze.py` (80 bb in
play, less than a quarter of them in the 4-bet); without that number a model hardly ever
folds to one ([player_types.md](../player_types.md)).

## Result column

The list shows that result too (Pan, 2026-12-19: "Can you show a column of
how much I won/lost in the hand so I can sort by that as well"): the column
RESULT, BB after THE SPOT, the facts of the hand on its left and the check
on its right. `handNet(hand)` in `hand_replay.js` is the last frame's `net`
(kept per ending, the list is drawn often; 0 for a hand folded with nothing
in, null with no ending or no winner named) and `netText` writes it with its
sign, in plain ink like the replay. The first click on the heading sorts the
biggest loss first, the second the biggest win; hands with no result go to
the bottom either way, and unchecked hands keep their place (their result is
as real as any). Under 1,400 px of window the list's cells sit closer, so
the list is no wider than it was before the column. Page only.

## CoinPoker's export

CoinPoker's own export is NOT the PokerStars text (1.30.0 read every hand of
it as "not no-limit hold'em"; made-up hands in every shape are in
`tools/fixtures/hands_coinpoker.txt`): the header says `NLH (₮sb/₮bb)` or
`(₮sb/₮bb/₮ante)`, and `NLH BombPot` or `PLO 4` for the games the reader
leaves out and counts (`gameOf`, `readHistory`'s `left`); the user is always
`Hero` and the others a new random id each hand; `P: ALLIN ₮x` is an all-in
call, bet or raise alike, x the chips put in NOW; `P: STRADDLE ₮x` is the
first line AFTER the cards; `P: posts auto big blind ₮x` is an extra blind;
a blind posted all-in ends in ` ALLIN`; `P: RETURN ₮x` is the uncalled bet;
`SPLASH dropped ₮x` before the blinds is a splash pot; a hand run twice
names its streets `FIRST FLOP` (even one with betting on it), `SECOND TURN`,
and the reader keeps the first board, since everyone is all-in before the
boards part. One table has small blind = big blind = ante, where the small
blind may check: `gameFit` does not check a hand whose ante or small blind
is more than `FAR_BB` from the game's. One export holds every stake the user
played, so a session is named by the usual one (`usualBb`).

## Sites with a format of their own

SITE READERS (`web/js/hand_sites.js`; `node tools/test_hand_sites.mjs`) for
Winamax, Betclic (its own program; its files from before December 2024 are
iPoker's), Ignition / Bovada / Bodog, 888poker, partypoker (the old client's
text, and the one of today's client and of the histories sent by mail), ACR
and its network (before and since 2019) and iPoker (XML). What each format
looks like stands above its reader. `readHistory` stays the one way in: a
hand's first line says whose it is (`siteOf`), so one file may hold hands of
several sites, and the PokerStars and CoinPoker hands go the way they always
went.

A reader only says what happened (`Deal`: the seats, every chip put in, the
cards, who was paid). `writeOut` goes through that once with the chips counted
and writes it down as PokerStars-style lines for the players P1, P2 and so on;
`readHand` reads those, and `readSite` puts the id, the date and the
tournament back. So the rules of a hand stand in one place, and no name leaves
the file. The id has the site in front (`winamax-`, `ignition-` for all three
brands, `888-`, `party-`, `acr-`, `ipoker-`, `betclic-`), since two sites may
use the same number; the page shows it without (`siteNumber`).

A WRONG NUMBER IS WORSE THAN NO HAND. `writeOut` says "the amounts do not add
up" when somebody puts in more than they have, a call is not what it had to
be, the two amounts of a raise disagree, or the winners took something other
than the pot less the rake; "a move is missing" when a player with chips was
passed over; "the end of the hand is missing" when two are still in and the
board is not full. After the first and the last the hand has no `end` either.
Where a file names no rake (888poker, the old partypoker, some iPoker and
Ignition hands) up to 10% of a cash pot is let go as rake. The part of a bet
nobody called is in what the winner collected at some sites (`withBack`), at
Betclic in some hands, which the pot it names tells apart; `settle` takes it
out, so `won` never has it. What only the whole file knows (the full blind of
a table where the big blind is all-in, that a tournament has bounties,
888poker's cards in Spanish letters) is gathered first (`siteNotes`). A hand
whose big blind stays unknown is counted as unread.

Ignition's files show everybody's cards: `shown` keeps only those of players
still in at the showdown. In a knockout tournament of these sites a hand has
`ko` and no `heads`: none of them writes what a bounty was at the start.
Betclic is the exception. Its seat lines have every bounty, and at the start
of its knockouts that is half of the buy-in. A bounty only grows, so there are
`heads` when the tournament's smallest one in the file is just that, and else
only `ko` (`betclicNotes`). Its SKO ("Smash Knockout") draws lots for how much
of a bounty is paid, on average all of it: 'ko', not 'mystery'.

Not seen by the reader: a player whose only line was a fold, when that line
is missing, looks like one who sits out (partypoker does not say who does).
Betclic writes of a raise only what it comes to, so a wrong amount in one
passes when the same player raises again on that street.

They were tried on almost 12,000 real hold'em hands (December 2026). Thin:
seven hands of ACR's format since 2019, few cash hands of Winamax and
partypoker, of iPoker's clients since 2019 only Omaha hands and one made-up
hold'em file, and of Betclic 4,416 hands of Spin & Rush but only 4 of cash
games and 29 of one knockout, all from Betclic.fr, none with a straddle, a
blind posted to come in or a board run twice. A user's file that is not read
right is the best sample there is: ask for it, and keep it out of the repo.
The files in `tools/fixtures/` are made up and tell the same few hands in
every format. The test holds each against `hands_twins.txt`, the same in
PokerStars' words; then it changes each amount and leaves out each move in
turn, and the hand has to come out odd or unchanged. A new site is a reader in
`SITES` and such a file. Then hold real samples against what their file names
say (cash or tournament, stakes, seats): that found a cash hand read as a
tournament's, because the euro sign stood behind the number, which adding up
chips could not.
