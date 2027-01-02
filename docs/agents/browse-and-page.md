# Browse and the page as a whole

The Compare and Runouts tabs, copying a range, undo in Setup's range grid, the keys that walk a line, the best size and other bet sizes boxes, tips for a mouse and a finger, text on the hand grids, screen sizes, the tab the page opens on and what stands where there is nothing to show yet. WHY has [its own page](why.md). Part of the notes for agents; the rules for every change are in [AGENTS.md](../../AGENTS.md).

## Solve further

On server level 66 or newer, heads-up action and deal nodes below the root
have a **Solve further** row under the actions or card picker: one SOLVE
button, STOP while it runs, UNDO after it. There is nothing to set (the app
has no technical settings): the server aims at 0.05% of the pot at that node
within 500 extra rounds and chooses the engine. A shared suit decision changes
together with its twins. The row says how far off the line was and is. The
header's whole-spot accuracy goes blank until the whole spot is solved again.

On level 75 or newer the row also says how far off the play on screen is
before anything is pressed: after 0.7 s of rest at a point the page asks
`/api/subgame/look` (`rest()`), and a step away hangs up, which ends the work.
Answers are kept per path and `state` of the solve, so going back costs
nothing. It says *rough* over 0.5% of the pot there and *fine* up to 0.3%.
The warning triangle (`.sg-hands`) stands where the way here has a step taken
under 1% of the time: the hands are leftovers, which SOLVE cannot repair.
A rare line is solved from nothing and is worse than before at first, so the
row shows "…" until its figure is better than the old one.

