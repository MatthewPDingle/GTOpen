# How often players fold before the flop, by the size of the raise

What the player models do against a raise that is not the usual one, and where
the numbers come from. For bets after the flop see [bet_sizes.md](bet_sizes.md).

Counted by `tools/phh/raise_sizes.py` over 8.1 million hands of 25 and 50NL online
cash (HandHQ, July 2009, from the University of Toronto's
[PHH dataset](https://doi.org/10.5281/zenodo.13997158)).

## The price of a call

Sizes in big blinds do not compare: a raise to 8 is huge as an open and small as a
4-bet. What does compare is what the call costs, as a share of the pot with the
call in it:

    price = call / (pot before the call + call)

The pot here is what the raiser, the player and the blinds have in, and nothing
else. Chips of callers and limpers make a call cheaper, but nobody folds less for
that: people look at the size of the raise. Counted this way, pots with and without
callers fall on one line, and so do pots with one limper and with three. Antes and a
splash are left out as well. The hands below were played without them, so a number
means the same in a game with an ante as in one without. Some prices at 100 big
blinds:

| Spot | Price |
|---|---|
| Big blind, the button opens to 2.5 | 27% |
| Big blind, the button opens to 4 | 35% |
| Button, an open to 2.5 | 38% |
| Button, an open to 4 | 42% |
| Opened to 2.5, a 3-bet to 5 | 22% |
| Opened to 2.5, a 3-bet to 8 | 31% |
| Opened to 2.5, a 3-bet to 12 | 37% |
| 3-bet to 8, a 4-bet to 16 | 24% |
| 3-bet to 8, a 4-bet to 20 | 29% |
| 3-bet to 8, a 4-bet to 24 | 32% |

The price also says most of why the big blind folds less than the button to the same
open: with one blind already in, the call costs less.

## What was counted

With less than a quarter of the stack at stake.

**No money in by choice, facing one raise** (9.2 million decisions, no callers or
limpers). Folds in percent, by who raised:

| Price | 23% | 31% | 33% | 36% | 38% | 40% | 42% |
|---|---|---|---|---|---|---|---|
| Small blind | 41 | 52 | 55 | 65 | 70 | 73 | 75 |
| Button and the two seats before it | 57 | 72 | 76 | 79 | 79 | 82 | 83 |
| Earlier seats | 62 | 78 | 81 | 83 | 83 | 86 | 88 |

A raise over limpers is folded to more than the same raise without them, by as much
with one limper as with three.

Fold / call / raise in percent:

**Limped, facing a raise** (1.2 million)

| Price | 19% | 24% | 27% | 32% | 36% | 38% | 40% | 42% | 45% |
|---|---|---|---|---|---|---|---|---|---|
| | 5 / 92 / 3 | 8 / 89 / 3 | 16 / 81 / 3 | 29 / 68 / 3 | 44 / 53 / 3 | 53 / 45 / 2 | 61 / 37 / 2 | 71 / 28 / 1 | 80 / 19 / 1 |

**Raised, facing a 3-bet** (416 thousand, no callers)

| Price | 17% | 20% | 23% | 27% | 31% | 35% | 39% | 42% |
|---|---|---|---|---|---|---|---|---|
| | 3 / 85 / 12 | 7 / 80 / 13 | 11 / 75 / 14 | 26 / 62 / 11 | 42 / 48 / 10 | 53 / 39 / 8 | 59 / 35 / 6 | 66 / 31 / 3 |

Who opened from a late seat did it with more hands and folds more of them. Folds in
percent, no limpers:

| Price | 19% | 23% | 27% | 31% | 35% | 39% |
|---|---|---|---|---|---|---|
| Button | 11 | 19 | 34 | 49 | 62 | 70 |
| Cutoff | 8 | 13 | 32 | 49 | 58 | 65 |
| Hijack | 5 | 10 | 25 | 41 | 52 | 60 |
| Earlier seats | 4 | 7 | 22 | 35 | 47 | 54 |
| Small blind | 9 | 13 | 28 | 37 | 47 | 56 |

**Raised, facing a 4-bet** (29 thousand, no callers)

| Price | 15% | 19% | 23% | 27% | 31% | 35% | 39% | 43% |
|---|---|---|---|---|---|---|---|---|
| | 1 / 85 / 14 | 4 / 72 / 23 | 9 / 69 / 23 | 20 / 62 / 18 | 29 / 53 / 18 | 35 / 48 / 16 | 62 / 30 / 7 | 81 / 15 / 4 |

**Called the raise, facing a 3-bet** (57 thousand)

| Price | 19% | 23% | 28% | 31% | 35% | 39% | 42% |
|---|---|---|---|---|---|---|---|
| | 2 / 96 / 2 | 6 / 92 / 2 | 16 / 81 / 2 | 32 / 66 / 2 | 53 / 45 / 2 | 70 / 29 / 2 | 80 / 19 / 1 |

At a price of 35% he folds as often as the raiser, but his folds move faster with it:
he calls nearly every small 3-bet and hardly any big one. Who had limped behaves the
same way: 56% fold at a price of 35% and 85% at 43%.

## What the player models do with it

`crates/solver/src/preflop/price.rs`:

- Each number of a profile is for an ordinary raise, over all seats. Another price
  moves the log odds of a fold by the pace times the difference in price.

  | The number | Ordinary price | Pace |
  |---|---|---|
  | fold vs raise | 38% | 7.5 |
  | fold vs squeeze (a raise with callers) | 35.5% | 8 |
  | fold vs raise after limping | 34% | 17 |
  | fold to 3-bet+ | 32% | 15 |
  | fold to 4-bet | 29% | 19 |

- "Fold vs raise" then moves with who raised: 0.7 less for the small blind, 0.3 more
  for three or more seats before the button, 0.3 more over limpers.
- "Fold to 3-bet+" is the number of the player who **raised**, as a tracker shows it.
  It moves with the seat he raised from: 0.4 more on the button, 0.25 in the cutoff,
  0.3 less from an early seat, 0.15 from the small and 0.7 from the big blind, and
  another 0.3 less for each limper he raised over.
- The others have a pace of their own against a re-raise: 22 for who called the raise
  (0.2 less against a 3-bet, 0.3 more against a 4-bet or more), 19 for who limped.
  Who 3-bet and is raised again has 19, and 0.4 less, when the profile has no "fold to
  4-bet" of its own.
- "Fold to 4-bet" is the number of the player who **3-bet**, for a 4-bet to 2.5 times
  the 3-bet. The seat adds nothing to it. His weakest hands against the ones that
  4-bet go first.
- Against a 4-bet or more the player raises at most 1.7 times as large a share of
  the hands as against a 3-bet.
- A profile with its own numbers by size ("fold vs big raise", the measured types of
  HandHQ and CoinPoker) keeps them. Each is then for an ordinary raise of its sizes,
  and moves with price and seat in the same way. For the smallest sizes that is a
  raise to 3 big blinds, or to where they end if that is less: most opens are no
  bigger, however far the numbers go.
- Where only the blinds can face a raise, at a table of two or three, an ordinary one
  costs 30%. Heads-up the seats add nothing: the number is about the only seat there
  is.
- What folds is a share of the hands the player still has. Who called a small raise has
  more of them left against the next one than who called a big raise.
- The hands follow the order the model's ranges are made in. The last hands to go on
  are the first to fold to a bigger raise. Hands that raise keep raising.
- Hands painted in the editor do what was painted at every price. The others make up
  for them.

| Folds | Law misses the counts by | Without the seats | One number for everything |
|---|---|---|---|
| One raise, no money in | 1.8 points | 3.9 | 6.4 |
| The same over limpers | 1.9 | 3.9 | 6.8 |
| A raise with callers in front | 1.8 | 1.8 | 5.9 |
| Limped, facing a raise | 4.4 | 4.4 | 15.8 |
| Raised, facing a 3-bet | 4.1 | 6.2 | 16.6 |
| Raised, facing a 4-bet | 6.5 | 6.5 | 21.7 |
| Called, facing a 3-bet | 2.6 | 2.6 | 23.7 |

(On average over the decisions, by both seats, limpers and price, with each number set
to the pool's own. Against a 4-bet, and for players who called or limped and face a
3-bet, that is the number of the raiser against a 3-bet, 40%.)

Left as they are:

- Answers that were measured hand by hand, seat by seat (Ignition), and every answer
  of a profile that measured how it moves with the size
  ([raise_corrections.md](raise_corrections.md)).
- Players with no money in who face a 3-bet: 94% fold, and three quarters even to the
  smallest.
- Raises for a quarter of the stack or more, where a model lets the solver answer
  unless the profile says otherwise. All-ins are folded to less than this law says.
- Profiles saved before this was added. They name no ordinary price, so they answer
  every size alike, as when they were solved. Making the model again in the editor
  gives it one.

## By type of player

Raised and facing a 3-bet, under a quarter of the stack. The level differs by type,
the pace hardly:

| Type | Decisions | Folds | Pace |
|---|---|---|---|
| TAG | 140,823 | 55 | 15.6 |
| Loose-passive | 86,056 | 28 | 16.6 |
| LAG | 54,253 | 44 | 16.0 |
| Tight-passive | 39,394 | 38 | 15.7 |
| Nit | 38,276 | 48 | 13.2 |
| Whale | 27,637 | 15 | 17.4 |
| Maniac | 23,829 | 33 | 16.7 |

The measured types ("Data · Nit" and the others of 25 and 50NL) still hold the folds
of everybody who had money in, callers and limpers too. That makes passive players,
who limp and call a lot, fold more of their raises than they did: 47% for the
loose-passive fish and 41% for the whale, where the raisers among them fold 31 and
19%. The next count of the types should take the raisers alone (`analyze_phh.py`
tells them apart).

## Limits

- The hands are from 2009. The level of the folds differs by pool, which is what a
  profile's own numbers are for. How they follow the price is assumed to be alike.
  Known hands from Ignition in 2025 point the same way, but less steeply: a pace near
  9 against a 3-bet and against a 4-bet.
- What the seats add is the same for every type of player. How it differs by type was
  not counted.
- The counts mix all stack depths.

## Running it

```bash
python tools/phh/raise_sizes.py path/poker-hand-histories.zip --filter _25NLH,_50NLH --procs 3 --out raise_sizes.json
python tools/phh/raise_sizes.py --report raise_sizes.json
```
