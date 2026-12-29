# Driving the solver from a script

`solve-cli upi` takes one command a line on stdin and answers on stdout, so any
language that can start a program can build a tree, solve it and read it. The
commands follow PioSOLVER's text interface (UPI). It solves spots for two or
three players from the flop, turn or river on. In a build for a graphics card
it uses the card by itself when there is one, the tree fits and the card is
usually faster than the processor; small spots, three players with few hands
each, two-player `pcfr+` and trees that do not fit stay on the processor.

```bash
cargo build --release -p solver                  # CPU only: target/release/solve-cli
cargo build --release -p solver --features gpu   # also uses an NVIDIA GPU automatically
cargo build --release -p solver --features rocm  # also uses an AMD GPU automatically
./target/release/solve-cli upi                   # --f32 for full precision, up to twice the memory
```

## Replies

- Every reply ends with a line `END`. `set_end_string` changes that marker.
- Commands named `show_...` and `calc_...` print what they were asked for. All
  others end their reply with `<command> ok!`.
- A command that fails answers one line, `ERROR: <reason>`, and changes nothing.
  The session goes on.
- Blank lines and lines that start with `#` get no reply. Text is UTF-8.
- Nothing is printed between replies, also not while a solve is running. Notes,
  for example that a solve waits for the graphics card or has no room there, go
  to stderr.
- When stdin ends, a running solve is stopped and the program exits with code 0.

## An example

```text
set_board Ks 7s 2d
set_pot 0 0 60
set_eff_stack 200
set_range OOP AA,KK:0.5,AKs,QJs,87s
set_range IP QQ,JJ,KQs,A7s,T9s
set_bet_sizes OOP flop bet 50%
set_bet_sizes IP flop bet 50%
set_bet_sizes IP flop raise 60%
set_bet_sizes OOP turn bet 75% a
set_accuracy 0.5%
build_tree
go
wait_for_solver
calc_results
show_children r:0
show_strategy r:0:c
calc_ev OOP r:0:b30:c:9d

# OOP never bets the flop: what does IP make of it?
lock_node r:0 1 0
go
wait_for_solver
calc_results
clear_locks
```

The same from Python, without the lock:

```python
import subprocess

solver = subprocess.Popen(["./target/release/solve-cli", "upi"], encoding="utf-8",
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE)

def ask(command):
    solver.stdin.write(command + "\n")
    solver.stdin.flush()
    reply = list(iter(lambda: solver.stdout.readline().rstrip("\n"), "END"))
    if reply and reply[0].startswith("ERROR"):
        raise RuntimeError(f"{command}: {reply[0]}")
    return reply

for command in ["set_board Ks7s2d", "set_pot 60", "set_eff_stack 200",
                "set_range OOP AA,KK:0.5,AKs,QJs,87s", "set_range IP QQ,JJ,KQs,A7s,T9s",
                "set_bet_sizes OOP flop bet 50%", "set_bet_sizes IP flop bet 50%",
                "set_accuracy 0.5%", "build_tree", "go", "wait_for_solver"]:
    ask(command)

hands = ask("show_hand_order")[0].split()
check, bet = [row.split() for row in ask("show_strategy r:0")]
print("AhKh bets", bet[hands.index("AhKh")])
ask("exit")
```

## The spot

These settings are for the next `build_tree`. A tree that is already built keeps
its own.

