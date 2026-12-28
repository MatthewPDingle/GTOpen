# Browse and the page as a whole

The Compare and Runouts tabs, copying a range, undo in Setup's range grid, the keys that walk a line, the best size box, hover tips, text on the hand grids, screen sizes and the tab the page opens on. WHY has [its own page](why.md). Part of the notes for agents; the rules for every change are in [AGENTS.md](../../AGENTS.md).

## Compare tab

Browse's COMPARE tab (`web/js/range_compare.js`, `renderComparePanel` in
`browse.js`, `node tools/test_range_compare.mjs`): the ranges side by side at
the node on screen, in the panel under the actions. Four rows (combos, EV,
equity, EQR) come from `rangeStats`, which the cards beside the equity graph
use too, so the two cannot disagree; seven rows are the equity buckets of
`EQA_LABELS` (`eqaKey` in `classify.js`, the FILTERS tab's rule), the share of
each range by reach. Two players face each other across the row's name with
bars growing out from the middle. With three or four, each player gets a
column. A folded player's column is empty. A bucket row is a filter row (`.cmp-row[data-key]`:
point to preview, click to keep), and the numbers stay the whole ranges'
whatever filters are on. For [payouts or side games](postflop.md#browse-ev-with-payouts-or-a-side-game),
`web/js/postflop_ev.js` reads the built spot, even if SETUP has changed.
Pass `null` for the pot to keep EV and equity without a pot-share bar or EQR.

## Runouts tab

Browse's RUNOUTS tab (`web/js/hand_runouts.js`; POST `/api/hand_runouts`,
worked out in `crates/solver/src/hand_runouts.rs`): one combo on every turn
(rows) and river (columns) that can still come, or on every river once the turn
is out. The same cells show the hand's most common line there or the chips it
puts in. The tab is there for a pinned hand of a two-player spot until the
river is out, on a server of level 59 (`runoutsShow` in `browse.js`), and asks
for nothing until it is opened. A press on a combo's tile in HANDS opens it too.

- The line goes action by action: what the hand does most often, then the other
  player's most common answer, with the range that player can have on that
  runout. It is NOT the most common of all complete lines. On the bench flop,
  at the second player's bet after a check, that is "bet, fold" on every runout
  for four of the five hands tried: a map of one colour. So a fold of the other
  player does not count while a card is still to come either: the line goes on
  with the most common way to stay in (the fold is taken when there is none),
  and the key says so above the lines. The hand's own fold ends the line.
  `line_prob` is the exact chance of that one line, so it can be small.
- `put_in` is Browse's `put` at the end of the hand, averaged over everything
  that can happen on that runout, folds included. A last bet nobody calls
  counts, as in "in" above the grid. The page paints `added_put_in`, the part
  that comes after the spot.
- The lines are written once, in `legend`; the cells hold their places there
  (about 70 KB for 47 x 47). `steps` is a line as a path, null for a card. A
  click follows it to the last thing the hand decides after its last card.
- Suit twins are filled in first (`ensure_symmetric`), locks are followed and a
  decision nobody has solved is played evenly, as everywhere in Browse.
- A line has the colour of what the hand does last, the next line that ends so
  the next shade (`SHADES`), and the lines past eight share a hatched grey. A
  call is yellow: Browse has one green for check and call, which never meet at
  one decision but do here. Check new shades for readers who mix up red and
  green.
- While another map is on its way the old one stays, faded and out of reach:
  without it the page got shorter for a moment and jumped. A finger's first tap
  tells, on a card in the panel (the page's tips go by the window, and on a
  phone Browse is wider than that), the second one goes.
- Tests: `cargo test --release -p solver --lib hand_runouts`, `cargo test
  --release -p server hand_runouts`, `node tools/test_hand_runouts.mjs`. The
  ignored test `speed` in `hand_runouts.rs` measures a map on the bench flop.
  Most of the time goes into river decisions (`take`): keep that loop one the
  compiler does eight hands at a time, and its buffers the row's own (`Spare`
  says why).

