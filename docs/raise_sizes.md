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

A caller of the same raise makes the price better, but players do not fold less for
it. They look at the size of the raise. So what callers of the same raise have put
in is left out of the pot; counted that way, spots with and without callers fall on
one line. Some prices at 100 big blinds:

| Spot | Price |
|---|---|
| Big blind, an open to 2.5 | 27% |
| Big blind, an open to 4 | 35% |
| Button, an open to 2.5 | 38% |
| Button, an open to 4 | 42% |
| Opened to 2.5, a 3-bet to 5 | 22% |
| Opened to 2.5, a 3-bet to 8 | 31% |
| Opened to 2.5, a 3-bet to 12 | 37% |

The price also says most of why the big blind folds less than the button to the same
open: with one blind already in, the call costs less.

## What was counted

Fold / call / raise in percent, with less than a quarter of the stack at stake.

**No money in yet, facing one raise** (9.3 million decisions, no callers)

| Price | 23% | 31% | 36% | 40% | 42% | 46% |
|---|---|---|---|---|---|---|
| | 58 / 36 / 5 | 74 / 21 / 5 | 80 / 16 / 4 | 83 / 13 / 4 | 82 / 14 / 4 | 87 / 11 / 2 |

**Limped, facing a raise** (1.1 million)

| Price | 18% | 24% | 28% | 32% | 36% | 40% | 44% |
|---|---|---|---|---|---|---|---|
| | 5 / 92 / 4 | 17 / 80 / 2 | 22 / 75 / 3 | 34 / 64 / 3 | 49 / 49 / 2 | 64 / 34 / 2 | 82 / 17 / 1 |

**Raised, facing a 3-bet** (416 thousand, no callers)

| Price | 16% | 20% | 24% | 28% | 32% | 36% | 40% | 44% |
|---|---|---|---|---|---|---|---|---|
| | 4 / 84 / 13 | 8 / 78 / 14 | 17 / 72 / 12 | 32 / 57 / 11 | 48 / 42 / 10 | 57 / 35 / 8 | 58 / 39 / 4 | 68 / 31 / 1 |

**Raised, facing a 4-bet** (29 thousand, no callers)

| Price | 15% | 20% | 24% | 28% | 32% | 36% | 40% |
|---|---|---|---|---|---|---|---|
| | 1 / 82 / 17 | 6 / 66 / 27 | 17 / 64 / 19 | 32 / 50 / 18 | 43 / 43 / 15 | 58 / 34 / 8 | 64 / 31 / 5 |

At the same price a 4-bet is folded to about as often as a 3-bet. A player who had
only **called** the raise folds more than the one who made it: 61% against a 3-bet at
a price of 32%, and 86% against a 4-bet. So does one who had **limped**: 75% against
a 3-bet at that price.

## What the player models do with it

`crates/solver/src/preflop/price.rs`:

- Each number of a profile is for an ordinary raise. Another price moves the log odds
  of a fold by the pace times the difference in price.

  | The number | Ordinary price | Pace |
  |---|---|---|
  | fold vs raise | 38% | 7.5 |
  | fold vs squeeze (a raise with callers) | 35% | 8 |
  | fold vs raise after limping | 32.5% | 17 |
  | fold to 3-bet+ | 31.5% | 15 |

- "Fold to 3-bet+" is the number of the player who **raised**, as a tracker shows it.
  Who only called gets 0.6 added to the log odds against a 3-bet and 2.0 against a
  4-bet or more, and who limped 1.3.
- Against a 4-bet or more the player raises at most 1.7 times as large a share of
  the hands as against a 3-bet.
- The hands follow the order the model's ranges are made in. The last hands to go on
  are the first to fold to a bigger raise. Hands that raise keep raising.

| Folds | Law misses the counts by | One number for all sizes |
|---|---|---|
| Limped, facing a raise | 2.6 points | 14.1 |
| Raised, facing a 3-bet | 3.8 | 16.1 |
| Raised, facing a 4-bet | 2.9 | 21.2 |
| Called, facing a 3-bet | 3.9 | 24.4 |
| Limped, facing a 3-bet | 1.5 | 41.9 |
| A raise with callers in front | 1.2 | 5.6 |
| One raise, no money in | 2.6 | 3.3 |

(On average over the decisions, with each number set to the pool's own. Against a
4-bet, and for players who called or limped and face a 3-bet, that is the number of
the raiser against a 3-bet, 40%.)

Left as they are:

- One raise, for a profile with its own numbers by size ("fold vs big raise", the
  measured types of HandHQ and CoinPoker) or its own measured hands (Ignition).
- Re-raises, for the Ignition types, which were measured hand by hand, and every
  answer of a profile that measured how it moves with the size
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
| TAG | 139,688 | 55 | 15.3 |
| Loose-passive | 88,002 | 28 | 15.8 |
| LAG | 48,309 | 45 | 15.3 |
| Tight-passive | 39,784 | 38 | 15.2 |
| Nit | 38,043 | 48 | 12.7 |
| Maniac | 31,543 | 34 | 15.9 |
| Whale | 24,916 | 14 | 16.7 |

The measured types ("Data · Nit" and the others of 25 and 50NL) once held the folds
of everybody who had money in, callers and limpers too. That made passive players,
who limp and call a lot, look as if they folded their raises: 47% for the
loose-passive fish and 40% for the whale, where the raisers among them fold 31 and
18%.

## Limits

- The hands are from 2009. The level of the folds differs by pool, which is what a
  profile's own numbers are for. How they follow the price is assumed to be alike.
- Seats are not looked at beyond the price: who raised from where is left out.
- The counts mix all stack depths.

## Running it

```bash
python tools/phh/raise_sizes.py path/poker-hand-histories.zip --filter _25NLH,_50NLH --procs 3 --out raise_sizes.json
python tools/phh/raise_sizes.py --report raise_sizes.json
```
