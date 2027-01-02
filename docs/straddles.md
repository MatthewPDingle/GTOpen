# Straddles

The Preflop Lab covers the straddles card rooms commonly run. Pick one in the
**Straddle** list of the scenario form; the line under the list says who posts
what, who acts first and what a first raise must be, and opens to change any
of it.

| In the list | Who posts | Order before the flop |
| --- | --- | --- |
| UTG | the first seat, 2 bb or more | the next seat first, the straddler last |
| UTG + UTG1 (double) | the first two seats, the second double the first | the seat after the second straddle first; the first straddler must call, raise or fold; the second acts last |
| UTG + UTG1 + LJ (triple) | the first three seats, each double the one before | the same, one seat on |
| Button · SB acts first | the button | SB, BB, UTG and on round to the button (the Mississippi straddle) |
| Button · UTG acts first | the button | UTG and on to the cutoff, then SB, BB, then the button |
| another seat… | any seat that is not a blind | the seat after it first, or UTG first with the straddler after the blinds |

The seat names follow the table: at six players the double straddle reads
"UTG + HJ". With three players the first seat is the button, so the list has
one entry. Heads-up has no straddle.

Rules that hold for every type:

- Amounts stay in the original big blind. A straddle is at least 2 bb and a
  re-straddle at least double the straddle before it; there is no upper limit.
  **Amounts (bb)** under the line takes one number for each straddle.
- A straddle is a live post. The last straddler acts last before the flop and
  may check or raise when nobody raised. An earlier straddler in a double or
  triple faces the bigger straddle like any other seat.
- A first raise is at least double the last straddle (or all-in). The estimate
  line names an open size that is too small before you build.
- After the flop nothing changes: the blinds act first and every seat keeps
  its usual place. A button straddler is still last to act.
- In the results a straddling seat reads **UTG (str)**, **BTN (str)** and so
  on, and the action ribbon starts with each straddle.

**Button · UTG acts first.** Card rooms differ on the details. Here the button
is treated as sitting after the big blind for the whole preflop round: it is
passed over the first time, acts right after the big blind, and when there is
a raise the others answer in the same order (UTG, …, cutoff, SB, BB, button).
Rooms that return the button to its normal turn once somebody raises are not
modelled.

Not covered: sleeper straddles, and a straddle that is only live when the
action is folded to it.

What to keep in mind:

- The learned flop values know a pot by its type and size, and were trained
  on limped pots up to 14 bb, single-raised pots up to 30 bb and 3-bet pots
  up to 104 bb. One straddle, on any seat, stays inside that (at eight players
  and 200 bb: limped about 5 bb, single-raised 10 to 22 bb, 3-bet 30 to 60 bb).
  A double straddle goes past it in single-raised pots with callers (21 to
  44 bb). A triple straddle is outside it in limped (about 20 bb) and
  single-raised pots (43 to 88 bb): read those results as rough. None of the
  new types has been scored against exact flop solves yet.
- The pre-solved charts exist for the 2 bb UTG straddle at eight players only.
  The other types are solved by GTOpen.
- Player models were measured in games without a straddle, so with any
  straddle their ranges and sizes are estimates (the notes say so).

API: one straddle on the first seat is `utg_straddle: true` with the amount in
`posts[0]`, as before. Every other set-up is
`straddle: {"seats": [...], "utg_first": false}` with each amount in `posts`
at its seat: `seats` are seat indices in posting order, none of them a blind;
`utg_first: true` (one straddle, not on seat 0) starts the action on seat 0
and puts the straddler after the big blind. A game with `straddle` saves as
`GTOPREFLOP9`, which an older GTOpen refuses rather than rebuild in the wrong
order. Games without it are built, solved and saved exactly as before
(`crates/solver/tests/preflop_same_game.rs` pins six of them bit for bit).

Tests: `cargo test --release -p solver --test preflop_straddle_types --test preflop_same_game`
and `node tools/test_preflop_straddle.mjs`.

## The single UTG straddle (the original notes)

