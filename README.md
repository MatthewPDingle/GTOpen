# GTOpen

An open-source GTO solver for no-limit hold'em that runs on your own machine. It solves heads-up postflop trees exactly, with node locking, aggregate flop reports and a view that shows why each hand bets, and solves preflop for 2 to 9 players with rake, antes, straddles and ICM. Player models built from online hand histories cover the exploitative side.

![Browse: the solved strategy for every hand on a flop, with each action's frequency and EV per combo](docs/screenshots/browse.png)

## What it does

- **Heads-up postflop, solved to the river.** Start from the flop, turn or river. Discounted CFR over every combo, with exact card removal and no hand or board abstraction. Your bet-size menu is the only abstraction. Exploitability comes from a true best response and is shown as % of pot.
- **Preflop for 2 to 9 players.** Cash or tournament, with per-seat stacks and side pots, rake and cap, antes or a big blind ante, straddles from UTG, the button or any seat, splash pots, and your own open, 3-bet and 4-bet sizes by seat. Flops are not played out: heads-up flop leaves are priced by a net trained on exact flop solves.
- **Node locking.** Lock combos, a hand class or a whole range at any node. Then read the max-exploit best response at once, or re-solve so both players adjust around the lock.
- **The reason behind every bet.** For each hand that bets or raises, the EV it gains over checking or calling is split exactly into value, bluff, equity denial and building the pot for a draw, against its costs, with the opposing hands behind each part.
- **Player models.** Archetypes such as a nit or a calling station, measured Ignition and CoinPoker pools, or your own built from VPIP, PFR, 3-bet and fold-to-3-bet, with postflop c-bet, lead, stab and fold rates and a usual bet size. Solve the max exploit against them, or dial it back toward equilibrium when you are less sure of the read.
- **Aggregate reports.** One spot across 47, 95, 184 or all 1,755 strategically distinct flops, with strategy, EV, equity and EQR by flop, texture and hand class, and an EV-maximising bet size search.
- **Your own hands, checked.** Load a hand history file and every hand is checked against the solve: before the flop against your Preflop Lab game, after it on a flop solved for that hand with the bet sizes really used. The list shows what each decision cost in big blinds, worst first.
- **ICM.** Malmuth-Harville prize equity preflop and postflop, from a final table to a 1,000-player bubble.
- **3-way postflop (beta).** Three-player flop, turn and river spots with per-seat stacks, side pots and ICM, set up, solved and browsed on the same pages as heads-up spots.

It runs in your browser from a local server, on an NVIDIA GPU (CUDA) or on the CPU. On an RTX 3090 a 1.35M-node flop tree reaches 0.3% of pot in about 7 to 11 seconds ([benchmarks](docs/technical_reference.md#performance)).

## Get started

Install [Rust](https://www.rust-lang.org/tools/install) (1.98 or newer; `rustup update` brings an older install up to date) and Git, then get the code:

```sh
git clone https://github.com/MatthewPDingle/GTOpen.git
cd GTOpen
```

### Windows

Use the Rust MSVC toolchain and install the **Desktop development with C++** workload from Visual Studio Build Tools. Then run:

```powershell
.\GTOpen.cmd
```

The launcher builds the app, starts it and opens your browser. The first build takes a few minutes. If GTOpen is already running, the launcher reopens it and keeps your sessions.

To solve on an NVIDIA GPU, install the CUDA runtime compiler once before launching (needs Python and an NVIDIA driver):

```powershell
python -m pip install --target .cuda-nvrtc nvidia-cuda-nvrtc-cu12
.\GTOpen.cmd
```

### Linux / WSL

Install a C/C++ build toolchain, then run:

```sh
./start.sh
```

Open **http://127.0.0.1:3737** in your browser. The launcher builds for the GPU when it finds NVIDIA support and for the CPU otherwise. To use the GPU without a full CUDA toolkit:

```sh
python3 -m pip install --target ~/.local/cuda-nvrtc nvidia-cuda-nvrtc-cu12
./start.sh
```

For a manual CPU build, run `cargo build --release -p server`, then `./target/release/gto-server` from the repository root.

### macOS (Apple silicon)

GTOpen is reported to work on Apple silicon Macs, but it has not been thoroughly tested there. Follow the Linux steps: `./start.sh` builds for the CPU, since GPU solving needs an NVIDIA card.

### Memory

Big trees need a lot of memory. The app shows the RAM and GPU memory a tree needs before you build it. A preflop game too big for the GPU in one piece is solved on the GPU a part at a time with the same result, and anything that still does not fit solves on the CPU.

## A tour of the app

The tabs run left to right in study order. Start at Setup/Solve Postflop if you already have ranges; the Preflop Lab is optional.

### 0 · Preflop Lab

Build a 2 to 9 handed game and solve it, then click through the action to read each seat's range at every decision.

![Preflop Lab: the big blind's defence against a button open in a 6-max cash game](docs/screenshots/preflop.png)

- **Tree.** Several open sizes, 3-bet and 4-bet multipliers by seat, separate out-of-position sizes, limps on or off, a raise cap and an optional all-in at every decision. Sizes can follow the action: more over limpers, the callers' money added to a squeeze.
- **Game.** Equal or per-seat stacks with side pots, rake and cap in bb, a per-seat or big blind ante, a straddle (UTG, double or triple, button, any seat), a splash pot, or a built-in scenario.
- **ICM.** Tick **tournament payouts (ICM)** and pick a stage, or enter your own payouts and the stacks at other tables.
- **Exploits.** Give a seat a player model and re-solve for the max exploit. With a hero seat chosen, the **trust** slider runs from full exploit to equilibrium (Restricted Nash Response).
- **Accuracy.** Each seat's best-response gap is shown in bb while the game solves.
- **To postflop.** At a flop with two or three players, **Send to postflop setup** carries the ranges, pot, stacks, rake and payouts over.

### 1 · Setup/Solve Postflop

Paint the ranges or paste them as text (`AA,KQs:0.5,A5s-A2s,AhKh`), or load them from a Preflop Lab spot. Pick a flop, turn or river board, then set the pot, effective stack, rake and cap. The **Players** switch at the top right chooses a heads-up or a three-player spot.

![Setup/Solve Postflop: ranges, board, pot, bet sizes and the solve on one page](docs/screenshots/setup-solve.png)

- **Sizes** are per player and per street: bets as % of pot, raises as % of pot or a multiple, donk bets for the out-of-position player, an all-in threshold and an optional all-in everywhere.
- **Solve** runs to an exploitability target in % of pot (0.3 by default) and plots the convergence. Solves can be stopped, resumed and saved.
- **Three players (beta).** One range and one stack per seat, side pots and ICM, a raise cap, and one bet menu and one raise menu shared by the three seats. The solve runs on the GPU when the tree fits, a part at a time when it nearly fits, and on the CPU otherwise.

![Setup/Solve Postflop with Players on 3: three ranges, a stack per seat and one size menu](docs/screenshots/three-way.png)

### 2 · Browse Postflop

Walk any line of the solved tree, including lines the solution does not take, and any turn or river card.

- **Views.** Strategy, EV or equity for the whole range, and each action's frequency and EV per combo. Compare equity with EV to see which hands over-realize or under-realize.
- **Range against range.** An equity distribution graph for nut advantage, a COMPARE tab with both ranges' combos, EV, equity, EQR and equity buckets side by side, and each card's blocker effect on the strategy.
- **Filters.** Narrow the grid to made-hand and draw classes or one suit.
- **Best size.** A search for the EV-maximising single bet size on the current board.

**Why a hand bets.** The **WHY** view, after EXPLOIT, takes the EV a hand gains by betting instead of checking and splits it by the villain hands it comes from. Four gains: **value** (worse hands call), **bluff** (better hands fold), **equity denial** (worse hands fold their equity instead of seeing a free card) and **draw / block** (better hands call and the bet still beats a check: a bigger pot for when a draw gets there, or a made hand losing less than it would after checking). On top of the split every betting hand is named as a value bet, equity denial, bluff, semi-bluff or block bet. Four costs: action lost from hands that fold but would have paid after a check, paying off better hands, calls from worse hands that still cost it in the bigger pot on later streets, and getting raised.

- **Exact.** The parts are computed from the solved strategies of both players and sum to the hand's bet EV minus its check EV, later streets included. Nothing is inferred from hand strength. On a range bet, where the check is hardly ever played and so was never solved, WHY first solves the check line itself on a private copy, leaving the solve as it is.
- **Grid.** The colored part of each hand is how often it bets, colored by its reasons, with the main one named. Hover a hand for each gain and cost in chips and the villain hands behind it: "called by top pair", "raised by sets".
- **WHY tab.** One line per hand class (sets, overpairs, top pair, draws, ace high) tells the story of the betting range, under a bar for all the bets together. Each line also filters the grid, as a row of the FILTERS tab does.
- **Sizes and raises.** With several bet sizes it explains the one used most; click another size's tile for that one. Facing a bet it explains the raise against the call.
- **Speed.** A flop takes a few seconds, turns and rivers less, and a spot you come back to is instant. A range bet takes longer the first time, while its check line is solved.

![Browse Postflop, WHY view: what each of the button's hands gains by betting after the big blind checks, and the story by hand class](docs/screenshots/why.png)

**Three-player spots (beta)** use the same page: strategy, EV, equity and the equity graph for all three ranges, the per-combo tiles, filters and blockers, and **Exploit** as one seat's best response to the other two. Node locking, best size, Why, the turn and river reports and Reports are heads-up only for now.

![Browse Postflop: a solved three-player turn spot](docs/screenshots/three-way-browse.png)

**Node locking.** Pick combos in the grid, use the hands your filters show, or leave it on the whole range. Type the frequencies and press **Lock**. For a range-level lock, choose how the frequency is spread over hands: scaled evenly, least EV loss, or least exploitable. **Exploit** shows the best response to the opponent as locked, with no solve. **Re-solve** finds the equilibrium of the locked game. A player model can also be locked onto every one of a seat's postflop decisions.

![Browse Postflop: the button is locked to a 100% small c-bet, and the big blind's response after a re-solve](docs/screenshots/locking.png)

### 3 · Postflop Reports

Solve the setup across a 47, 95, 184 or 1,755 flop subset and read strategy, EV, equity and EQR at any node of the line, grouped by flop, high card, texture or hand class.

![Postflop Reports: the small blind's strategy in a 3-bet pot on 47 flops](docs/screenshots/reports.png)

- **Compare** puts two reports side by side at the same node, for example two size menus or two rake structures.
- **Vs modeled villain** runs the report against a player model, with the same trust dial.
- **Best size sweep** finds the best single size on each flop, marks the sizes the solves cannot separate, and shows the EV given up by always using one size.

### 4 · My Hands

Drop a hand history file on the tab, open the game you play in the Preflop Lab, and press CHECK. Each hand is walked down that game before the flop. A hand that two players take to the flop then gets its own flop solve, with the two ranges that reach it, the real pot and stacks, and the bet sizes really used.

- **Worst first.** One line per hand: your cards, the spot, your costliest decision, what the solve does there with your exact cards, and the big blinds it cost. On top, in words: what you gave up per 100 hands and the one mistake that costs most.
- **Leaks.** Your mistakes added up by habit, costliest first: "BB against a BTN open: you fold too often", with how often you do it, how often the solve does with the same cards, and what it cost. Group them by spot, street, line or what you held, and click one to see its hands.
- **You vs the solve.** The numbers a tracker shows (VPIP, PFR, 3-bet, c-bet, fold to a river bet and more), each beside how often the solve does it with the same cards in the same spots, and what the gap cost you.
- **Preflop chart.** For a seat and a spot, the chart of what you did beside the solve's with the same cards, the hands you keep getting wrong framed, and the differences added up in words with their cost.
- **Over time.** What your mistakes cost per 100 hands by sitting, week or month, and each of your biggest leaks then and now: getting fixed, getting worse or no change.
- **Filters.** Narrow the list, the leaks, the numbers and the charts by date, kind of spot (the pot before the flop, your part in it, players on the flop), seat, the street of your costliest decision, hole cards and big blinds lost.
- **A replay of every hand.** Click a hand and a table plays it back from the deal, with your seat marked green, yellow or red by what the play cost. Step through it with the arrow keys, or jump to the next mistake. The last step shows how the hand ended: who took the pot, the cards that were shown, and what you won or lost.
- **WHY, for your own cards.** At each decision after the flop the replay lists what your bet gains and what it costs against a check, in big blinds, and which hands of the other player each part comes from. A mistake reads as the costs that outweigh the gains.
- **Street by street.** Under the table, every decision you made beside the solve's mix for your cards. **Open in Browse** solves that flop again and opens it at your decision with your hand picked.
- **Only solved play is judged.** Three or more players on the flop are checked before the flop only, and a line the solve never plays is checked up to where it leaves the solve. A grey tag says which.

The reader takes the PokerStars-style text most sites and converters write, and CoinPoker's own export. Your hands stay on your computer and no player names are kept.

*Screenshots are from version 1.17 (December 2026).*

## Accuracy and limits

- **Heads-up postflop is exact for the tree you give it.** The solution is an equilibrium of your ranges, sizes and rake, as close as the exploitability target you set. Use 0.2 to 0.3% of pot for serious study. Locks change the game being solved, so exploitability then measures the locked game.
- **Preflop is a model, not a solve through the river.** It works on the 169 hand classes, with a blocker correction for the cards each hand removes from the other ranges. Heads-up flop leaves use learned values that depend on both ranges, the pot, the stack behind and the rake. Multiway leaves are priced as showdown equity with no postflop play, so multiway ranges are the least reliable. ICM games use a simpler estimate without the net. A triple straddle or a large splash pot (well over 10 bb) makes flop pots bigger than the ones the net was trained on, so read those results as rough.
- **Known preflop bias.** Flatting ranges against an open come out tighter than full-tree solutions. Treat close preflop decisions as close.
- **Low-frequency lines are not converged.** CFR weights a node by how often it is reached, so the ranges behind an action taken under 0.1% of the time mean nothing. The Preflop Lab marks these spots and shows how to study them.
- **Three or more players.** There is no guarantee of reaching a Nash equilibrium, and a multiway equilibrium is not unique. The best-response gap still measures how much each seat could gain by deviating.
- **Player models mix measurement and estimate.** The Evidence link in the Preflop Lab says which is which.

The engine, the preflop models and their validation are covered in the [technical reference](docs/technical_reference.md). Day-to-day detail is in [Using GTOpen](docs/using_gtopen.md).

## Save and update

Use the Save controls before closing GTOpen. Everything is kept in the `saves/` folder inside the repository: postflop solves, preflop games, scenarios, player models and reports.

To update, stop any running solve, save, and run `git pull`. Then close GTOpen and start it again so it rebuilds. The header shows "restart GTOpen" while the running app is older than the files. Windows details are in [Updating on Windows](docs/windows_updates.md).

The version and its date show at the right end of the top bar. Click it for the [change log](CHANGELOG.md).

## Contribute compute

Have an NVIDIA GPU that sits idle? GTOpen pools flop solves to train the neural net behind the Preflop Lab's hand values. One command builds the solver, generates examples and uploads them to a public dataset, with credit to your GitHub login. [How to contribute](docs/contribute-compute.md).

You can also help just by studying. Turn on **SHARE SOLVES** at the right of the top bar and the flops you solve with your Preflop Lab ranges are added to the same dataset just as you solved them, with nothing solved twice and no account or name needed. Only the flop, the ranges, the pot, the stacks, the rake, your bet sizes and the solved values are sent, never a hand history, your cards or a screen name. It is off until you turn it on. [What is shared and how it is checked](docs/contribute-compute.md#sharing-solves-from-the-app).

[![Training data progress](https://raw.githubusercontent.com/MatthewPDingle/GTOpen/datagen-progress/progress.svg)](docs/contribute-compute.md)

## More detail

| Topic | Guide |
| --- | --- |
| Using the app | [Using GTOpen](docs/using_gtopen.md) · [Straddles](docs/straddles.md) · [Updating on Windows](docs/windows_updates.md) · [Change log](CHANGELOG.md) |
| Player models | [Player types](docs/player_types.md) · [Ignition](docs/ignition_models.md) · [CoinPoker](docs/coinpoker_models.md) · [Evidence labels](docs/model_evidence.md) · [Raise corrections](docs/raise_corrections.md) |
| How it works | [Engine, settings, CLI and API](docs/technical_reference.md) · [Preflop values and rake](docs/preflop_balanced_model.md) · [Raise sizing](docs/preflop_action_sizing.md) |
| Running studies | [Overnight reports](docs/overnight_reports.md) · [Contribute compute](docs/contribute-compute.md) |
| Development and research | [Notes for developers](docs/development.md) |

The code is in `crates/solver` (the Rust engine), `crates/server` (the local server and API) and `web` (the browser page, no build step).

## License

GTOpen is licensed under the [Apache License 2.0](LICENSE). The community training dataset is published separately under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
