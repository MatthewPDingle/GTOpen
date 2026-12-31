---
name: gtopen
description: Answers no-limit hold'em questions with GTOpen, the free GTO solver that runs on the user's own computer. Use it to solve a spot before or after the flop, to look up what the solve does with a hand and why, to find the best play against an opponent's habits, or to go through hands the user played. Use it when the user names GTOpen, a solver, GTO, ranges, EV, bet sizes or exploits.
license: Apache-2.0
compatibility: Needs GTOpen running on the same computer and a way to run commands there.
---

# GTOpen

GTOpen is a poker solver with a page in the browser and a local JSON API behind
it. Solve the spot and read the numbers. Do not answer from memory what a solve
can answer.

| The user wants | Read |
| --- | --- |
| A spot after the flop: what to do, which hands bet, why | this page |
| Ranges before the flop, or ranges for a flop | [references/preflop.md](references/preflop.md) |
| The best play against a certain kind of player | [references/opponents.md](references/opponents.md) |
| Their own played hands and leaks | [references/my-hands.md](references/my-hands.md) |

Anything else the app can do has an endpoint too: see
[the API list](https://github.com/MatthewPDingle/GTOpen/blob/master/docs/technical_reference.md#api).

## 1. Find GTOpen

`GET http://127.0.0.1:3737/api/version` answers with the version.

- No answer: GTOpen is closed. Start it, or ask the user to. Windows: the Start
  menu's GTOpen. Mac: `open -a GTOpen`. A copy built from source: `GTOpen.cmd` or
  `./start.sh` in its folder.
- It is open and you still get no answer: your sandbox may block local
  addresses, so ask the user to allow it. Or port 3737 was taken and GTOpen
  took one of the next: the address is in the user's browser.
- Not installed: https://github.com/MatthewPDingle/GTOpen#get-started

**The user may be using it right now.** GTOpen holds one spot after the flop
and one game before it, and the page shows the same ones. Building or loading
another drops what is open. So look first:

- `GET /api/status`: `state` "running" is a solve, `spot_request` the open spot.
  With three or four players look at `/api/mw/status` and `/api/mw4/status`.
- `GET /api/preflop/status` says "running" too, and `/api/preflop/session` is
  the open game, or an error when there is none.
- Something runs that you did not start: ask before you stop or replace it.
- Something is open that you did not build: ask whether to save it first
  ([section 6](#6-save-and-show)).

## 2. Talk to it

Python's standard library is enough. Without Python, do the same with what is
there. Replies hold a number for every hand, so never print one whole.

```python
import json, time, urllib.error, urllib.request

def ask(path, body=None):
    """GET without a body, POST with one."""
    request = urllib.request.Request(
        "http://127.0.0.1:3737" + path,
        None if body is None else json.dumps(body).encode(),
        {"Content-Type": "application/json"})
    try:
        return json.load(urllib.request.urlopen(request))
    except urllib.error.HTTPError as error:
        raise SystemExit(f"{path}: {error.code} {error.read().decode()}")

def wait(path="/api/status"):
    while (status := ask(path))["state"] == "running":
        time.sleep(2)
    if status["error"]:
        raise SystemExit(status["error"])
    return status
```

An error says in words what is wrong. 400: it does not make sense here. 422: a
field is misspelled or missing. 409: something else is running. 404: this GTOpen
is older than the endpoint, so ask the user to update.

## 3. Solve a spot after the flop

```python
def sizes(bet):
    return {"bet": bet, "raise": "60", "donk": ""}

menu = [sizes("33"), sizes("75"), sizes("75")]      # flop, turn, river
ask("/api/spot", {
    "board": "Qs 8h 4d",                            # 3 to 5 cards
    "positions": ["BB", "BTN"],                     # first to act after the flop, then the other
    "range_oop": "22-99,A2s-A9s,K6s-KJs,Q8s-QJs,J8s-JTs,T8s,97s,87s,76s,65s,A9o-AJo,KTo-KQo,QTo-QJo,JTo",
    "range_ip": "22+,A2s+,K5s+,Q8s+,J8s+,T8s+,97s+,86s+,76s,65s,A5o+,K9o+,Q9o+,J9o+,T9o",
    "starting_pot": 5.5,
    "effective_stack": 97.5,                        # what is left behind
    "rake_pct": 5, "rake_cap": 3,                   # percent, and the cap in the unit of the pot
    "oop": menu, "ip": menu})
ask("/api/solve", {"target_exploit_pct": 0.3})
status = wait()
print(status["state"], status["exploit_pct"])
```

- **Ranges decide the answer.** Use the user's. Without any, take them from the
  Preflop Lab ([references/preflop.md](references/preflop.md)). If you have to
  guess, say so and show the guess. Format: `AA,KQs:0.5,A5s-A2s,ATo+,AhKh`, where
  `:0.5` is half the combos. A hand the user asks about that is not in the range
  can go in with a small weight (`KhQh:0.05`), so that the solve has an answer.
- **Units:** pot, stack, rake cap and all EVs are in the unit you give. Use big
  blinds.
- **Sizes** are percent of the pot, several with commas: `"33, 75"`. `a` is
  all-in, `2.5x` a raise to 2.5 times the bet, `e` the same share of the pot on
  every street left. `donk` is the first player's bet into someone who bet or
  raised last on the street before; left empty, there is no such bet. Offer the
  sizes really used in the user's hand, or the hand cannot be followed.
- **Size of the job:** every size you add multiplies it. `/api/spot` answers with
  the memory it needs (`arena_mb`) and refuses what does not fit. A flop takes
  seconds on a graphics card and minutes on a processor, a turn or river less.
  `left_secs` in the status is the time left; tell the user when it is long.
  Without a card start with one size a street.
- **Accuracy:** `exploit_pct` is percent of the pot. 0.3 is good for study, under 1
  for a first look. `POST /api/stop` with `{}` ends a solve and keeps what it has.
- **Three or four players:** the same under `/api/mw/` and `/api/mw4/`, with other
  fields for the spot: see
  [the notes](https://github.com/MatthewPDingle/GTOpen/blob/master/docs/agents/postflop.md#three-players).

## 4. Read a decision

A path is the line to the decision: actions by number, dealt cards by name. `[]`
is the first decision. Get the numbers from `actions` at each step and do not
guess them.

```python
def act(index):
    return {"type": "action", "index": index}

def deal(card):
    return {"type": "card", "card": card}

def same(combo, cards):
    return {combo[:2], combo[2:]} == {cards[:2], cards[2:]}

def look(path, cards=None):
    """The whole range at a decision, or one hand such as "AhQd"."""
    node = ask("/api/node", {"path": path})
    if node["node_type"] != "action":
        print(node["node_type"], "pot", node["pot"], "cards", node["available_cards"])
        return node
    player = node["player"]
    hands = [h for h in node["players"][player]["hands"] if not cards or same(h["combo"], cards)]
    weights = [h["reach"] * h["valid"] for h in hands]
    total = sum(weights)
    if not total:
        print("not in the range here")
        return node
    mean = lambda values: sum(w * (v or 0) for w, v in zip(weights, values)) / total
    print(f"player {player} to act, board {' '.join(node['board'])}, pot {node['pot']:.1f}, "
          f"equity {mean([h['eq'] for h in hands]):.1%}, EV {mean([h['ev'] for h in hands]):.2f}")
    worth = None
    if cards:                           # what each action earns, played on as well as possible
        best = ask("/api/exploit", {"path": path, "exploiter": player})
        worth = next(h["evs"] for h in best["hands"] if same(h["combo"], cards))
    for i, action in enumerate(node["actions"]):
        print(f"  {i} {action['label']}: {mean([h['strategy'][i] for h in hands]):.1%}"
              + (f", EV {worth[i]:.2f}" if worth and worth[i] is not None else ""))
    return node

look([])                                # the first player's range
look([act(0)])                          # after a check, the second player's
look([act(0), act(1)], "JhTh")          # after a check and a bet, one hand
look([act(0), act(1), act(1)])          # and a call: a card comes
look([act(0), act(1), act(1), deal("7d")])
```

- Player 0 acts first after the flop (`range_oop`), player 1 last.
- An average over a range weights each hand by `reach` x `valid`, as above.
- For "which hands bet", group `hands` by kind (`AQo`, or top pair) and compare
  the shares in `strategy`, one number per action.
- EVs count from giving up the pot: a fold is 0. The difference between two
  actions is what choosing the worse one costs. For one hand take them from
  `/api/exploit`, as above. `/api/node` has `evs` too, but a hand that never takes
  an action has not learned to play on after it, so that action looks far worse
  there than it is.
- A hand that mixes two actions has about the same EV for both. Either is fine,
  so do not call one a mistake.
- **An action the range takes less than about 5% of the time has no solved play
  behind it.** Do not draw conclusions from what follows it, or from a line in
  which an earlier step was that rare.

## 5. Say why a hand bets

`/api/why` splits what a bet or raise earns more than a check or call into its
reasons. The parts add up to `gain`.

```python
def why(path, cards):
    node = ask("/api/node", {"path": path})
    others = node["players"][1 - node["player"]]["hands"]
    split = ask("/api/why", {"path": path, "groups": [0] * len(others)})
    hand = next((h for h in split["hands"] if same(h["combo"], cards)), None)
    if hand is None:
        print("that hand is not in the range")
        return
    print(f"{split['actions'][split['target']]} against {split['actions'][split['base']]}: {hand['gain']:+.2f}")
    for name, amount in sorted(zip(split["parts"], hand["parts"]), key=lambda part: -abs(part[1])):
        if abs(amount) >= 0.02:
            print(f"  {name} {amount:+.2f}")

why([act(0)], "AhQd")
```

| Part | In words |
| --- | --- |
| `value` | worse hands call or raise |
| `bluff` | better hands fold |
| `denial` | worse hands fold and lose their chance to catch up or bluff |
| `draw` | better hands call, and the pot is bigger when this hand gets there |
| `later` | better hands call now and fold to a later bet |
| `block` | better hands stay in, and it costs less than checking |
| `split` | hands of the same strength |
| `lost` | worse hands fold that would have paid after a check |
| `pays` | better hands call and win a bigger pot |
| `bloat` | worse hands call, and the bigger pot still costs later |
| `raised` | the bet gets raised |

It explains the size used most. `"target": 2` asks for the action with that
number. It refuses while a solve runs and where the line is hardly ever played. A
range that always bets takes longer, because the check is solved first.

## 6. Save and show

- `POST /api/save` with `{"name": "BTN vs BB Q84"}` keeps the solve, `/api/load`
  opens it again, `GET /api/saves` lists them. A save replaces one of the same
  name, so look at the list first. Save what took long, and tell the user the name.
- Give the user the page at the decision you talk about:
  `http://127.0.0.1:3737/#line=a0,a1,a1,c7d` (`a` and the action's number, `c` and
  the card). There they see every hand, and point at one for its numbers.

## 7. Answer like a coach

- Lead with the play: "Bet small with this hand about 70% of the time." Then the
  EV difference and the reason, in poker words.
- Say what it rests on in one line: the ranges, the sizes and the accuracy
  (`exploit_pct`). Change one of them and the answer can change.
- After the flop the solve is exact for the ranges and sizes it was given.
  Before the flop it is a model: call close decisions close.
- Give numbers you read. When a solve failed or was stopped early, say so.
- GTOpen is for study. Do not use it to help someone during a hand they are
  playing online: poker sites forbid that.
