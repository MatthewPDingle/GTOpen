# Practice

The fifth tab. Part of the notes for agents; the rules for every change are in [AGENTS.md](../../AGENTS.md).

## How it works

PRACTICE, the fifth tab (Matt, 2026-12-22, from the same pictures; page
`web/js/practice.js`, rules `web/js/practice_deck.js`, `node
tools/test_practice.mjs`; server `practice.rs`, server level 33,
`PRACTICE_LEVEL`). Whatever a hand comes from, it is a My Hands hand cut off
at a decision (`leadTo`, `solveHand`, `preflopHand`) plus that decision as the
check keeps one, so the table, ODDS and WHY are the replay's own
(`hand_table.js`, `hand_panel.js`). A hand of the open solve has two seats and
the spot's pot as antes; `hand.button` names the button's seat there. The
leaks need no server work and no newer server. With payouts or a side game the
odds under a question (`plainOdds`) count them as
[ODDS](my-hands-replay.md#odds) does, by the `prices` of the decision, and say
"in chips" where those were not kept. The solver part is
`solver/src/deal.rs` (deals two hands that can be held together by their
weights, plays the other seat and the board to the user's next decision) and
`preflop/deal.rs`. Rules that matter: both only follow actions the range
takes at least `PLAYED` (5%); a user's answer under that is `off` in
`graded` (no price, a small miss, the hand ends) unless it ends the betting
(`ends`), is in the mix of those cards, or is what the check solved on
aside. In an open solve of two or three players a decision the user locked is
not dealt: its play is the user's own, not an answer to learn. The same goes for
a seat that plays a player model; the user plays another one, and a locked
decision later in the hand is played as locked (`settled`, `plays_a_model`). The
solve is
only read, and a hand carries the name of the solve it
was dealt from: `/act` and `/why` refuse it once another spot is open, a round
takes no hand of another solve (`dealSolve`) nor of another game in the Lab
(`dealGame`), and SHOW IN BROWSE opens one only
while its spot is open (`sameSpot`): its line means something else in another
(`node tools/test_page_solves.mjs`). DEAL first reads again what is open
(`startFlop`, `openGame`): a phone may have opened something else since the
picks were drawn. `/act`
and `/why` are asked while the user reads, so CONTINUE is ready. The first
answer counts, TRY IT AGAIN does not. DRILL HERE under Browse's actions
(`renderDrill`, `practice.drill`, `drillTitle`) is a round from one decision:
`/deal` takes its `path` (server level 52, `deal_at`) and deals the two hands
by how often they get there. `/api/node` says where that works (`drill`,
`can_deal_at`): solved, no lock changed since, something to decide, and no
step on the way under `PLAYED`; and which solve it is (`solve`), so a click
after another spot was opened elsewhere says so. The page shows the button by
that alone. A solve or game that is far from done has a tag "rough solve" before
a hand is dealt from it: `roughSolve` (over `ROUGH_PCT`, 1% of the pot; a lock or
a player model is held in that figure, so it does not count as rough) and My
Hands' `roughTag`. Rounds are kept in `saves/practice.json` (the last 200), saved
after every answer.

## A new flop every hand

"After the flop" on the start page (Matt, 2026-12-29, from pictures: no fifth
box, the box of the open solve does both; server level 68, `FLOPS_LEVEL`). Its
two choices are the line (the open spot, or a two-player line of the game in the
Preflop Lab) and the flop (`ALWAYS NEW`, or the open one). `afterFlop` in
`practice.js` says what they come to; the names of the lines, a hand of one at
its whole table (`atTable`) and the words are `web/js/practice_flops.js`.

**The server** (`practice_flops.rs`) has one round at a time (`FlopsState`) with
a worker of its own that solves flops as a report does (`board_set_up`,
`report_solve_inner`, 0.35%), always one ahead: `now` is what hands are dealt
on, `next` waits. `/api/practice/flops` starts a round from a spot without a
board, `/deal` with `round` takes the next flop, `/flops/end` ends it. Rules
that matter:

- A deal never waits for a solve. Before the first flop is there it says how far
  it is (`wait`) and the page asks again. Later the hand comes on the same flop,
  with `next` for the line under the title. This is what makes it usable
  without a graphics card, where a single-raised flop takes minutes.
- A hand names its flop in `solve`, so `/act` and `/why` work as with the open
  solve (`solve_of`). The flop of the hand before is gone once the next hand is
  dealt, so such a round does not deal ahead (`lookAhead`), and "practice these
  again" grades by what the page kept (`gone`): no server, and WHY only for the
  first answer.
- A decision on the flop reads the whole solve, seconds for a big one. So the
  worker looks at the ones a hand can begin with as soon as a flop is solved
  (`look_ahead`), and a flop keeps what was looked at (`practice::look`, never
  for a flop open in Browse, which can change). Hands then come at once.
- Everything else comes first. Whatever the user starts calls
  `share::make_way`, which ends the flop that is being solved; the worker looks
  at `share::asked_for` before it begins. Add both to anything new that solves.
- The flops are in memory only: at most two. They go with the round, when
  another spot is opened (`replace_postflop`), and after 20 minutes without a
  hand (`IDLE`). `/deal` answers 410 then, and the page starts the round again.
- SHOW IN BROWSE makes the flop the open solve (`/flops/open`, regrets and all,
  so it can be solved on) and the round goes on. A hand whose flop is gone is
  built and solved again (`openPracticeFlop` in `app.js`).
- A new flop knows nothing of the locks and player models of the open spot.

Tests: `cargo test -p server practice`, `cargo test -p solver flops_are_found`,
`node tools/test_practice.mjs`, `node tools/test_page_solves.mjs`.

## Read the player

The fourth choice of the start page: a stranger's hands, who is this, the
answer. It needs no solve and asks the server only for the list of the player
types (`/api/preflop/archetypes`, several MB: `once` in `api.js` loads it once
for the Preflop Lab and Practice). The rules are `web/js/reads_deck.js`, without
page code; the page is `web/js/reads.js`, which `practice.js` asks for its box
and its screens. `node tools/test_reads.mjs` (about half a minute).

**The deal.** A table of eight, 200 bb deep, like the $2/$5 game of
[player_types.md](../player_types.md), section 4. The stranger is any of the
seven `Data · <type>` entries, each as likely as the next, in a new seat every
hand. `mix(type, spot)` is how often they do what:

- First in and over limpers: the type's own numbers over all seats, wider late
  than early by the profile generator's seat prior (`bySeat`).
- Facing a raise: `cont_vs_raise` with its size bands and `threebet`. Once
  somebody has called that raise: `cont_squeeze` and `squeeze`.
- After the flop: `cbet` for whoever raised or bet last and `donk` for the
  others. Against a bet `fold_to_bet` and `raise_bet`, which move with its size
  as in the player models (`answerTo` in `postflop_context.js`,
  [bet_sizes.md](../bet_sizes.md)).
- The same for every type, so no evidence: the sizes they bet and raise, how
  often a limper re-raises, and who goes on when a raise they called is raised
  again (`CALLED`, `LIMPED`).
- The other seats play the average of the pool. Walks are dealt again, nobody
  5-bets, and a hand that gets to the end is always shown.

**The evidence** (`evidence`) uses the same `mix`, so the deal and the answer
cannot drift apart. What to keep to:

- Only what the page shows may count. Hands folded at once are only counted
  there, so they count by the average over the seats (`rates`); all else is in
  the words of `handWords`. Something new the types differ in has to be shown
  there too.
- "70%" comes true 7 times in 10, because every type is dealt as often as the
  next. At a real table a fish is far more common than a maniac, and the tip on
  the bars says so.
- Which cards a type shows is our own estimate: the part of the deck they play
  that way before the flop (`holds`), times how well it goes with the play after
  it (`sense`, the same for every type). So a strange hand is a hint and never a
  proof.

**The answer** is judged by the hands, not by luck (`judge`). A type they fit at
least two thirds as well as the true one, and at least 10%, is no mistake. Any
other costs what the plan for the named type gives up against the true one:
`COST[said][is]`, the $2/$5 table of player_types.md, section 4.2, a costly one
from 25 bb/100 on. `cuesFor` names the two or three things that tell those two
types apart best, and only where the two numbers it writes show it (`POINTS`,
`SEEN`, `APART`). What to do against the player (`against`) is from sections 3
and 4 there: add no advice the study does not have. Station and folder are said
by type, since the file's flop number is for smaller bets than the study's.

How often the likeliest type is the right one (3,000, 1,500, 600 and 240
players of each type). The start page promises the first three of "all":

| hands | all | nit | tight-passive | TAG | fish | LAG | whale | maniac |
|---|---|---|---|---|---|---|---|---|
| 12 | 55% | 61 | 41 | 36 | 49 | 47 | 76 | 76 |
| 25 | 71% | 71 | 58 | 51 | 72 | 64 | 90 | 91 |
| 60 | 87% | 80 | 83 | 71 | 92 | 85 | 98 | 100 |
| 150 | 98% | 96 | 98 | 92 | 100 | 98 | 100 | 100 |

**The round** is ten players, kept like the others (`readsRecord`): `kind:
'reads'`, players for `hands`, and `lost` in bb a hand (bb/100 over 100), so a
page that does not know the kind still shows it right. `watch` is how many hands
were watched, `fair` the guesses that were no mistake though not right.

**The words.** The stranger is "they", the type's name or "this player". In the
list of hands every verb is the stranger's ("limps first in, then folds to CO's
raise to 6"). The test reads every text of 300 players for both.

When the file or a number in it is missing, the box says so and there is nothing
to press (`typesOf`).

## Three players

The open solve can be a three-player one (server level 71, `THREE_LEVEL` in
`practice.js`): `/api/mw/practice/deal` and `/act` (`practice_three.rs`), dealt
by `solver/src/multiway/deal.rs`. Same bodies and replies, with three hands in
`cards`, `stacks` for `stack`, and `won` by player at the end of a hand, since
there can be side pots. The page asks `/deal` by the players of the round's
solve (`api.practiceDeal(body, n)`: a round on new flops is of two whatever spot
is open), so a round first looks whether the open solve is still of its own kind
(`MOVED` in `practice.js`), and `/act` by the number of hands in `cards`. The
solve's name begins with `3-` (`named_solve` in `practice_three.rs`). The user's
seat is its own pick (`seat3`), so the two-player pick stays; ANY draws one, and
takes another where that seat has no decision left to ask about (`deal_any`).

- "After the flop" with a three-player solve open (`afterFlop`, `flopBox`): the
  open spot on its own board, each seat or ANY, the street and close ones. There
  is no `ALWAYS NEW`: the flops of a round are solved for two players
  (`practice_flops.rs`), and a flop of three takes too long to solve while a
  hand is played. So none is solved ahead, and HOW IT WENT has no line about
  kinds of flops. The box says so in its text and under "?" beside the board.
  The two-player lines of the Preflop Lab stay in "The line" and deal as they do
  beside a two-player solve.
- Three hands are drawn by the ranges' weights and thrown back whole when two
  share a card: drawing them one after the other would make some hands too
  frequent (`draw_cards`).
- An answer is graded by what `/exploit` says each action is worth to the
  cards, as with two players, worked out for the player to act alone
  (`MwSolver::graded_decision`). The first street's prices are kept for the next
  deal (`PRICES`): on a big flop they take some seconds. They are kept until the
  spot is solved on or a lock or a player model changes
  (`multiway_api::answer_state`, which counts both). Do not key them by the
  locks themselves: a model locks every decision of its seat, and reading them
  all for each hand takes longer than the prices.
- A seat that plays a player model is not dealt, and ANY takes one of the
  others (`MwSolver::plays_a_model`, as with two players). When all three play
  one, the deal says there is nothing to learn.
- Where Browse shows no EVs at all (`ev_skipped: "all"`, the first street of a
  tree over 1.2 billion entries) the decision is `unpriced`: no price, and the
  answer is judged by the solve's mix with those cards (5% and more is right).
  The page says so before the answer, under it and in the round's summary.
  "Close ones" are then hands the solve mixes, and a hand ends (`blind`) where
  the solve never brings the user's cards. Later streets have prices.
- `ends` marks a fold and an action nobody acts behind. A river call is not one
  of them while a player is still to act: `closes` in `practice_deck.js` goes by
  `ends`, not by the street.
- `folds` is how often BOTH others fold (`all_fold` in `played.rs`), nothing when
  one of them is all-in. ODDS is the one of My Hands. There, too, nobody can
  bluff a player who is all-in (`stuck` in `moneyAt`).
- The hand is over when the user folds, whoever is left (`out`).
- DRILL HERE works as with two players (server level 74): `path` and `solve` in
  the deal, `drill` and `solve` in the `/api/mw/node` reply, `can_deal_at` and
  `deal_at` in `multiway/deal.rs`. The three hands are drawn from the ranges at
  that decision, a folded player's too, since those cards are gone from the
  deck. Whether a line is too rare is read on the card the solver visits, so
  suit twins never disagree about the button. In an `unpriced` decision the user
  gets no cards the solve hardly ever brings there (`HELD`). The title names
  the last bet and what the player behind it did (`drillTitle`).
- WHY (`/api/mw/practice/why`, server level `THREE_WHY_LEVEL`; `{solve, path,
  cards, chosen}`, the reply `{why: null, whys}` in My Hands' shape) comes after
  the answer as with two players, by what the two others do
  ([why.md](why.md#three-players)). It asks for Browse's splits of the whole
  range and shows the user's hand of each (`of_answer`): the hands of a round
  come back to the same few first decisions, whose splits are then remembered.
  The solver is let go of every tenth of a second, so the next deal does not
  wait for it. An `unpriced` decision has no WHY, nor has an answer the solve
  hardly makes; the page says so.
- Tests: `cargo test --release -p solver --lib multiway::deal_tests`,
  `cargo test --release -p server --test three_player_practice`,
  `node tools/test_practice.mjs`.
