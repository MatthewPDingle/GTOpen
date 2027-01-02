# WHY: why a hand bets

How the split is worked out and which words the page uses. WHY in reports is in [reports.md](reports.md), in My Hands in [my-hands-replay.md](my-hands-replay.md). Part of the notes for agents; the rules for every change are in [AGENTS.md](../../AGENTS.md).

## How it works and what it says

Browse's WHY view (why a hand bets; `crates/solver/src/reasons.rs`,
`crates/server/src/why.rs`, `web/js/why.js`): with both strategies fixed a
hand's value is linear in the other player's reach, so `POST /api/why {path,
base?, target?, groups}` values every hand against each piece of that range (a
combo with its suit twins) after the check and after each reply to the bet,
and returns per hand the bet-minus-check EV split into `parts` (gains
value / denial / bluff / draw / later / block; costs lost / pays / bloat /
raised; `split` is a gain from hands level with the hand: a fold gives up
their half of the pot, a call against a fold wins the other). What one kind of the other
player's hands on one side of the hand brings by one reply goes WHOLE to one
part, by the reply, its sign and who is ahead on the board AS IT LIES (not on
equity). A gain from a better hand that stays in is `draw`, `later` or
`block` by HOW THE POT ENDS (`traverse_ends_against`, `Ends` in
`best_response.rs`: the value by showdown won, pot taken, split, fold,
showdown lost): the hand gets there, the better hand folds to a later bet, or
the hand only loses less. Until 1.67 all three were `draw`, and Matt's A4 on
T55 read "Improves: called by quads, with a bigger pot for when it improves"
(23 Dec 2026). `how` gives every part's amount by those five endings (a part
of folds goes by the endings the fold saves the hand from), then how much of it
the other player's raises bring, how often its hands meet the hand, and how
often the hand then gives up (`HOW` in `why.js`). `kinds` says of every kind
on every side how much of the range it is and how much of it folds, calls and
raises. The page picks its words by them: "raised by worse: ace high" where the ace high that brings
the value raises rather than calls, "folds out air before they can bluff or
catch up" where a check would mostly end in a fold, "before a free card" where
it would end in a lost showdown, "Wins less: called by top pair, which pays
more after a check" where the pot is not what costs, "and has to fold" by how
often it does, "most / half the / some" for a kind that folds on one line and
stays in on another (`namesOf`), and a last line that says what they do and how
much of what stays in the hand is ahead of (`factsText`). Read by two Opus 5.6
agents over 100 flops, one of them blind (old words against new on 60 spots
nobody had worked on: 59 for the new); what they found is what these rules
are. THE WORDS ARE HELD AGAINST THE CARDS: `tools/why_check` solves flops
of a list, keeps every holding's numbers, prints the page's words over all of
them (`read.mjs`), tries rules without solving again (`rules.mjs`) and counts
every name of a hand that is untrue where it stands (`check.mjs`): run it
after any change to the rules or the words. The reply also has `who`: which of the
caller's `groups` (one label per hand of the other player, in `/api/node`
order; the page sends its own hand types) each part comes from. The other
player's hands that are LEVEL with the hand (as strong on the board as it
lies: AK against AK) are listed apart, as group 255 (`SAME_HAND`), whatever
the caller's label, and the page names them "the same hand": raw equity
alone put them "behind", and AK was told it was behind "better ace high"
(Matt, 21 Dec 2026). The parts sum
to the EV gap exactly (`cargo test --release -p solver --test reasons`). After
each of the two actions the hand plays its BEST REPLY to the other player's
solved strategy, worked out once against the whole range and held fixed
(`ReplyPolicy`, `best_reply_policy` / `traverse_reply` in
`best_response.rs`), not its average strategy: a hand that never checks has
no solved play after a check (the average is weighted by the hand's own
reach), and valuing the check by it made every such bet look too good
(audit of 2026-12-04, `why-audit` in the project files). So the gap equals
the one `/api/node` shows only for hands that take both actions. Of cards that
are alike by suit one is solved, and WHY on any of them is worked out there
(`canonical_path_with_perm`): a lock sits only there, and on its twin the best
reply would go past it. `perm` and `inv_perm` of the `ReasonsPlan` turn the
hands, so the caller's `groups`, the hand it asks about and all it gets back
are in the suits of the card on the screen
(`canonical_reasons_plan_respects_locks_on_non_canonical_turn`). The best
reply is right only where the other player's side of the line is solved: an
action the range takes under 5% of the time (`PLAYED`; `ReasonsPlan::unsolved`)
is a line nobody was trained on, and reasons read off it ARE WRONG, not just
rough: the unsolved line plays badly against some hands, and that shows up
as a reason to bet (KK on As9h5s read "draw +1.8" against aces, where the
solved check says it pays them; 2026-12-05). So the server never splits on
such a line as it stands. `why.rs` makes a PRIVATE COPY of the session's
solver (`Solver::fork`), holds the play on the way to the decision as solved
and makes every hand take the hardly played action half the time
(`play_sometimes`, which also starts that line anew with `forget_below`),
solves the copy on (`line_copy`, `report_solve_watch`, GPU when there is
one), splits on the copy and shows the answer with the session's own
frequencies and shares (`ReasonsView::show_as`, `aside: true`). The
session's solver, strategy and locks are never touched, and nothing of this
is a control on the page: the user asked for exactly that (2026-12-05, after
a visible "SOLVE THE CHECK" button and its 10% lock confused him). Do not
bring a lock, a button or a "rough" mark back. One copy is kept per session
for the other bet sizes at the decision (`WhyState::aside`); it goes when a
solve starts or the spot is replaced. A decision BEHIND a hardly taken step
(`Solver::rare_step`) is refused with a plain sentence, and a bet the range
hardly makes is not explained unless its size is picked on the tiles
(`whyQuiet` in `browse.js`). Reports do the same per flop for a range bet
(`board_why`; the summary's `aside`), and their page leaves out only flops
whose bet is hardly made, or old reports' range-bet flops (`poolWhy`'s
`left`). Do not "fix" an unsolved line with the best reply: it feeds on the
other player's leftover play and reports about zero. `target` defaults to the bet or raise used most, `base` to
the check or call. It is refused (409) while a solve runs. The work is done
in short turns so Browse keeps answering; `GET /api/why/progress` is `{running,
done, total, line, line_rounds}` (`line`: the private copy is being solved
first); only the newest request is worked on, one in flight ends with a
409 if the iteration, the locks or the loaded spot change, and the last eight
answers are kept. Three players have a split of their own
([below](#three-players)). HOW IT IS WORKED OUT (2026-12-17, the
user asked for speed; faster again on 2026-12-30, pull request 599 by
Atatapupu): not one EV traversal per piece for all the player's
hands (`traverse_reply`, the plain way: hundreds of walks of the whole tree
on a flop, minutes), but the tree walked the other way round, the PLAYER'S
hands together against every opponent hand at once. A hand with a
written-down best reply takes one action at each of its decisions, so it is
only carried down that line, and the other player's strategy at a node is
read once for all the hands carried there. `traverse_ends_against` in
`best_response.rs` is that walk written plainly, and only the tests use it.
`reasons_walk` in `reasons.rs` gives the same numbers to the last bit in two
passes: one reads a window of the tree and writes down where the pots end
(`Script`), then every hand adds up its ends in loops the processor does
several hands at a time. A wide single-raised flop (360 hands against 472):
179 s the plain way, 4.1 s with the plain walk turned round, 1.6 s now, on 4
cloud threads; 2.2 s to 0.9 s on the owner's PC. `reasons_step` takes a range
of the player's hands, `ReasonsPlan::turn` says how many to give it at a
time; every step reads the tree once. What all walks of a plan share is kept
with it (`Ready`), so ask for several hands with ONE plan. The rows are
summed in f64 on purpose: a row adds thousands of wins and losses that mostly
cancel, and in f32 it drifted in the fourth digit. Keep the order of the
sums too: a gain that is only rounding goes to a part by its sign.
`tests/reasons.rs` keeps the plain way (`split_piece_by_piece`) and
`tests/reasons_perf.rs` holds `reasons_walk` against `traverse_ends_against`,
bit for bit; run both when touching either.
What is still slow is a RANGE BET: the private copy has to be solved first
(next sentences), and that is a solve, not a split. The page's words, hand-type lines
and colours are in `web/js/why.js` (`node tools/test_why.mjs`); the bars draw
the gains in `GAINS`' order because red beside orange is hard to tell apart
for colour-blind readers. The words the user asked for (2026-12-05): the part
`denial` reads "Equity denial"; `draw` reads "Draw" for a hand that is drawing
and "Improves" for any other (ace high that can pair up; the user, 2026-12-18:
"is this draw WHY considering draws to two-pair or what?"; `partLabel`),
`later` "Bluffs later" (either is "Wins later" when it is as much the one as
the other), `block` "Loses less" ("called by" or "raised by ..., and loses less
than after a check"; a top pair that bet the river and folded to a raise once
read "folds out straights", the user, 2026-12-21: "I don't believe for a
second"), `split` "Takes the chop". `denial` is "Stops bluffs" on the river,
where no card comes, and a raise against a fold has all its folds in one line,
"Wins the pot" (`withPot`): a fold denies nothing there. A kind of hand that is
on lines of both sides gets its side said ("weaker flush draws", "better flush
draws"), as the hand's own kind always does. A split shows five lines, six when
the next weighs about as much, and the others as "The rest", so the lines add
up to the total (`popRows`). Numbers from a server or a
check of before 1.68 keep all three gains
under `draw`: they read "Draw / block ... still does better than after a
check" (`told`). Every hand that bets gets a KIND OF BET on top of the money
split (`betType`, `typeLabel`: value bet, equity denial, bluff, semi-bluff, block
bet, which only a small bet against a check can be); a range that hardly ever checks gets one "Range bet" line on top of the
WHY tab (`rangeBet`), since a range bet describes the range and not a hand;
and a hand that mixes is told that balance sets how often it bets
(`popFoot`). In a solved strategy no hand bets at a loss "for balance", so
balance is never a part of the split. The reason word in a cell sits bottom
left (`.matrix.why`), which `cell_text.js` reads from the style sheet
(`remeasureGridText`). In a window of up to 1,500 px it has a short form
("denial", "semi", "stops") or is left out where the cell has no room
(`cellWord`): half a word says less than the colour. The reply is per combo and the page shows it per combo
too (the user's wish, 2026-12-04): the hover popup has the hand's combos
together (`cellStory`, weighted by how often each bets), their total "bet −
check" (`netOf`), and one line per combo (`comboStories`: bets, gains, costs,
net); in the WHY view the HANDS tab shows each combo's own rows and words
(`whyCombosHtml`). The popup's top rows are the combos TOGETHER, so a row
that is true of half the combos or fewer says which (the user's wish,
2026-12-07, after Q8s on a spade flop read "Value: called by top pair" when
only Q♠8♠ bets for value): `partCombos` gives the combos a part comes from,
`comboSubset` / `subsetWords` name them the shortest way ("Q♠8♠", "with a
♠", "3 of 12 combos"), and the row starts "Only Q♠8♠:". The heading does the
same for the kind of bet (`comboKinds`): "Bluff (Q♠8♠: value bet)". A reason
most combos share is left untagged, to keep the popup short.

## The chart in the hand popup

Which of the other player's hands a line is about (the owner's pick of
2026-12-30, after a user asked for the tips of My Hands' WHY lines in Browse;
`web/js/why_against.js`, `why_against` in `crates/server/src/why.rs`, server
level 83).

- Browse's popup follows the pointer over the grid and goes when the pointer
  leaves the hand, so nothing in it can be pointed at: a tip per line, as in
  My Hands (`whoTip`, [my-hands-replay.md](my-hands-replay.md)), cannot work
  there. The popup has ONE chart for all its lines instead: the other player's
  range (a grey block per hand, taller with more of it in the range) and on
  each block every line's share of the hand, side by side in the line's
  colour, with a key beside it (the line, how much of the range it is). What
  is in no line stays grey: "Little or nothing", 'The rest' too.
- Colours: a gain has its own (`WHY_COLORS`). The costs are four blues from
  dark to pale (`WHO_COSTS` in `why.js`: pays, lost, bloat, raised), a clear
  step of lightness between any two. Do not use the one blue of the My Hands
  tip (`WHO_COST`) here: beside the lilac of "Bluffs later" a reader who sees
  little red cannot tell it apart. A cell's letters are light; the two palest
  blues carry them once more in dark, cut to the blue's own width and height
  (`cellHtml`, `s.p` in `app.css`), so they read wherever a pale blue ends
  under them. A colour for the letters of the whole cell, or a blend mode,
  left some of them unreadable.
- Where it stands: under the lines, the key beside the chart. A window too
  short for that gets the chart beside the lines (class `side`, the popup
  720 px wide), and where the grid's panel is too narrow for that as well,
  the popup without a chart (class `bare`), both set in `showHandPop` after
  the popup is placed. A phone has no chart: it would fill the screen.
  Checked with scroll bars on at 1920x950, 1536x864, 1366x768, 1280x720,
  1024x768 and 900x700: no popup is cut off.
- `POST /api/why/against {path, base?, target?, hands: [[c1, c2], ...],
  groups}` answers `{hands: [{opp, from} | null, ...]}`: the lists My Hands
  keeps with a checked hand (`opp_of`, `from_of` in `hands.rs`), for up to 16
  hands, one walk of the tree each (`Solver::reasons_one`), with the other
  Browse requests let in between. `groups` MUST be the labels sent to
  `/api/why`: a part is made of whole kinds of hand, so other labels give
  other parts, and the chart would not match the lines above it. It reads the
  private copy where `/api/why` did (a range bet), and answers 409 when that
  copy is gone or a solve runs. It never replaces a `/api/why` in flight.
- The page asks for the combos of the hand the pointer rests on (120 ms,
  `AGAINST_WAIT`), keeps the answers with the split (`why.against`, gone with
  it) and weighs the combos as the popup's lines do (`weighing`). Until the
  answer is in, the block stands there empty with a line of words, as big as
  it will be, so the popup does not jump. On the cloud's 4 threads a hand's
  six combos take about half a second on a flop of 540,000 nodes.
- Not there: three players (their split has no such lines), a server below
  level 83 (the popup is as it was), a phone, the HANDS and WHY tabs.
- Tests: `node tools/test_why_against.mjs`, `cargo test --release -p server
  --bin gto-server why::tests::the_hands`.

## Three players

The same question, what a bet earns a hand more than a check, but split by what
the two others do after it (server level 72,
`crates/solver/src/multiway/reasons.rs`, `crates/server/src/why_three.rs`,
`web/js/why_three.js`). Never say value, bluff or denial here: when one player
folds and the other calls, both earned the bet its money together (44 to 78% of
what the bet moved in three spots), and no rule can share that out.

- The split: after the bet the replies are followed until the action is back at
  the bettor, the round is over or the hand ends. The lines that leave the same
  players in are one group: both fold, one stays (a group for each of the two),
  both stay; with one opponent already out, folds and stays. A stay is a call or
  a raise, and `raised` says how much of a group has a raise in it. A group
  earns what the bet makes there less what the check makes against the same
  holdings. The groups of every hand add up to its EV gap exactly.
- After either action the hand plays its best reply, for the reasons given
  above, picked against the whole ranges and kept for every group. A locked
  decision of the bettor's plays its lock. As with two players all of it is
  worked out on the card that stands for its suit twins, where the locks sit.
- `POST /api/mw/why {path, base?, target?, groups}`: `groups` has a list per
  player, a label for each hand in the order of `/api/mw/node` (the bettor's may
  be empty). The reply has `groups` (`folds`, `stays`) and per hand and group
  `often`, `raised`, `gain`, `ev` and `base_ev` on the scale of `/node`
  (`query::display_ev`: with prizes or a side game they count from what a fold
  makes against the group's own holdings, so that line is walked too),
  `ahead`, `ties` and `folds_better` on the board as it lies, and `kinds`
  (player, label, share; under 1% left out). It works in turns, the newest
  question wins, as with two players, and the last 32 answers are kept;
  `GET /api/mw/why/progress` is `{running, done, total}`. `base` may be a fold;
  Browse asks for bets and raises only.
- ONE HAND: My Hands and Practice (server level `THREE_WHY_LEVEL`) compare the
  user's own action with every other choice that has solved play behind it, for
  their two cards ([my-hands-replay.md](my-hands-replay.md#why),
  [practice.md](practice.md#three-players)). Both get a split in the reply's
  shape with one hand in it (`of_hand` in `why_three.rs`), so the page reads all
  three with `readSplit` and draws them with `waysHtml`.
  `MwReasonsPlan::for_hand` splits for one hand alone: the best play is still
  picked against the whole ranges, only the groups walk less.
- A fold is what a call or a raise is compared with there. A raise against a
  fold says how often the others give up. A call against a fold says what the
  player behind it does, which ODDS does not have. When nobody acts behind the
  call there is one group and nothing to split: the row says how often the hand
  is ahead and what the others have, the last line says why there is one row,
  and the price is in ODDS.
- Refused, in words: a bet or a check the range takes under 5% of the time, or a
  step like that on the way there; locks that changed after the solve; a running
  solve; the first street of a very big tree, where Browse has no EVs either
  (`quick` in the plan, from `ev_budget`: over 1.2 billion entries; My Hands does
  not ask, its solve took far longer). Prizes, side games and locks are
  played as with two players. There is no private copy of a three-player solve,
  so a rare size picked on its tile is refused too (`unsolvedNote`). The words
  do not send anybody to NODE LOCKING for it: the owner ruled that out for two
  players (2026-12-05, above). `MwSolver::play_sometimes` is there for a private
  copy, still to be built. Keep a
  refusal under 180 characters: the page cuts longer ones off (`MAX_DETAIL` in
  `api.js`).
- The words: "Both fold", "Heads-up with BB", "Three-way"; with one opponent
  left "BB folds", "BB stays". A row says how often it goes that way, what the
  bet and the check make then and what that adds, and below it whether the hand
  is ahead of who stays or a better hand folds, and what the others have. The
  bars go by every hand's own gains, the amounts are averages over the combos.
  No kind of bet is named.
- Speed, on 3 threads of a busy M1 Max: 33, 9 and 3 s for the first, second and
  third decision of a flop of 241 million entries, under a second for a turn of
  10 million. (Measured before a pass over the tree got faster in 1.73.5.) The
  best reply is picked in one walk; the groups then only walk the lines it
  picked (`BestReply`), which halved the time.
- Four players have no WHY: the view and the tab are hidden for them
  (`np === 4` in `browse.js`).
- Tests: `cargo test --release -p solver --lib multiway::reasons_tests`,
  `cargo test --release -p server --test three_player_why`,
  `node tools/test_why_three.mjs`.

## The key of the colours

Every WHY view shows the key of its colours the same way (`keyHtml` in
`why.js`, `.why-keys` in `app.css`): Browse under the hand grid
(`renderWhyLegend`), a flop report's WHY view (`reports.js`) and the "kind of
bet" grids of a turn or river report (`street_report_view.js`). It is a small
table: a line per colour, with the colour, its name and what it means each in a
column (a subgrid, so every half is as wide as its longest name). In 640 px or
more it stands in two halves side by side and reads down the first, then down
the second (`keyPlaces`); narrower, and on a phone, it is one column. The box
around it (`.why-keybox`) is what the width is measured on. The meanings are in
the body font, as the words in the cells are: in the number font two halves did
not fit beside a laptop's grid. A meaning too long for its half goes on under
its own first word. A new place that shows the WHY colours calls `keyHtml`, and
does not write the lines out itself. Run `node tools/test_why.mjs`.
