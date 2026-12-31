# Before the flop: the Preflop Lab

Uses `ask` and `wait` from [SKILL.md](../SKILL.md#2-talk-to-it). Everything here is
in big blinds.

## Which game

First look at what the user has: `GET /api/preflop/session` is the open game,
`GET /api/preflop/saves` lists saved ones, and `POST /api/preflop/load` with
`{"name": "..."}` opens one. A solved game that fits the question saves you the solve.

Otherwise build one. These are the settings the page uses for a six-max cash
game, 100 big blinds deep:

```python
game = {
    "positions": ["UTG", "HJ", "CO", "BTN", "SB", "BB"],
    "posts": [0, 0, 0, 0, 0.5, 1],                 # the blinds, seat by seat
    "stack": 100, "ante": 0,
    "limp": False,
    "open_raises": [2.5],
    "raise_mults": [3], "raise_mults_oop": [4],    # 3-bets: times the raise, in and out of position
    "fourbet_mults": [2.3], "fourbet_mults_oop": [2.7],
    "caller_extra": 1,                             # a squeeze adds the callers' money
    "max_raises": 4,                               # open, 3-bet, 4-bet, 5-bet
    "add_allin": False,
    "allin_threshold": 0.300000001,                # a raise over 30% of the stack is all-in
    "rake_pct": 5, "rake_cap": 3, "no_flop_no_drop": True,
    "realization": "leafnet", "leaf_net": "v4", "leaf_net_3p": "v1",
    "card_removal": True, "folded_cards": True}
print(ask("/api/preflop/estimate", game)["ok"])    # whether it fits, before anything is replaced
ask("/api/preflop/spot", game)
ask("/api/preflop/solve", {"iterations": 3000, "target_gap": 0.02})
print(wait("/api/preflop/status")["gap_total"])
```

- Keep the last two lines of settings as they are: they are how hands are valued.
  Only leave out `folded_cards` when `server_level` in `/api/version` is under 86. That
  GTOpen does not know it yet.
- Seats from first to act: 9 players `UTG UTG1 MP LJ HJ CO BTN SB BB`, 8 without
  `MP`, 7 also without `UTG1`, 5 `HJ CO BTN SB BB`, 4 `CO BTN SB BB`, 3 `BTN SB BB`.
  For two players `SB BB` (the small blind is the button), and leave out
  `leaf_net_3p` and `folded_cards`.
- `gap_total` is what all seats together could still gain, in big blinds a hand.
  0.02 is good for study, 0.005 is what the page solves to. A graphics card takes
  seconds, a processor minutes. More sizes, limps and seats make it longer.
- Straddles, tournament payouts, bounties and side games have many settings. Ask
  the user to pick the game on the Preflop Lab page and press BUILD GAME, then
  read it: `config` in `GET /api/preflop/session` is the whole game. Change what
  you need and build it again.

## Read a decision

A path here is a plain list of action numbers. The 169 hands come in a fixed
order, and `strategy` has all of them for the first action, then for the next.

```python
RANKS = "23456789TJQKA"

def hand_name(i):
    high, low = divmod(i, 13)
    if high == low:
        return RANKS[high] * 2
    return RANKS[high] + RANKS[low] + "s" if high > low else RANKS[low] + RANKS[high] + "o"

def look_preflop(path, hands=()):
    node = ask("/api/preflop/node", {"path": path})
    if node["strategy_note"]:
        print(node["strategy_note"])
    print(node["actor_pos"], "pot", node["pot"],
          [f"{i} {a['label']} {a['freq']:.1%}" for i, a in enumerate(node["actions"])])
    for i in range(169):
        if hand_name(i) in hands:
            mix = [node["strategy"][a * 169 + i] for a in range(len(node["actions"]))]
            print(" ", hand_name(i), [f"{share:.0%}" for share in mix])
    return node

def line(*wanted):
    """A path from words: each seat's action in turn, "fold", "call" or "raise"."""
    path = []
    for kind in wanted:
        actions = ask("/api/preflop/node", {"path": path})["actions"]
        path.append(next(i for i, a in enumerate(actions) if a["kind"] == kind))
    return path

look_preflop(line("fold", "fold", "fold"), ["K7o", "54s"])                       # BTN opens?
look_preflop(line("fold", "fold", "fold", "raise", "fold"), ["AJo", "K9s", "22"])  # BB against it
```

- With several sizes `line` takes the first raise. For another one read the labels
  and build the path by number.
- A big blind that checks after a limp has the kind `check`, and an all-in may have
  the kind `jam`.
- `strategy_note` is there when the line goes through an action the solve hardly
  ever takes. The ranges behind it mean nothing: say so and do not use them.

## Take the ranges to a flop

Where two players see the flop, `export` gives everything `/api/spot` needs but the
board and the sizes:

```python
spot = ask("/api/preflop/export", {"path": line("fold", "fold", "fold", "raise", "fold", "call")})
ask("/api/spot", {
    "board": "Qs 8h 4d",
    "positions": [spot["oop_pos"], spot["ip_pos"]],
    "range_oop": spot["range_oop"], "range_ip": spot["range_ip"],
    "starting_pot": spot["pot_bb"], "effective_stack": spot["eff_stack_bb"],
    "rake_pct": spot["rake_pct"], "rake_cap": spot["rake_cap"],
    "oop": menu, "ip": menu})
ask("/api/solve", {"target_exploit_pct": 0.3})
wait()
```

`menu` is the one from [SKILL.md](../SKILL.md#3-solve-a-spot-after-the-flop), and so is
the way to read the answer. These are the ranges at the flop. For a question about
the turn or river, solve the flop and walk there, because the betting on the way
changes both ranges.
In a tournament or a side game `export` also gives `icm`, `side_gains` or
`seven_deuce`: pass them on. For a flop that three players see there is
`/api/preflop/export3`.

## What it is

A model of the game before the flop, not a solve to the river. Flops are priced by
a net that learned from solved flops. Two-player pots are the most reliable, flops
with four or more players the least. Calls against an open come out a little too
tight. `POST /api/preflop/save` with `{"name": "..."}` keeps the game.
