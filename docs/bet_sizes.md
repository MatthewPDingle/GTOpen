# How often players fold, by the size of the bet

What the player models do against a bet that is not the usual one, and where the
numbers come from.

Counted by `tools/phh/bet_sizes.py` over 8.1 million hands of 25 and 50NL online
cash (HandHQ, July 2009, from the University of Toronto's
[PHH dataset](https://doi.org/10.5281/zenodo.13997158)): 9.2 million decisions
after the flop that face a bet or a raise. The size is what the bet risks against
the pot it goes into, before the call. For a raise that is all the raiser adds.

## With two players left

Fold / call / raise in percent, facing a bet that leaves chips behind:

| Bet, % of the pot | Flop | Turn | River |
|---|---|---|---|
| 22 | 29 / 46 / 25 | 19 / 64 / 18 | 32 / 51 / 17 |
| 33 | 45 / 40 / 16 | 33 / 54 / 13 | 44 / 43 / 12 |
| 50 | 51 / 36 / 13 | 44 / 45 / 11 | 54 / 36 / 10 |
| 66 | 55 / 34 / 11 | 51 / 40 / 9 | 60 / 31 / 8 |
| 75 | 57 / 32 / 11 | 52 / 39 / 9 | 61 / 30 / 8 |
| 100 | 67 / 26 / 7 | 64 / 29 / 7 | 71 / 23 / 6 |
| 155 | 74 / 22 / 5 | 73 / 23 / 4 | 80 / 16 / 4 |
| 208 | 76 / 20 / 4 | 76 / 21 / 3 | 83 / 13 / 3 |
| 310 | 78 / 19 / 3 | 80 / 17 / 3 | 87 / 10 / 2 |

Folds in percent (flop / turn / river) where the bet is a raise of the player's
own bet, and where a call puts them all-in:

| Size, % of the pot | Bet, all-in | Raise | Raise, all-in |
|---|---|---|---|
| 33 | 31 / 19 / 35 | 8 / 10 / 18 | 1 / 4 / 12 |
| 50 | 37 / 30 / 44 | 16 / 17 / 27 | 4 / 8 / 20 |
| 75 | 43 / 37 / 53 | 30 / 28 / 35 | 11 / 15 / 26 |
| 100 | 48 / 46 / 60 | 35 / 32 / 37 | 17 / 24 / 35 |
| 155 | 57 / 57 / 67 | 44 / 43 / 45 | 28 / 36 / 42 |
| 205 | 60 / 65 / 73 | 47 / 47 / 49 | 36 / 43 / 49 |
| 310 | 69 / 71 / 80 | 54 / 58 / 61 | 48 / 50 / 55 |

- The average bet is 62% of the pot on the flop, 53% on the turn and 51% on the
  river, and is folded to 56%, 45% and 55% of the time.
- A bluff of size `s` breaks even when it is folded to `s / (1 + s)` of the time.
  In log odds that is `ln s`, and the folds of the players rise at the same pace:
  0.89, 1.22 and 1.03 times it on the three streets, 1.03 together.
- Who has bet and is raised folds far less than who has checked and faces a bet of
  that size. About a quarter as big a bet gets as many folds.
- So does an all-in: it gets the folds of another bet half its size.
- Of the hands that stay in, about a quarter raises on the flop and a fifth on the
  turn and river, at any size between a third of the pot and a bit over it.

With three or more left players fold more, 66%, 64% and 75% at about half the pot:
as to a bet about twice as big with two left (1.8, 2.5 and 2.8 times on the three
streets). They mind the size a little less (0.80 against 1.03).

## By type

Players with 100 hands or more, two players left, a bet or raise of 60% of the
pot (flop / turn / river). "Pace" is how fast the folds rise with the size, as
above.

| Type | Players | Folds to a bet | Pace | Folds to a raise |
|---|---|---|---|---|
| Nit | 4,558 | 71 / 64 / 66 | 1.20 | 24 / 19 / 21 |
| Tight-passive | 7,761 | 62 / 53 / 61 | 1.10 | 22 / 20 / 23 |
| TAG | 6,082 | 63 / 59 / 63 | 1.08 | 28 / 22 / 24 |
| LAG | 3,561 | 52 / 51 / 59 | 1.03 | 26 / 22 / 28 |
| Maniac | 1,730 | 44 / 42 / 56 | 0.97 | 24 / 24 / 33 |
| Loose-passive | 27,571 | 53 / 45 / 57 | 0.99 | 21 / 22 / 27 |
| Whale | 10,368 | 47 / 39 / 54 | 0.86 | 20 / 22 / 32 |

## What the player models do with it

`fold_at`, `raise_at` and `counts_as` in `crates/solver/src/query.rs`:

- The three "fold vs bet" numbers of a profile are for the usual bet: 40% of the
  pot on the flop, 55% on the turn, 50% on the river. On the turn and river that is
  about the average bet above. On the flop it is the bet of today, not of 2009: see
  below.
- The measured types count every bet and raise a player faced. For the HandHQ ones
  that comes within 4 points of the folds to a bet in the table by type. Their
  flop number is moved from the 60% bets of 2009 to one of 40%
  (`to_todays_bet` in `tools/derive_archetypes.py`), so they fold to every size as
  counted.
- Another size moves the log odds of a fold by the log of how much bigger it is.
  "Fold vs pot-size bet" replaces that pace for one player.
- A raise of the player's own bet counts as a bet of 27% of its size, an all-in as
  one of half its size.
- In a spot for three players, while all three are in, any of them counts as 1.8,
  2.5 or 2.8 times as big (flop, turn, river; `THREE_LEFT` in
  `crates/solver/src/multiway/profile.rs`). That is counted for bets. For raises and
  all-ins it is assumed.
- The hands that stay in raise as often at every size as they do at the usual one.
- A profile without "fold vs pot-size bet", such as every one saved before 1.86.0,
  minds the size like most players. The locks of a solve are strategies, so a solve
  or a save keeps the model it was made with until a model is put on it again.

Against the counts above, with two players left, this misses by 2.2 percentage
points on average. One number for all sizes, as before, misses by 11.6. It folds 21
points too much to raises and 7 too much to all-in bets.

## The flop bet of today

A fold number means little without the bet it was counted on. CoinPoker's players of
2025 fold 44% on the flop, but 72% of the bets and raises they face there are of half
the pot or less. Their counts by size (`post_size` in [coinpoker](coinpoker),
2.7 million decisions) say which usual bet that 44% belongs to: 35 to 45% of the pot,
depending on how big the average bet of up to half the pot is (33 to 40%) and how many
of them are raises (5 to 15%), which the counts do not tell. With 60%, the bet of 2009,
the model folded about 30% to a third of the pot, and they fold 40%.

| CoinPoker, folds in percent | up to half the pot | up to the pot | more |
|---|---|---|---|
| Flop, counted | 40 | 54 | 64 |
| Flop, model with a usual bet of 60% | 30 | 45 | 61 |
| Flop, model with a usual bet of 40% | 39 | 55 | 70 |

(The model at 36%, 70% and 140% of the pot, one in ten a raise.) The same check gives
46 to 57% on the turn and 50 to 62% on the river, so those two stay. Ignition's counts
agree. A number read off a tracker today is of such bets too.

## Limits

- The hands are from 2009. The level of the folds differs by pool, which is what a
  profile's own numbers are for. How they follow the size is assumed to be alike.
  The counts of 2025 in [coinpoker](coinpoker) and [ignition](ignition) rise with
  the size too: to a bet or raise of up to half the pot, up to the pot and over it,
  CoinPoker's players fold 40, 54 and 64% on the flop, 41, 52 and 64% on the turn
  and 46, 58 and 69% on the river (`post_size`, 2.7 million decisions), Ignition's
  within 3 points of that. They do not tell raises and all-ins apart, so only
  the usual bet on the flop is taken from them.
- Bets of three times the pot and more are folded to less often than the model
  says, unless they are all-ins.
- Nothing here looks at the cards or the board.

## Running it

```bash
python tools/phh/bet_sizes.py path/poker-hand-histories.zip --filter _25NLH,_50NLH --procs 3 --out bet_sizes.json
python tools/phh/bet_sizes.py --report bet_sizes.json
```