## Copy range

"copy range" above the grids of Browse and the Preflop Lab
(`web/js/range_copy.js`, `node tools/test_range_copy.mjs`) puts a range on the
clipboard as Setup's range box writes it: every hand that gets here, its part
that takes one action, or that action's strategy: how often a hand takes it once
it is here (issue 413; `copyRanges` in `browse.js` and `preflop_lab.js` say what
is offered). A hand that does not get here has no strategy to copy. In EXPLOIT
it copies the best reply, as the grid shows it. An open menu follows the grid
(what `initRangeCopy` returns is called on every paint). `navigator.clipboard`
is only there on https and on the computer itself, so a phone that opens GTOpen
over the network copies the old way (`execCommand`). Page only.

## Undo in Setup's range grid

`web/js/range_editor.js` (`node tools/test_range_editor.mjs`). Each range tab
has a hundred steps of its own, kept in the page only, and the tabs of two,
three and four players are different ones. Undo works on the range on show and
not on the others: they may have changed since, and nobody would see it.

- A new way to change a range calls `put(slot, weights, { what })` with a new
  array, because the old array is the step. `what` is the name undo gives it.
- A spot that is opened also passes `from`, its name in words (`putRanges` in
  `app.js`, `node tools/test_open_in_browse.mjs`). Undo can take its range back,
  because a painted range may exist nowhere else, and a line under the grid says
  that the range is older than the rest of Setup. A tree that is built with it
  takes the line away (`settle`, called by `buildTree`).
- Without `what` it is the range a tab starts with (a page load, the ranges of
  four players on first use), and no step leads behind it.
- The keys count only while the grid is on the page and no box is typed in.
  Browse and the Preflop Lab have the same keys for their locks.

## The keys that walk a line

`web/js/line_keys.js` (`node tools/test_line_keys.mjs`, for the Lab
`node tools/test_preflop_locks.mjs`): one set of keys for every line of play.
`actionKeys` gives them to the actions of a decision, the same ones as
`buttonsOf` in `practice_deck.js`, and `walkByKeys` listens, in Browse
(`pressKey`) and in the Preflop Lab (`walkKey`). Page only.

- A new key on any page goes through `pressed`, not `e.key`: with Korean or
  Russian letters on, the key marked F does not give an "f". Only the first
  digit of an amount is `e.key`, as it is written: the box takes the rest.
- No key does two things. All are off while a box is typed in or a window or
  menu is open. Only Backspace steps back under an open menu as well: "copy
  range" follows the line. ← and → belong to a hand grid while it shows its
  ring (class `keys`: after Tab, ↑, ↓, Space or Enter on it). A click on a
  hand puts the focus there too, but then they go along the line.
- A key pressed while a decision is read means the one after it, so it waits
  until that is on screen (`busy`, `ready`). ← → and Backspace go at once: the
  line is known. Another spot or a failed read drops what waits (`forget`).
  Held down, a letter or number counts once, the others go on no faster than
  the answers come.
- Another card (`dealCard`, for + and − and for a click in the deck) keeps
  what the line has after it, because every card has the same actions behind
  it, and with `refresh({ same: true })` whose hands are shown and the chosen
  action. A river that is the new turn card has to be picked again. Cards on
  the board and the dead cards of four players are passed over: the server
  refuses them, and after a refused step Browse is back at the first decision
  without its line. A suit twin is a card like any other.
- While the next decision is read, `path` is that one's already and `viewPath`
  is still the one on screen. What a button beside the grid does goes by
  `viewPath`, or a second click takes the wrong step.

## Hover tips on the hand grids