| Command | What it does |
| --- | --- |
| `set_players 2` or `set_players 3` | Number of players for the next `build_tree` (`2` by default). In three-player spots the seats in acting order are `OOP`, `MID` and `IP`. |
| `set_board Ks 7s 2d` | 3 to 5 cards, with spaces or without. |
| `set_pot 60`, `set_pot 20 20 20` or `set_pot 15 15 15 15` | The pot, or what each player put in plus dead money (`<oop> <ip> <dead>` for two players, `<oop> <mid> <ip> <dead>` for three). The numbers are added up, and the reply says `pot: 60`. A tree starts with nobody facing a bet, also if one of them put in more. |
| `set_eff_stack 200` or `set_eff_stack 40 80 120` | What each player still has behind. Three-player spots accept one equal stack or three individual stacks (`OOP`, `MID`, `IP`) for side pots. |
| `set_range OOP AA,KK:0.5,AKs` | For `OOP` or `IP` (and `MID` with three players): a range as the app writes it, or 1326 weights from 0 to 1 in the order of `show_hand_order`. |
| `set_bet_sizes OOP flop bet 33% 75 a` | For `OOP`, `IP` (and `MID` with three players), on the `flop`, `turn` or `river`, sizes to `bet`, `raise` or (two-player OOP turn/river only) `donk`: percent of the pot (the sign may be left out: `0.5` is half a percent), `a` for all-in, `a300` for all-in up to 300% of the pot, `e` for the same share of the pot on every street that is left (`2e`: over two streets, `e150`: at most 150% of the pot), and `2.5x` for a raise to 2.5 times the bet. `none` takes them away. In three-player trees every player leads with `bet`. |
| `set_max_raises 3` | Raises on one street (10 for two players and 2 for three if not set). |
| `set_allin_threshold 85%` | A bet or raise of this part of the player's remaining stack or more becomes all-in; 85% if not set. |
| `set_rake 5% 3` | Rake in percent of the pot and its cap in chips, 0 for no cap. |
| `set_storage i16` or `f32` | How the next tree is held: in 16 bits, or in full precision with up to twice the memory. |
| `build_tree` | Builds the tree and prints `nodes:` and `arena_mb:`. A tree that needs more than four fifths of the free memory, or more than 48 GB, is refused (`SOLVER_MEM_MB` sets another limit). |
| `free_tree` | Drops the tree and its memory. |

In `set_allin_threshold` and `set_rake` a number without `%` is a percentage if
it is above 1 and a fraction otherwise: `5%`, `5` and `0.05` are the same. The
reply says how it was read.

## Solving

| Command | What it does |
| --- | --- |
| `set_accuracy 0.3%` or `set_accuracy 0.2` | Where a solve ends: at an exploitability of 0.3% of the pot, or of 0.2 **chips**. 0.3% if not set; 0 to go on until a limit or `stop`. |
| `set_algorithm dcfr` | `dcfr`, `cfr+` or `pcfr+`, from the next solve on. |
| `set_threads 8` | Processor threads to use, 0 for the program's own choice. More than the processor has would only slow it down and are not taken; the reply says how many there are. |
| `go`, `go 200`, `go 30 seconds` | Starts to solve and answers at once. Ends at the accuracy, or after so many more `iterations` (`steps`), `seconds` or `minutes`. Waiting for a graphics card that another GTOpen solve is using does not count as time, nor does the check of an AMD card before the first solve on it. |
| `stop` | Ends the solve after the iteration it is in. |
| `wait_for_solver` | Waits until the solve has ended. No other command is read until then, also not `stop`: give `go` a limit if the accuracy may be out of reach. |
| `solve_sync 200` | `go` and `wait_for_solver` in one. |

`stop`, `wait_for_solver` and `solve_sync` print `iteration:`, `exploit_chips:`
and `exploit_pct:` (percent of the pot); rounding can leave them a hair below 0.
While a solve is running, only `stop`, `wait_for_solver`, `is_ready`,
`show_version`, `show_metadata`, `show_hand_order`, `set_end_string` and `exit`
are answered; any other command is an `ERROR`.

## Nodes

A node id is `r:0` and one step for each action and card on the way there, as in
`r:0:c:b30:c:9d`:

| Step | Meaning |
| --- | --- |
| `f` | fold |
| `c` | check or call |
| `b30` | a bet or a raise. The number is all the chips the player has put in since the root, this bet included: 45 on the turn after 30 on the flop is `b75`. It may be 0.005 off. |
| `a0`, `a1`, ... | the first action, the second, ... |
| `9d` or `c9d` | the card that is dealt |

| Command | What it prints |
| --- | --- |
| `show_node r:0` | Six lines: the id; `OOP_DEC`, `MID_DEC` (three players) or `IP_DEC` (that player acts), `SPLIT_NODE` (a card comes) or `END_NODE`; the board; the chips each player has put in since the root (`<oop> <ip> <pot>` or `<oop> <mid> <ip> <pot>`, whose sum is the current pot); the number of children; `flags:`, with `locked` at a locked node. |
| `show_children r:0` | For each child a line `child 0: Bet 30 (50%)`, or with the card, then the six lines of `show_node`. |
| `show_hand_order` | The 1326 hands in the order of every row below: `2d2c 2h2c 2h2d 2s2c ... AsAh`. |
| `show_strategy r:0` | One row for each action, in the order of the children: how often each hand takes it, from 0 to 1. |
| `show_range OOP r:0:c` | One row: how much of each hand gets there (`OOP`, `IP`, or `MID` in three-player trees). |
| `calc_ev OOP r:0:c` | Three rows: the EV of each hand, how much of the other range(s) it can meet there, and its equity. |
| `calc_results` | `OOP EV:`, `MID EV:` (three players) and `IP EV:` of the whole ranges at the root, `iteration:`, `exploit_chips:` and `exploit_pct:`. |

