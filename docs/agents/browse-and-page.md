# Browse and the page as a whole

The Compare tab, the best size box, hover tips, text on the hand grids, screen sizes and the tab the page opens on. WHY has [its own page](why.md). Part of the notes for agents; the rules for every change are in [AGENTS.md](../../AGENTS.md).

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

## Copy range

"copy range" above the grids of Browse and the Preflop Lab
(`web/js/range_copy.js`, `node tools/test_range_copy.mjs`) puts a range on the
clipboard as Setup's range box writes it: every hand that gets here, its part
that takes one action, or that action's strategy: how often a hand takes it once
it is here (issue 413; `copyRanges` in `browse.js` and `preflop_lab.js` say what
is offered). A hand that does not get here has no strategy to copy. In EXPLOIT it copies
the best reply, as the grid shows it. An open menu follows the grid (what
`initRangeCopy` returns is called on every paint). `navigator.clipboard` is only there on https and on the
computer itself, so a phone that opens GTOpen over the network copies the old
way (`execCommand`). Page only.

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