Hover tips on the hand grids (the Browse combo popup `#hand-pop` and the
Preflop Lab cell tip) are placed by `web/js/tip_place.js`
(`node tools/test_tip_place.mjs`): inside the grid's own panel, so never over
the panel beside it; never on the hovered hand; on a side that covers no hand
of the range when there is one (`.cell.empty` is free space), else on the
usual side (Browse right, Lab below) unless another covers two hands less.

## Text on the hand grids

Text on the hand grids (`.cell .tag` the name, `.cell .sub` the number) is
plain black or plain white, no outline and no shadow (the user's choice,
2026-11-29): `web/js/cell_text.js` (`node tools/test_cell_text.mjs`) picks the
one that reads better on what the cell shows behind that piece of text, and
splits the letters only where no single colour reads (half on a bright bar,
half on the dark cell). It reads the `.bars` / `.fill` inline styles the grid
code wrote, so a grid only calls `paintGridText(grid)` after painting (or
`paintCellText(cell)`); a new way of filling a cell must stay readable from
those inline sizes and colours. The EV / EQ combo tiles use `textOn(colour)`.

## Tablets and unfolded phones

Tablets and unfolded foldable phones get the desktop page, not the
narrow-window one (the user's wish, 2026-12-01): `web/js/viewport.js`
(`node tools/test_viewport.mjs`), a plain script in `<head>`, sets the
viewport tag to `width=1640` when the screen's short side is 600 CSS pixels
or more and the screen is narrower than that, so the browser lays the desktop
page out and shrinks it to fit. 1640 sits above the widest narrow-window rule
in `app.css` (1600px); a wider rule needs that number raised, and the test
says so. Normal phones keep `width=device-width`; desktop browsers ignore the
tag. When the screen changes under an open page (the phone is unfolded), the
tag names the fitting scale once so the browser zooms out to the whole page.

## The page opens on the Preflop Lab

The page opens on the Preflop Lab (the user's wish, 2026-12-03), whatever the
server holds: `web/js/start_tab.js` (`node tools/test_start_tab.mjs`). Only a
refresh of the page keeps the tab it was on (kept in `sessionStorage`, read
with the navigation type `reload`), and a `/#line=...` link opens Browse.
Do not send a fresh open to another tab because a solve is finished.

## Browse while a solve runs

Browse opens by itself once per solve, when the solve is within 1.5% of the
pot (`OPEN_AT`; at the solve's own target when that is coarser), and the solve
goes on underneath. The rules are in `web/js/live_solve.js`
(`node tools/test_live_solve.mjs`), `app.js` and `browse.js` only act on them.

- Only from the Setup/Solve Postflop tab and only for a solve started there on
  this page (`browseOpener`). On another tab when it gets close, or in Browse
  already: never for that solve. Typing, a changed setup, or a click, key or
  scroll in the last five seconds: it waits, and gives up when the solve ends.
- `shown_pct` in the status of two and three players is the accuracy of the
  strategies Browse READS: on the card that is the last check before the last
  copy (`CopyPace`), so it can lag `exploit_pct`. It is null until a new solve
  has something to show, and again once a lock or the trust level changes.
  SOLVE once more starts with the figure of the answer it goes on from.
  `exploit_pct` keeps the last solve's figure until the first check, so do not
  go by it. For the opening one copy may come somewhat sooner
  (`CopyPace::due_to_read` in [solving.md](solving.md)).
- Four players have no `shown_pct`, nor has a server before level 53. The page
  is then as it was: nothing opens, nothing is read again meanwhile, and the end
  of a solve is read with the grid dimmed. The line over the grid only says that
  the numbers are from an earlier round.
- REBUILD & SOLVE is in the top bar, so Browse can be open when another tree is
  built. What is drawn of the solve before then goes out of sight (`unread`, set
  by `reset()`), and the first decision of the new tree is read once the solve
  has started (`buildTree({ solving: true })`): one that starts during a read
  waits for it, which can take as long as a round. The same for a save that is
  opened. Test: `node tools/test_browse_reset.mjs`.
- The line over the grid (`liveNote`) names the accuracy of the numbers ON
  SCREEN: `shown_pct` of the last status before they were read
  (`live.shown`). Where the solve is by now stands beside it when that is far
  ahead. After a lock change the line about the locks stands there instead,
  except in EXPLOIT, which needs no solve.
- `Browser.reread()` reads the decision on screen again after each new accuracy
  check, at most a twentieth of the time (a ninth while what is on screen is
  from the start or was four times as far off; on a graphics card, which plays
  on meanwhile, a third from twice as far off), and once when the solve ends.
  Never while a read is under way (`live.reading`): a node of a big flop takes
  seconds, and asked for again at every status the reads piled up. Each made
  the one before it worthless, so nothing new was shown until the end, and a
  flop of 50 seconds took 90 (1.74.0, M1 Max), because a read holds the solver.
  To look at it: a flop with wide ranges, Browse opened right after SOLVE.
- `refresh({ still: true })` keeps whose hands, the picked hand, filters, sort,
  typed lock numbers and scroll, and waits while a button is held, or a box is
  typed in or the keyboard is on a control in one of the parts that are drawn
  anew (`handsFull`; the trust slider is not in one). `_refreshGen` moves only
  when the new numbers are drawn: the lock box goes by it, and raised at the
  start it would make LOCK do nothing while a decision is read. A plain
  `refresh()` is for a new node.
- Locks, EXPLOIT and the trust level work while a two-player solve runs. What
  needs a finished one says so: WHY, the turn and river reports, Practice, SAVE
  and a lock with three or four players.
- A CPU solve holds the solver for a whole round and takes it again at once,
  so handlers of the two-player session lock through `browse_lock` and the
  solve gives way between rounds (`yield_to_browse`; three players and the
  Preflop Lab have the same). A new handler must use it too: with a plain lock
  a flop node was still not answered after five minutes. A lock can so arrive
  during the last accuracy check: `cpu_solve_loop` looks for one before it says
  `done`, else the answer would be the one without it.
- Looking changes nothing in the solve, to the last bit, with locks too:
  `browse_live_tests.rs` and `live_tests` in `multiway_api.rs`.

## The "find best size" box

Browse's "find best size" box (`initBrowseBestSize` in `web/js/best_size.js`)
shows a thin progress bar while its one-board sweep runs. `/api/reports/status`
only says which solve is running (`step`: "size 50% (3/5)", then "refine 62%
(1/3)") and its `seconds` moves only when a solve starts, so the page works the
bar and the minutes out itself (`sweepProgress`,
`node tools/test_best_size_progress.mjs`): finished solves out of sizes +
`refine`, plus the clock inside the running solve. No refinement runs when the
best size is at an edge, so the result can show with the bar near 60%. The box
and the sweep's Reports view name the players by seat (BB, BTN) when the
sweep's saved `spot.positions` has them, else OOP / IP; the saved name ends in
the bettor's name ("Find best size JsTh6d BB").

## Files of the page, site data and messages

- A browser that is set to keep no site data refuses `localStorage` itself.
  `web/js/site_data.js`, a plain script in `<head>`, then puts a stand-in there
  that lasts until a refresh. `node tools/test_storage_off.mjs` fails when the
  page uses a method the stand-in does not have. Writing can still fail in any
  browser, when the storage is full (`node tools/test_storage_full.mjs`).
- The files of the page go out with a mark (an ETag) and without their date
  (`crates/server/src/page_files.rs`). By date a browser was told "you have it"
  for every file that is not newer, also for those of another GTOpen on the same
  address, an older one in a folder of its own, and the page was a mix of both.
- An error of the server is shown whole, so it can end with what to do
  (`summarize` in `web/js/api.js`: 500 characters, and 180 of an HTML page that
  something in between sent). A message stays for as long as it takes to read
  (`toast`). Test: `node tools/test_error_text.mjs`.