`web/js/subgame.js` keeps the job independent of the Browse cursor. STOP
and UNDO still belong to that line after navigation. STOP discards
the private result. On application and undo, refresh whichever node the
user is viewing and restart the main status poll to retire older replies.
Reset the row on a session change. A line solved further after a lock change
is no longer an OLD SOLVE (`covers`), the rest of the spot still is. After a
page refresh that holds for the last such line, the one the server knows.
The row is not there until the spot was solved once, nor while the page shows
[other bet sizes](#the-other-bet-sizes-box): starting it drops those.
See [the API notes](postflop.md#solve-further-from-a-node).
Run `node tools/test_subgame.mjs`, `node tools/test_browse_locks.mjs`,
`node tools/test_open_in_browse.mjs` and `node tools/test_version.mjs`.
Check both the deal and action views at 360px and on desktop.

## The OLD SOLVE note

It says that the numbers are from before the last lock change. With two players
it goes by `locks_moved` of `/api/locks/history` (`setLockHistory`), with more by
that of the status: the page's own count of edits knows nothing of a refresh, a
save or another window. A spot without a solve says NOT SOLVED instead
(`neverSolved`). So does one whose trust level was moved, which empties the
averages: the server then sets the status back to round 0.
Run `node tools/test_old_solve_note.mjs`.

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
is out. A cell has the colour of the hand's most common line there, its tip the
numbers. (The user's choice, 2026-12-29: a second view that painted the chips the
hand puts in was left out, because the tip has them.) The tab is there for a
pinned hand of a two-player spot until the river is out, on a server of level 65 (`runoutsShow` in `browse.js`), and asks
for nothing until it is opened. It is not there while other bet sizes are on
screen: the map is of the loaded solve. A press on a combo's tile in HANDS opens
it too; a finger has to press the hand's name, a tap on a coloured block gives
its numbers.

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
  counts, as in "in" above the grid. `added_put_in` is the part that comes after
  the spot.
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
  tells, on a card in the panel, the second one goes. After a tap a browser may
  put its mouse back where it was, so leaving the map counts for a mouse only.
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
  takes the line away only for its own tabs (`settle`, called by `buildTree`
  with the first slot and player count of the request that finished).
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
- L in Browse works only while it is down (`hold`): a quick look at the play
  from before the locks ([LOCKS ON / OFF](#locks-on--off)).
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
- A click on a TURN or RIVER box of the line opens the deck right under it
  (`toggleDeck`, the owner's choice, 2027-01-02), over the grid and scrolling with
  the page, and goes nowhere by itself. The deck in the panel at the deal is the
  same one (`fillDeck`). Under it stand what only the deal has: the TURN or RIVER
  REPORT and the way there. While it is open the keys are off and the numbers of
  a solve that goes on wait (`handsFull`); any drawing of the line closes it.
- While the next decision is read, `path` is that one's already and `viewPath`
  is still the one on screen. What a button beside the grid does goes by
  `viewPath`, or a second click takes the wrong step.

## Decisions kept and read ahead

Browse keeps the last 64 decisions it read and, when the clicks rest, reads up to
8 likely next ones ahead: the actions on screen, then the other actions of the
line (`readNode`, `schedulePrefetch` in `browse.js`,
`node tools/test_kept_decisions.mjs`). With three players an unread decision
shows how the hands play first and the EVs when they are worked out.

- A kept decision is only as good as the solve it is from. Whatever changes the
  numbers calls `clearNodeCache`: a lock, an applied or undone "solve further",
  another spot. `followSolve` does it when a solve runs or has ended, also one
  that ended while another tab was open. A reply that was asked for before it can
  come after it: `_keptEra` tells, and such a reply is neither kept nor waited for.
- Another window (a phone beside the PC) can lock and solve without this page
  hearing of it. So after a step to a kept decision the page asks once the clicks
  have stopped for 400 ms whether `solve` and `state` are still the same. Asking
  at every step made fast clicks wait behind each other.
- Nothing is kept or read ahead while a solve runs, and nothing read ahead with
  four players (one read can take minutes) or for other bet sizes.
- The EVs that come later are drawn when nobody is in the middle of something
  (`handsFull`).

## Hover tips on the hand grids

Hover tips on the hand grids (the Browse combo popup `#hand-pop` and the
Preflop Lab cell tip) are placed by `web/js/tip_place.js`
(`node tools/test_tip_place.mjs`): inside the grid's own panel, so never over
the panel beside it; never on the hovered hand; on a side that covers no hand
of the range when there is one (`.cell.empty` is free space), else on the
usual side (Browse right, Lab below) unless another covers two hands less. In a
narrow window a long one (WHY) may go on past the panel's end, and over the bars at the
top last.

## Tips and a finger

A finger cannot point, so a tap opens a tip (`web/js/tooltip.js`,
`node tools/test_tap_tips.mjs`): that of a `.info-dot` or a `data-tip-click`
control, and that of anything that is not a control itself, a number, a word or
the heading of a column. `TAP_DOES` lists what a tap is for already: buttons,
fields, rows that open, the boxes of the line over a grid, the range editors.
Those do their job and show no tip. The next touch or a scroll closes it, and a
tap on the tip itself goes no further. A browser sends the mouse's events too
after a tap; they are not taken for a hover.

- The Preflop Lab's chart: where a tap picks a hand for a lock (the cell then has
  `role="button"`) no tip opens: it would lie over the hands to pick next. The
  line under the chart gives the exact numbers of the hand picked last instead
  (`web/js/hand_line.js`). While a solve runs, and on the ready-made charts, a tap
  picks nothing and opens the tip.
- Browse: a tap on a hand picks it and opens its popup, and the same hand again
  closes it (`watchFinger` in `browse.js`). With the lock box open the taps only
  pick: the popup would lie over the hands that come next. A phone has no popup:
  the hand's numbers stand under the grid (see "The phone's page").
- A press on a hand draws its bars anew. A browser ends a tap whose element is
  gone, so `.cell .bars` takes no pointer events.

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

## The phone's page

`viewport.js` puts the class `phone` on `<html>` before the page is first drawn:
in a window up to 760 px wide, or up to 960 px wide and 500 px high (a phone
held sideways), and never on a tablet. `GTOpenViewport.onPhone(fn)` tells a
module now and whenever that changes, `html[data-tab]` names the open tab, and
`css/phone.css` has the rules. In any other window nothing of it shows or
changes anything (`.phone-only`, and every rule names `.phone`;
`node tools/test_phone_browse.mjs`).

- The bar (`js/phone_bar.js`) is one row on every tab: the open tab's name, which
  opens the list of the six with SHARE SOLVES, the version and the note to
  restart. In Browse the board and the pot take the rest of the row, and SOLVE,
  STOP, the state and the spot open from the dot at the right.
- Browse is one screen that does not scroll (the owner's pick from three
  layouts, 2027-01-02): the line, the grid edge to edge, the tapped hand, the
  actions. `js/phone_browse.js` fills the places that only a phone has after
  `browse.js` painted (`this.phone?.draw()`), and shows the rest of the desktop
  page, the same elements, as sheets behind the three dots. A new part of Browse
  needs a line in `TOOLS` there, or a phone never shows it.
- A sheet that changes the grid (`SPLIT`: filters, Why, Compare, locks) stands
  under the whole grid, the others lie over it. A tap on a hand picks it for a
  lock only while the lock sheet is open.
- A tap on an action goes on. Showing one action alone, which a tap on a tile
  does on the desktop page, is in Filters.
- At the deal the cards open from the line by themselves, once.
- Where the screen is too low for a square grid the grid gets lower, never the
  buttons: look at 320 x 568, 360 x 640, 390 x 664 and 844 x 330, with six
  actions, with four players and with the OLD SOLVE note.
- The other tabs have the bar only. Their rules for narrow windows are in
  `app.css`.

## Phones and small windows

A phone gets the page at its own width, and a laptop or half a big screen has
1,000 to 1,400 px. From 320 to 1,500 px nothing may stand outside the window, be
cut off or lie on other text: one row that does not wrap makes the whole page
wide, and on a phone small. Above 1,500 px these rules change nothing.

- Look at a new row, button or longer text at 320, 390, 768, 981, 1,100, 1,280
  and 1,440 px in every state it has, opened fresh and made narrow from a wide
  window. `pixel_grid.js` writes the width of a hand grid in pixels, and a grid
  column of `1fr` stays that wide when the window gets narrower:
  `minmax(0, 1fr)`.
- `node tools/test_widths.mjs` reads the rules of `app.css` that keep it so. It
  does not see the page.
- The right end of the top bar holds the most: the solve button (longest:
  REBUILD & SOLVE) or STOP, the state (longest: a My Hands check), SHARE SOLVES,
  the note to restart and the version. Up to 1,270 px it takes two short lines
  inside the bar's 46 px, up to 1,410 px while the note shows, up to 1,500 px with
  a check beside a solve button. Look at its height too: a third line cuts STOP
  off without making the page wider.
- The list of My Hands needs up to 960 px, so up to 1,260 px the sessions stand
  in a row above it.
- A cell of a hand grid is under 30 px on a phone, so its text has sizes of its
  own at 640 px and less. A word of WHY stands in a cell whole, in its short form
  or not at all (`cellWord` in `browse.js`), in every window up to 1,500 px.
- The tiles of a hand's combos stand two in a row on a phone and take the compact
  names of the actions (`tileAction`); so do three in a row in a panel under
  570 px. The popup's go from three to two in a row when their numbers would be
  cut (`fitTiles` in `tip_place.js`). A new column on a tile needs a look at a
  hand of 12 combos at 390 and 360 px: the last one, the EV, goes first.
- A menu under a button opens to the side that has room (`toRoom` in
  `range_copy.js`).

## The page opens on the Preflop Lab

The page opens on the Preflop Lab (the user's wish, 2026-12-03), whatever the
server holds: `web/js/start_tab.js` (`node tools/test_start_tab.mjs`). Only a
refresh of the page keeps the tab it was on (kept in `sessionStorage`, read
with the navigation type `reload`), and a `/#line=...` link opens Browse.
Do not send a fresh open to another tab because a solve is finished.

## While there is nothing to show

`node tools/test_first_look.mjs`. Both places stay empty until the server has
said what it holds, so that nothing flashes up while a page loads.

- Browse: `#browse-empty` says what to do and hides the rest of the tab
  (`#view-browse.no-solve`); `nothingOpen` in `app.js` is the rule. Opened
  before there is a tree, Browse reads once as soon as there is one
  (`browser.waiting`, the end of `pollStatus`), also when another window built
  it. A decision that cannot be read makes the page ask what the server holds
  (`recheck`), so a restarted GTOpen brings up the panel.
- Browse, a tree nobody has solved (`neverSolved` in `live_solve.js`): the line
  over the grid says that every action is played equally often. It names SOLVE
  only while SETUP holds that spot, because the button solves what SETUP holds.
- Preflop Lab: `noChart` in `preflop_status.js` has the words for the chart's
  place and `renderNoChart` puts them there. Where the line above already says
  what is wrong (GTOpen was restarted, another game is open), it says nothing.
- An empty size box says in grey what it means: "all-in" with All-in ticked and
  a raise still allowed there, else "no raise", "no 3-bet" or "no 4-bet"
  (`without` in `preflop_sizing.js`).

## Where Browse's numbers come from

With two players a decision, the list of next cards and the best answer to a
player are worked out by `Solver::values` (`crates/solver/src/values.rs`): both
players and every action in one walk, eight pots at a time. It has its own copy
of the solver's showdown and fold sums (`game.rs`), as the flop reports have
([reports.md](reports.md)), so a change to those goes into all three.
`cargo test --release -p solver --lib values::` compares it to the last bit
with the plain walks of `best_response.rs`.

## Browse while a solve runs

Browse opens by itself once per solve, when the solve is within 1.5% of the
pot (`OPEN_AT`; at the solve's own target when that is coarser), and the solve
goes on underneath. The rules are in `web/js/live_solve.js`
(`node tools/test_live_solve.mjs`), `app.js` and `browse.js` only act on them.

- Only from the Setup/Solve Postflop tab and only for a solve started there on
  this page (`browseOpener`). On another tab when it gets close, or in Browse
  already: never for that solve. Typing, a changed setup, an open window, or a
  click, key or scroll in the last five seconds: it waits, and gives up when
  the solve ends.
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

## LOCKS ON / OFF

After a lock and another solve, OFF shows each decision as it was before the
locks (`crates/solver/src/without_locks.rs`, `web/js/without_locks.js`).

- A solve with locks writes over the answer it goes on from. So when it starts
  (`keep_play`), and that answer is one without any lock or player model, its
  play is put aside. It stays the same however many locks follow. A solve
  without locks drops it: it is that play.
- It takes a quarter of the memory of a solve in full numbers and half of one in
  16 bits, never on the card. It is counted like all other memory
  (`kept_bytes`). Without room the solve starts anyway, and `without_locks` in
  the status says `no_room`; else `kept`, with the accuracy it had.
- A look swaps it into the solver, reads as always and swaps it back
  (`without_locks`), so everything that reads the averages works for it. What
  needs regrets does not: EXPLOIT, WHY, best size, solving further, Practice
  and the reports are about the solve and are greyed while the page shows OFF.
- Both plays of a decision come in one reply (`also_without_locks`), so the
  switch asks for nothing. Where one takes over two seconds to read
  (`QUICK`), the page gets it only once OFF is pressed.
- `browser.view` is the play on screen, `solved` and `before` are the two. With
  ON the action tiles and the EVs beside the equity graph show old → new
  (`compared`), but not while a lock waits for its solve.
- Nothing may move when it flips: no line of text over the grid, and the tiles
  keep their height. A lock edit, a new solve and other bet sizes go back to ON.
- Tests: `node tools/test_without_locks.mjs`, `cargo test --release -p solver
  --test without_locks`, `cargo test --release -p server without_locks`.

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

## The "other bet sizes" box

Under it, "Other bet sizes" (`web/js/resize.js`) solves on from the decision on
screen with other sizes for the player to act: one solve per word typed, a plus
puts sizes in one menu ("33+75"). Two players since server level 61, three
since level 76. See `solver/src/resize.rs`, `solver/src/multiway/resize.rs`
and `server/src/resize.rs` (`GET` / `POST /api/resize`, `/stop`, `/node`).

It is not "find best size", which solves the whole game once per size with the
report runner (`sweep.rs`), so both players get to every decision as they would
with that size. Here all ranges stay as they get there in the solve. That is
quick on a turn or river, works at any decision and shows the result in place,
but it compares sizes at this decision only. The tip on the box's "?" says so (the
owner wants such notes in a tip, not on the page) and must keep saying it: never
call the box's number the exploitability of the game.

- `Solver::branch_at` reads the decision out of the loaded solve and only
  reads. `Branch::spot` builds the tree from the middle of the street
  (`tree::Start`), with amounts counted from the whole tree's root, so stacks,
  rake, prizes, side games, the raise limit and the donk rule carry over and
  its EVs can be put next to those of `/api/node`. Only the first decision gets
  the typed sizes, exactly as typed (no added all-in). With the solve's own
  sizes it gives the solve's own answer (`tests/resize.rs`).
- `MwSolver::branch_at` replays how much each player has put in and faced.
  Short all-ins, the right to raise again and side pots carry over. A folded
  player's cards still count in the mass of compatible deals. The root
  board, history and hand weights in SHOW belong to the line being browsed.
- Manual locks keep each hand's exact frequencies, including on equivalent
  cards. Keep every hand with positive reach for a player with a lock here
  or below. A lock above the decision is in the arriving ranges. One on another
  line has no effect here. A lock at the decision requires the same actions.
  A lock below follows the action by amount. Every requested menu must keep
  that action, even if its slot changes. Reject the whole request up front
  if a lock would be lost. Locks moved since solving, unfinished "Least
  exploitable" locks, hardly played steps, impossible bets and too little
  memory still give a reason to the caller.
- With a player model on (two or three players), solve each menu with manual
  locks first. Then apply each model to that play, including the price and
  initiative on entry, and learn the response (heads-up, at the same trust
  setting). Manual locks take precedence. As in Browse, EV is against the
  read; at partial trust both the stopping check and the local gap are for
  the game with the trust setting. A hand that stops mixing stops moving with
  the model, so build the read in full precision on both devices when it fits.
  If RAM or `SOLVER_COMPRESS=1` calls for 16-bit storage, learn the baseline
  on the processor on both builds. The card can still solve the response to
  those locks.
- Accuracy is 0.15% of the pot at the decision. Two rows, or a row and the
  loaded solve, are level when their EVs are closer than the two gaps together.
  The loaded solve's gap is measured at the decision, not taken from its
  accuracy over the whole game: it can be far larger on a rare line.
- `solve` and `state` in `/api/node` and `/api/mw/node` name the open spot
  and how it stands (`resize::standing` and `multiway_api::standing`):
  a new spot, a solve that ended and every lock edit give a new one. The page
  uses numbers only while it is the same as in the view on screen, and the
  server lets go of its solves when it changes.
- While a solve runs the box says that it waits, as WHY does. A solve that
  starts drops what was compared and brings the page back to the solve.
- One request is worked on at a time, over all windows. One that is pressed for
  takes over: the other window keeps its rows and says why it ended. STOP ends
  only the window's own (`id`).
- On the turn and river an open box starts by itself after a short rest, when
  the first size is small enough (`BY_ITSELF`). That makes way for all else: it
  does not start beside a report, WHY, a My Hands check or another window's
  comparison, and waits while one runs. A pressed one runs beside WHY. Shared
  solves (`share.rs`) wait for both kinds. On the flop it always waits for the
  button.
- SHOW sets `browser.sizes`: `readNode` then reads `/api/resize/node`, with the
  same paths. What reads the loaded solve (locks, WHY, EXPLOIT, best size, DRILL
  HERE, the street report) is off until BACK TO THE SOLVE. A step to before the
  decision, a lock edit and a line opened from a report or Practice go back by
  themselves (`leaveSizes`). The server holds the solves of its newest request
  only; SHOW has another one solved again and the table stays.
- A GPU build tries the card for large flops and turns. Rivers, small trees,
  PCFR+ and `SOLVER_GPU=0` stay on the processor. Both devices use the same
  stopping plan. A failed card run can finish on the processor. STOP also
  leaves the queue for the card. The row's `gpu` is true when the card
  finished every pass.
- On a Mac its GPU solves these for two players (`Run::macs_gpu`), by the limits
  of every other solve there ([metal.md](../metal.md)). What the page starts by
  itself stays on the processor, as with a card.
- WITH A PLAYER MODEL the solve's own sizes are solved here first, the same way
  as the menus (`own_again`), and the rows are held against that. A model takes
  its play from the solve under it, and two close solves of one turn, or one in
  16 and one in 32 bits, gave EVs 3 to 20% of the pot apart for the same size.
- Tests: `cargo test --release -p solver --test resize` (some minutes),
  `cargo test --release -p server resize::`, `node tools/test_resize.mjs`.
  With the card free, run `cargo test --release --features gpu -p server
  --bin gto-server resize::solve::tests:: -- --ignored --test-threads=1
  --nocapture` for parity, cancellation and timings.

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

## The README's pictures

`node tools/readme_pictures.mjs` takes the pictures in `docs/screenshots` again,
or only those it is given by name (`browse why`). It needs Node 22 and Google
Chrome, and builds the server when there is none yet (`--server PATH` names
another one; one that is there already is taken as it is, so build it first after
a change of the server). It solves the spots itself, on a server of its own in a
temporary folder with an empty `saves/` (`tools/own_app.mjs`), and cleans up at
the end. Most of its time goes into `preflop` and the two reports.

Each picture is a small function in `PICTURES`: when a button or a heading it
looks for gets another name, change it there. Look at every new picture before
you commit it, and check README's text for it. The four of My Hands are not in
it: they need a hand history.
