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
leaks need no server work and no newer server. The solver part is
`solver/src/deal.rs` (deals two hands that can be held together by their
weights, plays the other seat and the board to the user's next decision) and
`preflop/deal.rs`. Rules that matter: both only follow actions the range
takes at least `PLAYED` (5%); a user's answer under that is `off` in
`graded` (no price, a small miss, the hand ends) unless it ends the betting
(`ends`), is in the mix of those cards, or is what the check solved on
aside. In an open solve of two players a decision the user locked is not dealt:
its play is the user's own, not an answer to learn. The same goes for a seat
that plays a player model; the user plays the other one, and a locked decision
later in the hand is played as locked (`settled`, `plays_a_model`). The solve is
only read, and a hand carries the name of the solve it
was dealt from: `/act` and `/why` refuse it once another spot is open, a round
takes no hand of another solve (`dealSolve`), and SHOW IN BROWSE opens one only
while its spot is open (`sameSpot`): its line means something else in another
(`node tools/test_page_solves.mjs`). `/act`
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
