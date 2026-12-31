# Playing against a certain kind of player

Uses the functions from [SKILL.md](../SKILL.md#2-talk-to-it) and
[preflop.md](preflop.md). The idea is the same before and after the flop: fix how
the opponent plays, then solve again for the best answer.

Solve the normal game first and note its numbers, so that you can say what
changes. A read is a guess: tell the user that the advice holds only against a
player who really plays like that.

## A type of player

`GET /api/preflop/archetypes` lists ready-made players such as "Calling station",
"Nit / OMC" and "LAG", and players measured at real sites (their names start with
"Data"). Each has `stats` for before the flop and `postflop` for after it. Change a
number to fit the user's read, for example `vpip` or `fold_to_3bet`, in percent.

```python
players = {p["name"]: p for p in ask("/api/preflop/archetypes")}
station = players["Calling station"]
```

**After the flop**, with a solved spot open:

```python
result = ask("/api/profile_locks", {"player": 0, "stats": station["postflop"],
                                    "aggressor": 1, "name": station["name"]})
for row in result["rows"]:
    print(row)                          # what was asked for and what was reached
ask("/api/solve", {"target_exploit_pct": 0.3})
wait()
look([act(0)])                          # the other player's best play now
```

`player` is the opponent (0 acts first after the flop), `aggressor` who raised last
before the flop.

**Before the flop**, with a solved game open. Seat 5 is the big blind of six:

```python
made = ask("/api/preflop/generate", {"seat": 5, "stats": station["stats"], "name": station["name"]})
seats = [{"frozen": False, "profile": None} for _ in range(6)]
seats[5] = {"frozen": True, "profile": made["profile"]}
ask("/api/preflop/table", {"seats": seats})
ask("/api/preflop/solve", {"iterations": 3000, "target_gap": 0.02})
wait("/api/preflop/status")
look_preflop(line("fold", "fold", "fold"), ["K7o", "54s"])
```

The large gap of the fixed seat in the status is what that player gives away.

## One habit

"He folds the flop too often": lock that one decision.

```python
spot_he_folds = [act(0), act(1)]        # look() at it first: the numbers follow its actions
ask("/api/lock", {"path": spot_he_folds, "label": "folds too much", "lock_path_own": True,
                  "mode": {"kind": "range", "freqs": [0.6, 0.35, 0.05]}})
best = ask("/api/exploit", {"path": [act(0)], "exploiter": 1})
print("worth", best["avg_gain"])        # the best answer at once, if he never adapts
ask("/api/solve", {"target_exploit_pct": 0.3})
wait()
look([act(0)])                          # both adapt around the lock
```

- `freqs` has one share for each action, for the whole range. For single hands use
  `"mode": {"kind": "hands", "edits": [{"combo": "AhKd", "freqs": [0, 1, 0]}]}`.
- `lock_path_own` also keeps how that player gets to this decision.
- With a lock, `exploit_pct` measures the locked game.

## Put it back

`POST /api/locks/clear` with `{}` takes the locks off after the flop. Before it,
send `/api/preflop/table` with every seat `{"frozen": False, "profile": None}`. Then
solve again. Tell the user when you leave locks or a player in.
