# GTOpen

**[gtopen.org](https://gtopen.org)**: a tour with pictures and a solved flop to try in your browser.

An open-source GTO solver for no-limit hold'em that runs on your own machine. It solves heads-up postflop trees exactly, with node locking, aggregate flop reports, turn and river reports and a view that shows why each hand bets. It solves preflop for 2 to 9 players with rake, antes, straddles and ICM, and it checks the hands you played against the solve. Player models built from online hand histories cover the exploitative side.

![Browse: the button's strategy on Q♠T♥6♥ after the big blind checks, with the popup of 75s showing how often each combo takes each action and its EV](docs/screenshots/browse.png)

## What it does

- **Heads-up postflop, solved to the river.** Start from the flop, turn or river. Discounted CFR over every combo, with exact card removal and no hand or board abstraction. Your bet-size menu is the only abstraction. Exploitability comes from a true best response and is shown as % of pot.
- **Preflop for 2 to 9 players.** Cash or tournament, with per-seat stacks and side pots, rake and cap under three rake rules, antes or a big blind ante, straddles from UTG, the button or any seat, splash pots, side games (stand-up, squid, seven-deuce, a prize for one seat), and your own open, 3-bet and 4-bet sizes by seat. Flops are not played out: heads-up flop leaves are priced by a net trained on exact flop solves.
- **Node locking.** Lock combos, a hand class or a whole range at any node. Then read the max-exploit best response at once, or re-solve so both players adjust around the lock.
- **The reason behind every bet.** For each hand that bets or raises, the EV it gains over checking or calling is split exactly into value, bluff, equity denial and building the pot for a draw, against its costs, with the opposing hands behind each part.
- **Player models.** Archetypes such as a nit or a calling station, measured Ignition and CoinPoker pools, or your own built from VPIP, PFR, 3-bet and fold-to-3-bet, with postflop c-bet, lead, stab and fold rates and a usual bet size. Solve the max exploit against them, or dial it back toward equilibrium when you are less sure of the read.
- **Aggregate reports.** One spot across 47, 95, 184 or all 1,755 strategically distinct flops, with strategy, EV, equity and EQR by flop, texture and hand class, the main points in words, the reasons behind the bets and an EV-maximising bet size search.
- **Turn and river reports.** One decision on every turn or river card, read from the solve you have open in seconds: which hands bet which cards and with what size, who keeps barreling, and why a hand bets one card and checks another.
- **Your own hands, checked.** Load a hand history file and every hand is checked against the solve: before the flop against your Preflop Lab game, after it on a flop solved for that hand with the bet sizes really used. The list shows what each decision cost in big blinds, worst first, and the mistakes are added up into leaks, tracker stats beside the solve's, preflop charts and a trend over time.
- **ICM.** Malmuth-Harville prize equity preflop and postflop, from a final table to a 1,000-player bubble.
- **3-way postflop (beta).** Three-player flop, turn and river spots with per-seat stacks, side pots and ICM, set up, solved and browsed on the same pages as heads-up spots.
- **4-way turns and rivers (beta).** Four-player spots with the same stacks, side pots, ICM and node locking, solved on the CPU. Flops work with short stacks and few bet sizes.

It runs in your browser from a local server, on an NVIDIA GPU (CUDA), on an AMD GPU (HIP) or on the CPU. On an RTX 3090 a 1.35M-node flop tree reaches 0.3% of pot in about 7 to 11 seconds ([benchmarks](docs/technical_reference.md#performance)).

## Get started

**[Download for Windows](https://github.com/MatthewPDingle/GTOpen/releases/latest/download/GTOpen-Setup.exe)** (Windows 10 or 11)  
**[Download for Mac](https://github.com/MatthewPDingle/GTOpen/releases/latest/download/GTOpen.dmg)** (macOS 13 or newer, Apple silicon or Intel)

There is a new version every week. To have every feature as soon as it is built, or to run GTOpen on Linux, [build it yourself](#build-it-yourself).

- **Windows.** Open the file. Windows may say that it does not know the publisher: click **More info**, then **Run anyway**. GTOpen solves on your NVIDIA card if it has a driver from 2025 or newer, and on the processor if you have none. To solve on an [AMD card](docs/amd-cards.md), build it yourself for now.
- **Mac.** Open the file and drag GTOpen onto Applications, then open it there. The first time, macOS says it cannot check the app: click **Done**, go to **System Settings, Privacy & Security**, scroll down and click **Open Anyway**. Solves run on the processor.

GTOpen opens in your browser and goes on running when you close the page, so a solve is not lost. To quit it, right-click its icon beside the clock (Windows, it can be behind the small arrow there) or in the Dock (Mac).

### Build it yourself

This gives you every change on the day it is made.

Install [Rust](https://www.rust-lang.org/tools/install) (1.98 or newer; `rustup update` brings an older install up to date) and Git, then get the code:

```sh
git clone --filter=blob:none https://github.com/MatthewPDingle/GTOpen.git
cd GTOpen
```

`--filter=blob:none` leaves out old versions of the files, which the app does not need: the download is about 80 MB instead of more than 1 GB, and later updates bring only what is new. If an earlier copy stopped on Windows with "Filename too long", see [Filename too long](docs/windows_updates.md#filename-too-long).

#### Windows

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

An AMD card needs nothing but its newest driver: the launcher finds it and builds GTOpen for it. So far a Radeon RX 9070 XT, an RX 6800 XT, an RX 6800, an RX 5700 XT and, on Linux, an RX 9070 and an RX 6800S have been tried; the first is about as fast as an RTX 3090 on a two-player flop. [More on AMD cards](docs/amd-cards.md).

#### Linux / WSL

Install a C/C++ build toolchain, then run:

```sh
./start.sh
```

Open **http://127.0.0.1:3737** in your browser. The launcher builds for the GPU when it finds NVIDIA support or AMD's ROCm ([where it looks](docs/amd-cards.md#on-linux)), and for the CPU otherwise. To use an NVIDIA GPU without a full CUDA toolkit:

```sh
python3 -m pip install --target ~/.local/cuda-nvrtc nvidia-cuda-nvrtc-cu12
./start.sh
```

For a manual CPU build, run `cargo build --release -p server`, then `./target/release/gto-server` from the repository root. The build is made for the processor of the computer that builds it, so build GTOpen on the computer that will run it.

#### macOS

Follow the Linux steps. On Apple silicon (M1 or newer, macOS 13 or newer) `./start.sh` builds GTOpen so that it solves two-player turns and flops on the Mac's own GPU; everything else, and an Intel Mac, solves on the CPU. [What runs where](docs/metal.md).

### Memory

Big trees need a lot of memory. The app shows the RAM and GPU memory a tree needs before you build it. A preflop game or a postflop tree too big for the GPU in one piece is solved on the GPU in less memory, to the same accuracy, and anything that still does not fit solves on the CPU. GTOpen picks the method by itself; there is nothing to set.

### On your phone

Your PC does the solving and your phone is the screen: its browser opens the GTOpen that runs on your PC, with the same solve and the same saves. The pages fit a phone, and a solve goes on when you lock it.

GTOpen has no sign-in of its own, so reach it through a private tunnel that asks for one. [Microsoft dev tunnels](https://learn.microsoft.com/en-us/azure/developer/dev-tunnels/get-started) work well: they need a Microsoft or GitHub account and no change to your router. Set one up once on the PC, one line at a time (on Linux and macOS only the install line differs, see the link):

```powershell
winget install Microsoft.devtunnel
devtunnel user login
devtunnel create
devtunnel port create -p 3737
```

If `devtunnel` is not found after the install, open a new terminal. From then on, start GTOpen and run:

```powershell
devtunnel host
```

Open the `devtunnels.ms` address it prints on your phone, sign in with the same account and bookmark it. The address stays the same unless you leave the tunnel unused for 30 days. The PC has to stay awake, with GTOpen and `devtunnel host` running.

**Keep it private.** Never add `--allow-anonymous`: anyone with the address could then run solves on your PC and change your saves.

**Or have your AI agent set it up.** One that can run commands on your PC, such as Claude Code or Codex, can do all of this; you only sign in yourself. For example:

> Set up a private Microsoft dev tunnel to GTOpen on port 3737, as "On your phone" in GTOpen's README describes. Only my account may open it, no anonymous access. Start GTOpen and the tunnel when I sign in to this PC, and give me the address for my phone.

### Ask your AI agent

An AI agent that can run commands on your computer, such as Claude Code or Codex, can use GTOpen for you. You ask in your own words, it sets up the spot, solves it and explains the answer, and gives you a link to the same spot in the app.

It learns how from the [GTOpen skill](skills/gtopen/SKILL.md), a short guide that comes with GTOpen. Give it the skill once:

> Install the GTOpen skill for all my projects. It is the folder skills/gtopen in https://github.com/MatthewPDingle/GTOpen, with everything in it.

(By hand: copy that folder to `~/.claude/skills/` for Claude Code or `~/.agents/skills/` for Codex.) Then open GTOpen and ask, for example:

- "I open the button to 2.5 bb, the big blind calls, 100 bb deep. The flop is Q♠ 8♥ 4♦ and they check. What do I do with A♥ Q♦, and why?"
- "This player calls far too much. What do I change on the button?"
- "Go through the last session I checked in My Hands. What are my three biggest leaks?"

The agent works in the GTOpen you have open. It should ask before it replaces a spot you are working on, so save what you want to keep. Your solves stay on your computer, but what the agent reads, your hands included, goes to the company behind it. A chat in the browser cannot reach GTOpen, because it cannot run anything on your computer.

## A tour of the app

The tabs run left to right in study order. Start at Setup/Solve Postflop if you already have ranges; the Preflop Lab is optional.

### 0 · Preflop Lab

Build a 2 to 9 handed game and solve it, then click through the action to read each seat's range at every decision.

![Preflop Lab: the big blind's defence against a button open in a 6-max cash game, with the mix of A5o in the tip](docs/screenshots/preflop.png)

- **Tree.** Several open sizes, 3-bet and 4-bet multipliers by seat, separate out-of-position sizes, limps and cold calls by seat, a raise cap and an optional all-in at every decision. Sizes can follow the action: more over limpers, the callers' money added to a squeeze.
- **Game.** Equal or per-seat stacks with side pots, a per-seat or big blind ante, a straddle (UTG, double or triple, button, any seat), a splash pot, a side game (stand-up, squid, seven-deuce, or a prize for one seat), or a built-in scenario, with CoinPoker's six-max tables from NL2 to NL500 among them.
- **Rake.** Percent and cap in bb, and a rake type: No Flop, No Drop, every pot raked, or GG Network's rule, where a pot that ends before the flop is raked once there has been a 3-bet.
- **ICM.** Tick **tournament payouts (ICM)** and pick a stage, or enter your own payouts and the stacks at other tables. Knockout, progressive and mystery bounties count too, with each player's own bounty if you know it, before and after the flop.
- **Node locking.** Fix what a player does at one decision, for the whole range or for hands you pick in the chart, and re-solve. The strip above the chart shows every action before and after.
- **Exploits.** Give a seat a player model and re-solve for the max exploit. With a hero seat chosen, the **trust** slider runs from full exploit to equilibrium (Restricted Nash Response).
- **Accuracy.** Each seat's best-response gap is shown in bb while the game solves. On an RTX 5090 the six-max 100 bb game in the picture reaches a gap of 0.005 bb in 23 seconds.
- **To postflop.** At a flop with two or three players, **Send to postflop setup** carries the ranges, pot, stacks, rake and payouts over.

### 1 · Setup/Solve Postflop

Paint the ranges or paste them as text (`AA,KQs:0.5,A5s-A2s,AhKh`, or as copied from most other poker tools), or load them from a Preflop Lab spot. A whole tree from another solver, saved as text, opens too, bet sizes included. Undo (Ctrl+Z) takes back each change of a range, also when a spot you opened replaced it. Pick a flop, turn or river board, then set the pot, effective stack, rake and cap. The **Players** switch at the top right chooses a heads-up, three-player or four-player spot.

![Setup/Solve Postflop: ranges, board, pot, bet sizes and the solve on one page](docs/screenshots/setup-solve.png)

- **Sizes** are per player and per street: bets as % of pot, raises as % of pot or a multiple, a geometric size (the same share of the pot on every street that is left, all-in on the river), donk bets for the out-of-position player, an all-in threshold and an optional all-in everywhere.
- **Solve** runs to an exploitability target in % of pot (0.3 by default) and plots the convergence. Solves can be stopped, resumed and saved.
- **Three players (beta).** One range and one stack per seat, side pots and ICM, a raise cap, and bet and raise sizes that the three seats share or that each seat has for itself. The solve runs on the GPU when the tree fits, a part at a time when it nearly fits, and on the CPU otherwise.
- **Four players (beta).** The same form with a fourth range and stack, solved on an NVIDIA graphics card where that is faster, otherwise on the CPU. Rivers take seconds and turns seconds to minutes. A flop grows quickly with the stacks and the number of sizes: the page shows the memory it needs before you solve.

![Setup/Solve Postflop with Players on 3: three ranges, a stack per seat and one size menu](docs/screenshots/three-way.png)

### 2 · Browse Postflop

Walk any line of the solved tree, including lines the solution does not take, and any turn or river card.

- **Views.** Strategy, EV or equity for the whole range, and each action's frequency and EV per combo. Compare equity with EV to see which hands over-realize or under-realize.
- **Range against range.** An equity distribution graph for nut advantage, a COMPARE tab with both ranges' combos, EV, equity, EQR and equity buckets side by side, and each card's blocker effect on the strategy.
- **Filters.** Narrow the grid to made-hand and draw classes or one suit.
- **Best size.** A search for the EV-maximising single bet size on the current board.
- **Solve further.** See how far off the play is at any point of a two-player spot, and solve on from there to about 0.05% of the pot. Rare lines, which a solve hardly works on, come out as exact as the common ones.
- **Other bet sizes.** With two or three players, try other sizes at one decision and see which earns more. SHOW opens a result on the same page, with its hands and the streets after it. The ranges stay as they arrived in the solve. Keep the bet leading to a manual lock in each menu. A player model answers each size at its price.
- **Keys.** The keys of Practice walk the line: F folds, C checks or calls, R bets or raises (1, 2 and 3 where there are several sizes), A goes all-in, ← and → go along it. + and − put another turn or river card under the same line, so one press shows how the play changes with the card.
- **Tips.** Point at a hand for its combos, each with how often it takes every action and the EV. Most numbers in the app carry a tip like it. On a phone, tap the hand or the number.

![Browse Postflop, COMPARE tab: both ranges side by side with combos, EV, equity, EQR and equity buckets. The pointer is on the 0 to 25% bucket, so the grid shows the button's hands in it](docs/screenshots/compare.png)

**Why a hand bets.** The **WHY** view, after EXPLOIT, takes the EV a hand gains by betting instead of checking and splits it by the villain hands it comes from. The gains: **value** (worse hands call or raise), **bluff** (better hands fold), **bluffs later** (better hands call and fold to a later bet), **equity denial** (worse hands fold their equity instead of seeing a free card), **draw** or **improves** (better hands call, and the pot is bigger for when the hand gets there), **loses less** (better hands call or raise, and it costs less than checking would) and **takes the chop** (the same hand folds its half of the pot). On top of the split every betting hand is named as a value bet, equity denial, bluff, semi-bluff or block bet. Four costs: action lost from hands that fold but would have paid after a check, paying off better hands, calls from worse hands that still cost it in the bigger pot on later streets, and getting raised. Which hands a line names follows the cards on the board and what they really do: a hand that can never catch up with quads is not told that it improves against them, and where only part of a kind folds the line says "most", "half" or "some". The last line sums up what the villain does and how much of what stays in the hand is ahead of.

- **Exact.** The parts are computed from the solved strategies of both players and sum to the hand's bet EV minus its check EV, later streets included. Nothing is inferred from hand strength. On a range bet, where the check is hardly ever played and so was never solved, WHY first solves the check line itself on a private copy, leaving the solve as it is.
- **Grid.** The colored part of each hand is how often it bets, colored by its reasons, with the main one named. Hover a hand for each gain and cost in chips and the villain hands behind it: "called by top pair", "raised by sets".
- **WHY tab.** One line per hand class (sets, overpairs, top pair, draws, ace high) tells the story of the betting range, under a bar for all the bets together. Each line also filters the grid, as a row of the FILTERS tab does.
- **Sizes and raises.** With several bet sizes it explains the one used most; click another size's tile for that one. Facing a bet it explains the raise against the call.
- **Speed.** A flop takes a few seconds on the CPU, turns and rivers less, and a spot you come back to is instant. A range bet takes longer the first time, while its check line is solved.

![Browse Postflop, WHY view: what each of the button's hands gains by betting after the big blind checks, the story by hand class, and the popup of 54s with its gains, costs and a line per combo](docs/screenshots/why.png)

**Three- and four-player spots (beta)** use the same page: strategy, EV, equity and the equity graph for every range, the per-combo tiles, filters and blockers, node locking (the whole range or single hands), and **Exploit** as one seat's best response to all the others. With three players, **Why** splits what a bet earns more than a check by what the other two do after it: both fold, one stays in, or both do. For each it shows how often it happens, what the bet and the check make then, and what the others mostly have. The parts add up to the difference between the hand's two EVs, as with two players. Other bet sizes, the turn and river reports and the flop reports work with three players too. Best size is heads-up only for now, and four players have no Why, other bet sizes, or reports yet.

![Browse Postflop: a solved three-player turn spot, the button to act after two checks](docs/screenshots/three-way-browse.png)

**Node locking.** Pick combos in the grid, use the hands your filters show, or leave it on the whole range. Type the frequencies and press **Lock**. For a range-level lock, choose how the frequency is spread over hands: scaled evenly, least EV loss, or least exploitable. **Exploit** shows the best response to the opponent as locked, with no solve. **Re-solve** finds the equilibrium of the locked game. **LOCKS ON / OFF** then swaps the whole page between that and the play from before your locks, and with ON the old percentages and EVs stand beside the new ones. A player model can also be locked onto every one of a seat's postflop decisions.

![Browse Postflop: the button is locked to a 100% small c-bet, and the big blind's response after a re-solve, with J9s picked for the next lock](docs/screenshots/locking.png)

### 3 · Postflop Reports

Solve the setup across a 47, 95, 184 or 1,755 flop subset and read strategy, EV, equity and EQR at any node of the line, grouped by flop, high card, texture or hand class.

![Postflop Reports: the small blind's strategy in a 3-bet pot on 47 flops, with the main points in words on top](docs/screenshots/reports.png)

- **In short.** A block on top says the report's main points in words at the node you are reading: how often the player bets and with which size, the kinds of flop where the big bet and the check are used most, the hand classes they come from, and the flops that play unlike the rest.
- **Why.** Tick **Explain the bets (WHY)** and the report runs Browse's WHY on every flop, added up by kind of flop and by hand class.
- **Turn cards** reads a turn decision by what the card did to the flop (overcard, pairs the board, flush card, straight card, blank), over all flops of the report.
- **Compare** puts two reports side by side at the same node, for example two size menus or two rake structures.
- **Against a player model** runs the report against a player model, with the same trust dial.
- **Find the best bet size** finds the best single size on each flop, marks the sizes the solves cannot separate, and shows the EV given up by always using one size.
- **As CSV.** Save the flops or the hand classes at the node you are reading for a spreadsheet, every exact hand at the first decisions of the flop, or an aggregation table.
- **Queue.** One report runs at a time. More can be added while it runs, and the form says about how long a new one will take and warns when some of its flops do not fit on the graphics card.

![Postflop Reports, Why view: what the bets gain and cost by hand class over the 47 flops](docs/screenshots/reports-why.png)

**Turn and river reports.** Where Browse asks for the next card, **TURN REPORT** or **RIVER REPORT** opens that decision on every card that can come. It is read from the solve you have open in a few seconds, and nothing is solved again. It works for two and three players.

- **Chart.** One bar per card, grouped by kind of card (overcard, high card, blank, straight card, flush card, pairs the board), by rank or by suit, as strategy, EV, equity or EQR.
- **Grids.** One hand grid per kind of card side by side, colored by strategy, by the change from the average card, by kind of bet (the WHY colors) or by EV, with a hand-class filter panel like Browse's.
- **Barrel paths.** One hand class, or one hand down to the exact combo, street by street: how often it bet the flop, bets again on each kind of turn, and fires a third time on each kind of river.
- **Best size.** The size picked on each card and by which hands, and a search over sizes that are not in the solve.
- **Compare.** Two kinds of card for one hand class, with only the reasons that change between them.

![Turn report: the button's play on all 49 turn cards after its small flop bet is called, grouped by what the card does to the board, with the A♥ in the tip](docs/screenshots/turn-report.png)

### 4 · My Hands

Drop a hand history file on the tab, open the game you play in the Preflop Lab, and press CHECK. Each hand is walked down that game before the flop. A hand that two players take to the flop then gets its own flop solve, with the two ranges that reach it, the real pot and stacks, and the bet sizes really used.

![My Hands: a checked session of 1,200 hands, the ones that cost most on top, with the solve's play for one of them in the tip](docs/screenshots/my-hands.png)

- **Worst first.** One line per hand: your cards, the spot, your costliest decision, what the solve does there with your exact cards, and the big blinds it cost. On top, in words: what you gave up per 100 hands and the one mistake that costs most.
- **Live hands.** No file needed: ENTER A LIVE HAND opens a table you click. Seat, cards, each action, the board, in dollars or big blinds, with straddles and odd stacks, on the desktop or on a phone at the table. The hand is checked like any other.
- **Tournaments.** Drop a tournament file and open a game with about the same stacks: the hands near that depth are checked, with your payouts counted before and after the flop. Near the money the other stacks at the table have to be alike too, because they change what your chips are worth. The rest say why they were left out. A knockout tournament needs a game with bounties, and uses each player's own where the file has them.
- **Leaks.** Your mistakes added up by habit, costliest first: "BB against a BTN open: you fold too often", with how often you do it, how often the solve does with the same cards, and what it cost. Group them by spot, street, line or what you held, and click one to see its hands.
- **You vs the solve.** The numbers a tracker shows (VPIP, PFR, 3-bet, c-bet, fold to a river bet and more), each beside how often the solve does it with the same cards in the same spots, and what the gap cost you.
- **Preflop chart.** For a seat and a spot, the chart of what you did beside the solve's with the same cards, the hands you keep getting wrong framed, and the differences added up in words with their cost.
- **Over time.** What your mistakes cost per 100 hands by sitting, week or month, and each of your biggest leaks then and now: getting fixed, getting worse or no change.
- **Opponents.** The same numbers for everybody you played against, beside yours, and how they fold to small, middle and big bets. One button turns them into a player model for the Preflop Lab, so you can solve against the pool you really play in. Works on any file, checked or not.
![My Hands, LEAKS: mistakes added up by habit, costliest first](docs/screenshots/my-hands-leaks.png)

![My Hands, PREFLOP CHART: what the big blind did against an open beside the solve's play with the same cards](docs/screenshots/my-hands-chart.png)

- **Filters.** Narrow the list, the leaks, the numbers and the charts by date, kind of spot (the pot before the flop, your part in it, players on the flop), seat, the street of your costliest decision, hole cards and big blinds lost.
- **Tags and notes.** Put a color tag and your own note on any hand from the list, and filter by them.
- **A replay of every hand.** Click a hand and a table plays it back from the deal, with your seat marked green, yellow or red by what the play cost. Step through it with the arrow keys, or jump to the next mistake. The last step shows how the hand ended: who took the pot, the cards that were shown, and what you won or lost.
- **WHY, for your own cards.** At each decision after the flop the replay compares your action with every other choice the solve has there: a call with a fold, a bet with a check, a raise with a call, one bet size with another. Each comparison lists what the bigger action gains and what it costs, in big blinds, and which hands of the other player each part comes from. Where your play lost chips the solve's best action comes first, so a call that should have been a fold opens with why the fold is better. On a flop that three players saw it goes by what the other two do after your action, as in Browse: how often both fold, one stays in or both do, and what each action makes then.
- **SIZES, on the river.** Wherever you could bet, the river is solved again once per bet size, from 25% of the pot to all-in with your own size among them. You see what each size would have earned with your cards, which kinds of hand fold and call against it, what it earns as the one size of your whole range, and a chart of which of your hands like which size. On a flop that three players saw it is there once one of them has folded.
- **Street by street.** Under the table, every decision you made beside the solve's mix for your cards. **Open in Browse** solves that flop again with the hand's own bet sizes and the common ones beside them, and opens it at your decision with your hand picked.
- **Big files.** The flops are solved quickest first, on the GPU only if you say so, and a check can be stopped and picked up again. Drop a newer export of the same tables and only the hands you did not have yet are read in.
- **Only solved play is judged.** Three or more players on the flop are checked before the flop only, and a line the solve never plays is checked up to where it leaves the solve. A grey tag says which.

![My Hands: aces played back at a river shove that cost 7.7 bb, with the solve's play for the cards and why the bet loses to a check](docs/screenshots/my-hands-replay.png)

It reads the files as your poker site writes them: PokerStars, GGPoker, CoinPoker, Winamax, Betclic, Ignition, Bovada, Bodog, 888poker, partypoker, ACR and the iPoker rooms, and the PokerStars-style text most converters write. A hand whose chips do not add up is listed but not checked. Your hands stay on your computer and no player names are kept.

### 5 · Practice

The table is dealt, you act, and the solve's answer comes after you do: its mix with your cards, what each action gives up, ODDS and WHY, laid out as in the replay of My Hands.

- **Your leaks.** Decisions from hands you played, dealt again as they were at the table. A round takes one leak or a mix of all of them, and mixes the mistakes with decisions you got right, so the spot alone does not give the answer away.
- **After the flop.** Whole hands from the flop, turn or river on, against the other seat of a postflop solve. The solve acts at its own frequencies with its own cards, and each of your decisions is priced as it comes. Play the solve you have open, or a new flop every hand: for the spot you have open or for any two-player line of the game in the Preflop Lab, with the next flop solved while you play. Without a graphics card a flop can take minutes, and hands then stay on one until the next is ready. An open solve of three players is played on its own board: you play one seat and the solve plays the other two. On the first street of a very big spot your answer is judged by how often the solve makes the play, not by its price, and there is no WHY.
- **One decision, over and over.** Press **DRILL HERE** at a decision in Browse, with two players or three, and every hand is dealt right there, with cards as often as the solve brings them.
- **Before the flop.** Single decisions from the game in the Preflop Lab, by seat and by spot.
- **Close ones.** Deals only cards whose two best actions are nearly equal in EV.
- **How it went.** The share played as the solve, the big blinds given up beside what the same hands cost at the table, and the misses, which can be dealt again on their own.
- **What has no price.** An action the range takes less than 5% of the time after the flop has no trained line behind it. Choosing one counts as a miss with no cost shown, and the hand ends there.
- **Read the player.** Needs no solve. You watch a stranger for 12, 25 or 60 hands at a live table and say which of [seven player types](docs/player_types.md) they are. The answer shows how likely each type is after exactly those hands, what gave the stranger away and what to do against them, and it prices a wrong read in bb/100.

*Screenshots are from version 1.50 (December 2026). The hands in the My Hands pictures are made up.*

## Accuracy and limits

- **Heads-up postflop is exact for the tree you give it.** The solution is an equilibrium of your ranges, sizes and rake, as close as the exploitability target you set. Use 0.2 to 0.3% of pot for serious study. Locks change the game being solved, so exploitability then measures the locked game.
- **Checked against other programs.** On nine rivers, turns and flops an independent open-source solver gets the same values, and the push-or-fold ranges match the published ones ([how, and the numbers](docs/checked_against.md)).
- **Preflop is a model, not a solve through the river.** It works on the 169 hand classes, with a correction for the cards each hand removes from the other ranges, and one for the cards of the players who folded. Heads-up flop leaves use learned values that depend on both ranges, the pot, the stack behind and the rake. Flops three players see use a second net trained on solved three-player flops (about 5% of the pot off per hand class against exact solves of real ranges, where showdown equity was off by 10 to 16%). Flops four or more players see are priced as showdown equity with no postflop play, so ranges that lead to them are the least reliable. All-ins of two and of three players are priced from every deal and board (of three to about a thousandth of the pot), those of four or more by an estimate. ICM games use the same nets, which learned from flops played for chips, with their answers turned into prize money. A triple straddle or a large splash pot (well over 10 bb) makes flop pots bigger than the ones the net was trained on, so read those results as rough.
- **Known preflop bias.** Flatting ranges against an open come out tighter than full-tree solutions. Treat close preflop decisions as close.
- **Low-frequency lines are not converged.** CFR weights a node by how often it is reached, so the ranges behind an action taken under 0.1% of the time mean nothing. The Preflop Lab marks these spots and shows how to study them.
- **Three or more players.** There is no guarantee of reaching a Nash equilibrium, and a multiway equilibrium is not unique. The best-response gap still measures how much each seat could gain by deviating.
- **Player models mix measurement and estimate.** The Evidence link in the Preflop Lab says which is which.

The engine, the preflop models and their validation are covered in the [technical reference](docs/technical_reference.md). Day-to-day detail is in [Using GTOpen](docs/using_gtopen.md).

## Save and update

Use the Save controls before you quit GTOpen. Everything you save is in one folder: postflop solves, preflop games, scenarios, player models and reports. In the installed app, right-click its icon beside the clock (Windows) or use the GTOpen menu (Mac) and pick **Open the folder with your saves**. A copy you built yourself keeps them in `saves/` inside the repository. To move from one to the other, copy the files across.

To update the installed app, quit it, then download and open the new version. The top bar says when there is one. Your saves stay as they are.

To update a copy you built, stop any running solve, save, and run `git pull`. Then close GTOpen and start it again so it rebuilds. The top bar shows "restart GTOpen" while the running app is older than the files. Windows details are in [Updating on Windows](docs/windows_updates.md).

A copy made with `git clone --depth 1`, as this page said in late December 2026, needs one more command before its next `git pull`: `git fetch --unshallow --filter=blob:none`. Without it an update can download the project's whole history, about 1 GB. If Git answers "--unshallow on a complete repository does not make sense", the copy needs nothing.

The version and its date show at the right end of the top bar. Click it for the [change log](CHANGELOG.md).

## Contribute compute

Have a computer that sits idle? GTOpen pools solves from many people to train the neural nets that make it faster and price its preflop spots. One command builds the solver, solves spots and uploads them to a [public dataset](https://huggingface.co/datasets/GTOpen/gtopen-leaf-values), credited to the name you choose. You need what GTOpen itself needs, plus Python and a free Hugging Face account. An NVIDIA card with 6 GB or more is best; without one the processor solves the smaller spots. [How to contribute](docs/contribute-compute.md).

**What we have.** About 390,000 solved flops. They taught the Preflop Lab what a flop is worth to every hand, with two players and with three.

**What we are solving now: turn spots.** Most of a flop solve goes into the turns and rivers below it. The next net should know what each hand is worth when the turn card lands, so a solve can stop there. The aim is flop solves many times faster that fit on small graphics cards. To learn it, the net needs turn spots solved to the river: half with random ranges, so it can cope with anything, and half with the ranges a real flop solve arrives with.

**First goal: 500,000 turn spots.** A first check comes at 50,000. Both charts here update by themselves:

[![Training data by type, with the first goal for each](https://raw.githubusercontent.com/MatthewPDingle/GTOpen/datagen-progress/types.svg)](docs/contribute-compute.md)

**Contributing already?** Update once: stop the generator, run `git pull` and start it again. Until then it keeps solving flops, which still count.

**No setup at all: share what you study.** Turn on **SHARE SOLVES** at the right of the top bar and the flops you solve with your Preflop Lab ranges are added to the same dataset just as you solved them, with nothing solved twice and no account or name needed. Only the flop, the ranges, the pot, the stacks, the rake, your bet sizes and the solved values are sent, never a hand history, your cards or a screen name. It is off until you turn it on. [What is shared and how it is checked](docs/contribute-compute.md#sharing-solves-from-the-app).

[![Training data over time, and what each batch was for](https://raw.githubusercontent.com/MatthewPDingle/GTOpen/datagen-progress/progress.svg)](docs/contribute-compute.md)

## More detail

| Topic | Guide |
| --- | --- |
| Using the app | [Using GTOpen](docs/using_gtopen.md) · [Straddles](docs/straddles.md) · [Updating on Windows](docs/windows_updates.md) · [Change log](CHANGELOG.md) |
| Player models | [Player types](docs/player_types.md) · [Folds by bet size](docs/bet_sizes.md) and [by raise size](docs/raise_sizes.md) · [Ignition](docs/ignition_models.md) · [CoinPoker](docs/coinpoker_models.md) · [Evidence labels](docs/model_evidence.md) · [Raise corrections](docs/raise_corrections.md) · [Answers that follow the whole spot](docs/spot_rule.md) |
| How it works | [Engine, settings, CLI and API](docs/technical_reference.md) · [Driving the solver from a script](docs/upi.md) · [Preflop values and rake](docs/preflop_balanced_model.md) · [Raise sizing](docs/preflop_action_sizing.md) |
| With an AI agent | [The GTOpen skill](skills/gtopen/SKILL.md) |
| Running studies | [Overnight reports](docs/overnight_reports.md) · [Contribute compute](docs/contribute-compute.md) |
| Development and research | [Notes for developers](docs/development.md) |

The code is in `crates/solver` (the Rust engine), `crates/server` (the local server and API) and `web` (the browser page, no build step).

## License

GTOpen is licensed under the [Apache License 2.0](LICENSE). The community training dataset is published separately under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