- EVs are in chips over giving up the pot, as in the app: a fold is 0 at every
  node, and without rake the players' EVs add up to the pot there. In
  three-player trees a player who has already folded has `nan` EV and equity on
  later nodes.
- So the EV of an action is the EV at its child less the chips it puts in: that
  of a bet of 30 at `r:0` is the EV at `r:0:b30` less 30.
- In a save with tournament prizes the EVs are what the prizes are worth in
  chips. There a fold is 0 too, but the rest of these two rules does not hold.
- A hand that is not in the range or holds a dealt card is 0 in a row, and `nan`
  as an EV or equity.
- The average of the EV row over the range needs the weights
  `show_range` x second row of `calc_ev`.

## Locks

| Command | What it does |
| --- | --- |
| `lock_node r:0` | Holds the node as it plays now. |
| `lock_node r:0 0.3 0.7` | One number for each action: the range as a whole plays 30/70, and hands that like an action more still take it more. |
| `set_strategy r:0 0.3 0.7` | Every hand plays 30/70. |
| `set_strategy r:0 <row> <row>` | A row of 1326 numbers for each action, as `show_strategy` prints them. |
| `set_strategy r:0 AA 0 1 AKs 0.5 0.5` | These hands, the others as they play now. |
| `unlock_node r:0` | Takes the lock off. |
| `clear_locks` | Takes all locks off. |

- The first five print `frequencies:`, how often the range now takes each
  action. After `lock_node` with numbers that can be less than was asked for: a
  hand that never folds cannot be made to fold that way, only with
  `set_strategy`. The last two print `removed:`, the number of locks.
- `set_strategy` locks the node too. The other nodes answer a lock after the
  next `go`. That solve starts from the old one, and with `dcfr` it counts its
  iterations on from 20 or less: `iteration:` can be lower than before.
- Where the board cannot tell two suits apart, hands that only differ in them
  must be locked alike; the `ERROR` names the missing one. So a lock on a turn
  or river card also holds on the cards that mirror it.

## Files and the session

| Command | What it does |
| --- | --- |
| `dump_tree spot.gto` | Saves the solve as the app does (shares to about a tenth of a percent; two-player or three-player). `dump_tree spot.gto full` keeps every number and takes 20 times the space or more. A file of that name is replaced. To open it in the app too, save two players as `saves/NAME.gto` and three as `saves/3way/NAME.gtomw` in GTOpen's folder. A path with spaces needs quotes around it. |
| `load_tree spot.gto` | Opens a two-player or three-player save of this program or of the app, with its settings and locks. The old tree stays until the new one is there: call `free_tree` first if memory is short. |
| `set_end_string DONE` | The line that ends each reply, this one included. |
| `is_ready` | Answers `is_ready ok!`. |
| `show_version` | The version of GTOpen, from the change log of the folder it was built in. |
| `show_metadata` | The settings, as commands that make them again, and the state of the tree as `#` lines. What a save of the app brought along and no command sets, such as tournament prizes, is a `#` line too: the next `build_tree` keeps it unless `set_players` switches between two and three players or a new session starts. A tree from an older version is marked as well, because `build_tree` may make another one. |
| `exit` or `quit` | Stops a running solve and ends the program. |

`SOLVER_STORAGE`, `SOLVER_ALGO`, `SOLVER_ISO` and `SOLVER_THREADS` set what a
session starts with, as for the rest of `solve-cli`. In builds for a graphics
card, `SOLVER_GPU=0` forces the processor, `SOLVER_GPU=1` tries the card even on
small spots, and `GTOPEN_GPU_TURN` controls sharing the card with other GTOpen
solves.

## Other than in PioSOLVER

There is no `add_line`: a tree comes from its bet sizes. `set_strategy` locks at
once, so a `lock_node` after it changes nothing. `go 200` counts from where the
solve is. Files are GTOpen saves, not `.cfr`.
