# The user's own hands

Uses `ask` from [SKILL.md](../SKILL.md#2-talk-to-it).

GTOpen checks played hands on its page **4 · MY HANDS**: the user drops a hand
history file there, or enters a live hand, and presses CHECK. That needs a solved
game open in the Preflop Lab that is like the one they played. The page prepares the
check, so ask the user to run it, then read the result here.

One hand that the user tells you in words needs no check: solve its flop with the
sizes that were used ([SKILL.md](../SKILL.md#3-solve-a-spot-after-the-flop)) and
`look` at each of their decisions with their cards.

## Read a checked session

```python
for session in ask("/api/hands")["sessions"]:
    print(session["name"], session["summary"])
```

```python
STREETS = {"pre": "preflop", 0: "flop", 1: "turn", 2: "river"}

def mistakes(name, least=0.05):
    """The decisions that cost something, dearest first."""
    session = ask("/api/hands/get", {"name": name})
    checked, flops = session["doc"].get("pre") or {}, session["results"]
    found = []
    for hand in session["doc"]["hands"]:
        after = flops.get(hand["id"]) or {}
        decisions = list((checked.get(hand["id"]) or {}).get("decisions") or [])
        if after.get("ok"):
            decisions += after["decisions"]
        for d in decisions:
            mix, chosen = d.get("mine") or [], d["chosen"]
            in_the_mix = sum(x or 0 for x in mix) > 0.5 and (mix[chosen] or 0) >= 0.05
            if (d.get("loss") or 0) >= least and not in_the_mix:
                found.append((d["loss"], hand, d))
    return sorted(found, key=lambda f: -f[0])

for loss, hand, d in mistakes(ask("/api/hands")["sessions"][0]["name"])[:20]:
    solve = ", ".join(f"{a['label']} {share or 0:.0%}" for a, share in zip(d["actions"], d["mine"] or []))
    print(f"{loss:.2f} bb  {' '.join(hand['cards'])} on the {STREETS[d['street']]}: "
          f"chose {d['actions'][d['chosen']]['label']}; the solve: {solve}")
```

- `loss` is in big blinds. Under 0.05 is noise, and an action the solve itself
  takes with the same cards 5% of the time or more is no mistake. The code leaves
  both out, as the page does.
- `evs` has the worth of each action, `freqs` what the whole range does, `mine`
  what the solve does with these cards.
- `rough: true` is an estimate: the solve never makes that play.
- `hand` has the whole hand: `seats`, `hero`, `cards`, `board` and the actions by
  street, all in big blinds.
- For leaks, group the mistakes by street, by the action chosen and by what the
  solve does. A leak is a habit in several hands, one dear hand is not. Say so when
  there are few hands.
- What the mistakes cost says more than what the user won or lost.
- These hands are private. Do not send them anywhere else.