The implementation adds a live post on the first seat without renumbering
seats. Preflop action starts on the next seat; the straddler's option and
ordinary postflop order are preserved. Scenarios, the action ribbon, postflop
exports and versioned game saves carry the setting.

The checkbox enables one normal UTG straddle, default 2 bb, on tables with at
least three players. The first seat is immediately left of BB; three-handed
this is also the button. Action proceeds clockwise from the next seat. This
does not implement Mississippi/button priority, re-straddles or sleeper bets.

Amounts remain in the original big blind: at $2/$5, a 2 bb straddle is $10,
a 200 bb stack is still $1,000, and a raise to 5 bb is $25. The straddle is a
live post, not a voluntary raise or a limper. A normal first raise must be at
least twice the straddle (except a shorter all-in); later minimum raises use
the preceding raise increment. Invalid opening sizes are reported explicitly.

API: `utg_straddle: true` plus the amount in `posts[0]`; remaining posts are
SB/BB in the last two seats. Omitted/false keeps the existing behavior. Seat
identities, profile indices and postflop position remain fixed. Scenarios store
`straddle` as an amount in bb (zero/off). Straddled game saves use
`GTOPREFLOP3` so an older binary cannot rebuild them in the wrong action order;
existing unstraddled saves retain their format and remain readable.

The history models that come with GTOpen were measured without straddles.
Transfers must be labeled as extrapolated; the contextual re-raise model already
rejects straddled formats. Newly generated BB entry ranges use aggregate stats,
because the source's unopened BB free-check placeholder is not a paid calling
range. A model measured with a straddle says so by its BB row: an `opening` that
does not call with every hand is the BB's real first-in range, and is used as it
is, without the label. Existing saved
or manually painted profiles retain their chosen probabilities; regenerate
them explicitly when transferring a model to a straddled game. Solver seats
solve the actual configured straddled tree.

To use it:

1. Set the player count and original SB/BB stakes in Preflop Lab.
2. Enable **UTG straddle** and enter its size in original bb (at least 2).
3. Set legal open sizes, such as `4,5,6` for a 2 bb straddle. The estimate
   explains invalid sizes before building. An empty menu allows only any
   separately enabled all-in option.
4. **Build game**, then **Solve**. The ribbon identifies the forced straddle;
   follow actions normally. A heads-up postflop export retains the original
   pot/stack units, physical positions, and the straddle in the action history.

Turning the checkbox off returns to ordinary blinds. It is unavailable
heads-up. New straddled saves require an updated GTOpen; unstraddled saves
remain compatible with their existing format.

Rule reference: [WSOP live-action rules](https://assets.wsopcdn.com/wsop/853ee602-e1e9-4019-a0cf-381419d805c6.pdf)
describe a live straddle's last preflop action and a minimum raise of double
the straddle. This implementation uses that conventional rule, not every
possible house-rule variant.

## Validation (14 September 2026)

- Full release solver suite passed, including eight straddle regressions:
  3/4/6/9-player action order, last option, folds, reopening/minimum raises,
  post accounting, postflop export, estimation, data-model routing and saves.
- GPU straddle paths matched each other exactly. Separate 3/4-player tests
  matched the CPU traversal and converged decisions using the established
  numerical tolerances. Existing native preflop/postflop and server tests passed.
- Browser walkthrough: invalid 2 bb open rejected against a 2 bb straddle;
  legal tree built and solved; SB completed 1.5 bb, BB faced 1 bb, and the
  straddler retained Check/Raise. A heads-up export retained SB OOP, straddler
  IP, 5 bb pot and 8 bb remaining from 10 bb stacks.
- Scenario save/selection, game save/load and page reload retained the straddle.
  Switching to heads-up disabled it; selecting the saved scenario restored it.

Re-run the feature checks with `node tools/test_preflop_blinds.mjs` and
`cargo test --release -p solver --test preflop_straddle`. On a CUDA machine,
also run `cargo test --release -p solver --features gpu --test preflop_gpu
--test preflop_straddle -- --test-threads=1` with NVRTC on PATH.
