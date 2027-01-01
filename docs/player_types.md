# Player types: the scheme, the data behind it, and what each one costs you

September 2026: generated profiles now use separate limp-entry defenses and the
app defaults to adaptive large-bet responses. Historical results below used
fixed profiles and should not be read as current adaptive-model predictions.
See [the correction and its limits](preflop_modeling_fix.md).

*2026-09-06. Companion to `docs/preflop_modeling_research.md` (the dataset,
the pipeline, the validation against a commercial solver). This note answers three
questions Matthew asked: why were the archetype categories what they were,
how many categories does the data actually support, and which ones are worth
telling apart when the goal is exploiting live players.*

## 1. The scheme that ships

Seven preflop buckets on VPIP bands (14 / 24 / 48) and **one aggression
rule** you can read at the table — *aggressive = raises at least 60% of
the hands he plays* (50% in the 48+ band, where limping half the deck is
the whale's whole identity):

| type | VPIP | PFR | 3-bet | first-in: raise / limp | vs limpers: iso / limp behind | folds to a raise: cold / after limping | folds to 3-bet (as raiser) | c-bet F | folds to flop bet | players |
|---|---|---|---|---|---|---|---|---|---|---|
| Nit | 10.5 | 7.1 | 3.0 | 10 / 2 | 7 / 7 | 93 / 58 | 47 | 72 | 72 | 3,352 |
| Tight-passive | 18.8 | 7.1 | 2.2 | 10 / 10 | 7 / 21 | 87 / 58 | 50 | 67 | 64 | 4,147 |
| TAG | 18.3 | 13.9 | 4.7 | 20 / 1 | 15 / 9 | 87 / 62 | 56 | 68 | 64 | 4,475 |
| Loose-passive fish | 33.2 | 9.8 | 3.0 | 14 / 24 | 11 / 36 | 75 / 48 | 47 | 66 | 56 | 9,440 |
| LAG | 28.4 | 20.6 | 6.5 | 30 / 2 | 22 / 16 | 78 / 50 | 50 | 69 | 56 | 1,245 |
| Whale | 56.8 | 11.9 | 4.5 | 15 / 50 | 14 / 58 | 53 / 35 | 41 | 70 | 48 | 2,140 |
| Maniac | 56.9 | 33.4 | 10.3 | 47 / 17 | 38 / 32 | 51 / 42 | 35 | 69 | 45 | 141 |

All percentages; 25–50NL online cash, July 2009 (HandHQ via the U of
Toronto PHH dataset), every player with 300+ hands dealt to
three players or more, 6-max and full ring pooled (a type's numbers were within a couple of points across table
sizes). *Players* is the count in that bucket; by hands dealt the regs
weigh more and the whales less.

*Corrected on 2026-12-29.* Hands dealt to two players had been read with the two
blinds the wrong way round, so a big blind who checked counted as a limper and a
button who limped had done nothing. They also made up most of the maniac: 417 of
the 579 maniacs played mostly heads-up, where everybody raises far more hands.
The types are for tables of three or more, so they are now counted from those
hands only. The maniac had been raising 33% and limping 55% first in, the LAG 29
and 6%; the other types moved by 1.7 points at most
([old and new numbers](preflop_modeling_research.md#33-the-archetypes-that-ship)).
Sections 2 to 4 below were worked out before the correction.

### Fold to a 4-bet

How often a player who 3-bet or squeezed gives up when someone raises again.
Counted in two sets of real hands: 25–50NL of 2009 (HandHQ, 8.1 million hands)
and CoinPoker NL10–NL100 of 2025 (3.2 million).

| | Nit | Tight-passive | TAG | Loose-passive fish | LAG | Whale | Maniac |
|---|---|---|---|---|---|---|---|
| 2009 | 44% | 24% | 50% | 16% | 43% | 9% | 12% |
| spots | 329 | 312 | 1,541 | 623 | 345 | 221 | 58 |
| CoinPoker, all sizes to 25% of the stack | 23% | 24% | 51% | 17% | 45% | 10% | 17% |
| spots | 53 | 676 | 51,334 | 3,744 | 28,481 | 1,139 | 626 |

- **What counts:** three or more players at the table, 80bb or more in play, and
  a 4-bet of at least twice the 3-bet and at most a quarter of the stack.
  Bigger ones and all-ins get far more folds (57% and 71% at CoinPoker), and
  there the adaptive responses take over by default. In 2009 a third of the
  4-bets were less than twice the 3-bet; only 8% folded to those, they are
  left out, because the app's own games never make one.
- The `Data ·` types hold the numbers of 2009, their station and folder
  variants the number of the type. The [CoinPoker types](coinpoker_models.md)
  hold their own. The Ignition pool has none: its answers to a re-raise were
  measured hand by hand. The Nit / OMC template 3-bets 1% of hands and starts
  at 10%, which is a guess.
- **Which hands:** the ones that do best against the hands people 4-bet with
  stay. A nit keeps QQ+ and most AKs and gives up JJ and TT; the CoinPoker
  pool keeps AK, AQs and 88+, and gives up AQo, AJs and KQs. Known hole cards at Ignition say the same: AK goes
  on about nine times in ten. The strongest hands raise again, as often as the
  player 4-bets.
- The number is for a 4-bet to 2.5 times the 3-bet. A bigger one gets more folds, a
  smaller one fewer ([raise_sizes.md](raise_sizes.md)).
- An empty box answers a 4-bet as a 3-bet, hand edits included: the folds then
  follow "fold to 3-bet+". Zero means no folds at all. With a number, the same range also answers
  later raises. Saved players keep their ranges until they are generated again.
  The results below are older than this number.

Each type also ships with up to two **postflop modifiers**, split on the
one postflop stat with the most exploit value and the least preflop
predictability: `· station` folds to a flop bet under 45% of the time,
`· folder` over 65%. A station's numbers are its own measured subgroup —
stations are also a little looser preflop and fold less to 3-bets (a
TAG station folds 42% to 3-bets, a TAG folder 60%).

The folds to a flop bet are to the bets of 2009, about 60% of the pot on
average. The types in the app hold the folds to today's smaller flop bet, about
40% of the pot: 63% for the Nit, 46% for the LAG ([bet_sizes.md](bet_sizes.md)).

In the Preflop Lab these are the `Data · <type>` entries of the seat
dropdown. Every one carries the first-in and vs-limpers rates the engine
now uses for the entry buckets (a 17/12 TAG open-limps 1%, not the 5% that
VPIP − PFR implied), both fold-vs-raise numbers, size bands, and the
postflop block.

## 2. Why these cuts: what the data supports

Unsupervised clustering of 2,942 full-ring players with 1,500+ hands
(14.5M hands) on 11 preflop and postflop stats (`cluster_types.py`, in the
data folder):

- **Player stats are a continuum, not clusters.** K-means silhouette peaks
  at k=2 (tight vs loose, 0.25 on all features, 0.43 on VPIP/PFR alone)
  and is flat at ~0.12 from k=4 upward; GMM BIC keeps improving to k≈9
  without a knee. Any category count is a modelling choice.
- **The VPIP/PFR type explains preflop behaviour and almost nothing
  postflop.** Share of variance explained by the nine old bands: VPIP 0.89,
  open-limp 0.74, fold-vs-raise 0.72, PFR 0.41 — but fold-to-flop-bet 0.26,
  fold-to-turn-bet 0.21, c-bet 0.03, raise-vs-bet 0.05, fold-to-3-bet 0.03.
  Hence the separate postflop axis.
- **The 6-max / full-ring split was noise** (same type, same numbers ±2).
- **Survivorship caveat:** among 1,500+-hand players only 6% are loose.
  Your live pool by hands dealt is far looser, and the loose types are the
  ones worth exploiting; their numbers here come from the 300+-hand set.

So: cut for the two things categories are for. *Exploitation* — the
stats that change the max-exploit strategy are range width (VPIP), how he
enters (limp vs raise), what he does after limping when raised, fold to
3-bet, and fold to flop bet. *Learnability* — what you can observe in an
hour: how often he plays, whether he limps or raises, whether limps fold to
raises, and how he reacts to c-bets.

## 3. Reading players live: the cues that separate the buckets

1. **Does he limp first-in?** Regs (TAG, LAG, Nit) essentially never (1–2%).
   Tight-passives limp about as often as they raise; fish limp twice as
   often as they raise; whales limp half of everything.
2. **How often does he voluntarily play?** Under one hand in seven = nit;
   one in five = tight; one in three = loose; every other hand = whale /
   maniac.
3. **When he plays, is it a raise?** Raises most of what he plays =
   aggressive (TAG / LAG / maniac); limps or calls most of it = passive
   (tight-passive / fish / whale).
4. **What happens when his limp gets raised?** Regs and nits fold ~60%;
   fish fold about half; whales fold a third. The limper who "always sees
   the flop" is the whale, and he is the reason iso-raising limpers prints.
5. **Postflop modifier:** count his folds to flop c-bets over a session.
   Under half = station (bet for value thinner, bluff less); over two thirds
   = folder (c-bet everything, barrel when the turn misses him).

## 4. What each type costs you: the cross-exploit study

Method (`xev_study.py`): for each type A, every seat but the BTN plays the
measured type-A profile (position-aware), hero on the BTN solves its
maximum-exploit strategy (300 iterations, GPU); that strategy is then
frozen and evaluated against a table of every other type B. The loss of
using A's counter-strategy against type B is `EV[B][B] − EV[A][B]` in
bb/100. A GTO row (hero's strategy from an unruled equilibrium of the
same table) shows what exploiting gains over playing "correctly". Two
games: 8-max 150bb $2/2 (opens 7.5x/10x, limps, 10% rake capped 8.5bb)
and 8-max 200bb $2/5 (opens 3x/4x, 5% rake capped 2.2bb).

### 4.1 What the BTN makes against a table of each type (bb/100)

| | Nit | Tight-passive | TAG | Loose-passive fish | LAG | Whale | Maniac |
|---|---|---|---|---|---|---|---|
| **$2/2** GTO strategy | +14 | +14 | +18 | +15 | +20 | +19 | +22 |
| **$2/2** max-exploit | +77 | +69 | +95 | +56 | +61 | +99 | +81 |
| **$2/5** GTO strategy | +24 | +19 | +21 | +15 | +19 | +16 | +18 |
| **$2/5** max-exploit | +80 | +74 | +90 | +62 | +65 | +69 | +57 |

The equilibrium BTN already beats every measured type (they all bleed
preflop); knowing the type and exploiting it adds 40–80 bb/100 on top.
Hero's best-response gap was 0.000 on every ruled table, 0.001 on the
unruled one.

### 4.2 The cost of the wrong read (loss in bb/100)

Rows: the counter-strategy hero plays. Columns: what the table actually is.

**The maniac in these tables limps too much.** They were made with the numbers from
before the correction in section 1: first in this maniac raises 33% and limps 55%,
where the type now raises 47% and limps 17%. So the row and the column of the
maniac, here and in 4.1, are prices for a player who limps far more than a real
maniac does. The other types hardly moved. The study was not run again.

**8-max 150bb $2/2, 7.5x/10x opens, 10% rake**

| counter for → / table ↓ | Nit | Tight-passive | TAG | LP fish | LAG | Whale | Maniac |
|---|---|---|---|---|---|---|---|
| GTO | 63 | 54 | 78 | 41 | 41 | 80 | 59 |
| Nit | 0 | 126 | 194 | 187 | 270 | 287 | 461 |
| Tight-passive | 202 | 0 | 6 | 5 | 17 | 18 | 48 |
| TAG | 216 | 24 | 0 | 31 | 18 | 39 | 88 |
| Loose-passive fish | 203 | 4 | 12 | 0 | 9 | 6 | 38 |
| LAG | 237 | 40 | 23 | 16 | 0 | 12 | 22 |
| Whale | 227 | 42 | 57 | 7 | 17 | 0 | 32 |
| Maniac | 231 | 52 | 63 | 26 | 20 | 37 | 0 |

**8-max 200bb $2/5, 3x/4x opens, 5% rake**

| counter for → / table ↓ | Nit | Tight-passive | TAG | LP fish | LAG | Whale | Maniac |
|---|---|---|---|---|---|---|---|
| GTO | 57 | 56 | 69 | 46 | 46 | 53 | 39 |
| Nit | 0 | 55 | 87 | 82 | 116 | 110 | 184 |
| Tight-passive | 80 | 0 | 2 | 3 | 7 | 13 | 52 |
| TAG | 82 | 12 | 0 | 20 | 7 | 27 | 65 |
| Loose-passive fish | 80 | 2 | 5 | 0 | 5 | 5 | 45 |
| LAG | 83 | 10 | 5 | 12 | 0 | 9 | 32 |
| Whale | 111 | 34 | 42 | 10 | 14 | 0 | 29 |
| Maniac | 134 | 61 | 64 | 39 | 31 | 28 | 0 |

### 4.3 What it means for the number of categories

- **Nits are the must-identify type, in both directions.** Every other
  counter-strategy loses 80–460 bb/100 against a nit table (it keeps
  paying off raises that only ever come from premiums; the 10x opens at
  $2/2 double the damage), and the nit counter-strategy folds far too much
  against everyone else. One tight, big-raising, never-limping player at
  the table changes what you do more than any other read.
- **Maniacs are the second must-identify type.** Any other counter loses
  22–88 bb/100 against them ($2/2), and theirs loses 20–63 elsewhere.
- **The middle five collapse from the exploitation side.** The
  loose-passive-fish counter-strategy loses at most 12 bb/100 against
  tight-passives, TAGs, LAGs and whales at $2/2, and at most 5 at $2/5.
  The collapse is one-directional: the TAG and whale counters are fragile
  (24–57 bb/100 when the read is wrong), the fish counter is robust.
- **So three counter-strategies** — nit, fish (the default), maniac —
  get within ~12 bb/100 of perfect information on single-type tables; a
  fourth, TAG-tuned one is worth ~12 bb/100 more when the table really is
  all regs at $2/2. For *recognition*, keep all seven: whale vs
  tight-passive vs TAG changes where the money comes from (limp-raising,
  iso-raising, 3-betting) even when the counter-strategy is similar, and
  the seven are what the live cues in §3 actually distinguish.

Caveats: BTN only, tables of a single type, and the preflop model's EV
with calibrated postflop realization — the postflop modifiers do not enter
these numbers at all (that needs postflop solves, next). Profiles are
rigid rule-followers who never adapt, so the absolute EVs are ceilings;
the *relative* losses are the point. Mixed tables will be milder.

### 4.4 Next

1. Postflop cross-exploit: station vs folder through the report engine
   (c-bet / barrel / fold-to-bet), which is where the modifiers pay.
2. Mixed tables: your actual seat map (two fish, a nit, four TAGs) rather
   than seven copies of one type.
3. Done (2026-12-28): a live read-training drill built on §3's cues, READ
   THE PLAYER in the PRACTICE tab ([how it works](agents/practice.md#read-the-player)).
   It deals a stranger's hands by the types' own numbers and prices a wrong
   read by the $2/$5 table of §4.2, so a wrong nit read costs more than a
   wrong TAG read. After 25 hands the best guess is right 71% of the time,
   after 60 hands 87%. Still open: station or folder as a second question,
   and whole tables instead of one player.
