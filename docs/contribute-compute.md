# Contribute compute: value-net training data

GTOpen pools computing time from many people to build a public dataset of
solved poker spots. Small neural nets learn from it what a hand is worth in
a spot, so that a solve does not have to play every spot out to the river.
One desktop cannot solve enough of them in reasonable time. Every computer
helps.

![Validated examples](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fhuggingface.co%2Fdatasets%2FGTOpen%2Fgtopen-leaf-values%2Fresolve%2Fmain%2Fprogress.json&query=%24.total_examples&label=validated%20examples&suffix=%20of%20900%2C000&color=2f81f7&cacheSeconds=600)

![Training data by type](https://raw.githubusercontent.com/MatthewPDingle/GTOpen/datagen-progress/types.svg)

![Training data progress](https://raw.githubusercontent.com/MatthewPDingle/GTOpen/datagen-progress/progress.svg)

[Contributors](https://github.com/MatthewPDingle/GTOpen/blob/datagen-progress/contributors.md) ·
[Dataset on Hugging Face](https://huggingface.co/datasets/GTOpen/gtopen-leaf-values) ·
the counts and both graphs update as soon as uploads are validated.

## What the pool is solving now

**Now: turn spots with two players** ([game mixes](#game-mixes) 5 and 6, from
27 December 2026). A flop solve spends nearly all of its time and memory on
the turns and rivers below the flop. The next net is meant to know what every
hand is worth the moment the turn is dealt, so that a solve can work out the
flop and stop there. That should make big solves many times faster and let
them fit small graphics cards. To learn it, the net needs a great many turn
spots that were solved to the end. How they are made is under
[Turn spots](#turn-spots).

**First goal: 500,000 turn spots.** Half have random ranges, half have ranges
that a real flop solve arrived at. At 50,000 a first net is trained and
checked against exact solves, which shows whether 500,000 is enough.

**Before: flops.** These are done, and the Preflop Lab uses what was learned
from them:

| From | What was solved | What it is for |
| --- | --- | --- |
| 6 Nov | Random ranges in a first set of games | The first check and leaf nets v1 and v2 |
| 16 Nov | Random ranges in common live and online games (mix 1) | Leaf net v3, the first learned flop values with live rake, straddles and deep stacks |
| 21 Nov | Half as mix 1, half spots from GTOpen's own preflop solves (mixes 2 and 3) | Leaf net v4: what the hands just outside each range are worth. Target of 15,000 reached |
| 26 Nov | Three-player flops (mix 4) | The net that prices flops three players see. Target of 3,000 reached |

**If your generator was set up before 27 December,** its window shows `PLEASE
UPDATE`: stop it, run `git pull` and start it again, once. Until then it
keeps solving three-player flops, which still count.

## What you need

- An NVIDIA GPU with 6 GB or more of VRAM solves both kinds of turn spots.
  The turn solves themselves are small; a bigger card also takes the bigger
  flops that half of them start from (trees up to 80% of its memory).
- Without a graphics card it works too: the generator then solves the turn
  spots with random ranges, a few seconds each on an ordinary processor.
- [Rust](https://www.rust-lang.org/tools/install) and Git, set up as in the
  [README](../README.md#get-started). On Windows, also install the CUDA
  runtime compiler as described there (`python -m pip install --target .cuda-nvrtc nvidia-cuda-nvrtc-cu12`).
- Python 3 with `huggingface_hub`, and a free [Hugging Face](https://huggingface.co/join)
  account for uploads.

## Start contributing

1. Get or update GTOpen:

   ```sh
   git clone --filter=blob:none https://github.com/MatthewPDingle/GTOpen.git   # or: git pull
   cd GTOpen
   ```

2. Set up uploads once. Create a token with **write** access at
   [huggingface.co/settings/tokens](https://huggingface.co/settings/tokens), then:

   ```sh
   python -m pip install huggingface_hub
   hf auth login
   ```

3. Start generating, with the name you want credit under:

   ```powershell
   tools\datagen\contribute.cmd YOUR_NAME            # Windows
   ```

   ```sh
   tools/datagen/contribute.sh YOUR_NAME             # Linux / WSL
   ```

   The script builds the solver, generates until you stop it, and uploads
   finished jobs every 30 minutes. Add `--hours 8` to stop after eight
   hours, or `--jobs 5` to stop after five jobs. When it stops, it uploads
   whatever is finished.

That is all. When the project wants a different mix of games solved, your
generator moves to it by itself: see [Game mixes](#game-mixes).

**The name.** Your GitHub login is the natural choice, but you don't need a
GitHub account: nothing checks GitHub. The name picks your own block of job
numbers, so your spots never overlap anyone else's, and it is how you are
credited. It may contain letters, digits, `-` and `_` only. Keep using the
same name on every machine and every run, and don't pick a name another
contributor already uses: the same name gives the same job numbers, and a
job that is already in the dataset is rejected as a duplicate. The name is
public: it is written into every file you upload and listed on the
[contributors page](https://github.com/MatthewPDingle/GTOpen/blob/datagen-progress/contributors.md),
so use a handle rather than your real name if you prefer. The contributors
page links each name to `github.com/NAME`, so if you have no GitHub account,
pick a handle that no one uses on GitHub, or the link will point to a
stranger's profile.

### Just trying it: one job

To test with a single job (500 turn spots) and stop:

```powershell
tools\datagen\contribute.cmd YOUR_NAME --jobs 1       # Windows
```

```sh
tools/datagen/contribute.sh YOUR_NAME --jobs 1         # Linux / WSL
```

It builds the solver (a few minutes the first time), solves one job, uploads
it, and exits. A job takes about 10 minutes on a Tesla T4, a slow card from
2018; newer cards are faster. A processor with 8 threads needs about 15.
The upload needs the free Hugging Face account from step 2. Without one, the
finished job is saved as `datagen_out/YOUR_NAME/job-NUMBER.jsonl`, and you
can send that file to the maintainer instead.

Stopping is safe at any time (Ctrl+C or closing the window). The job in
progress restarts from its beginning next time; finished jobs are kept in
`datagen_out/` until they are uploaded.

### Using Claude Code or Codex

An agent can do the setup for you. A prompt like this works:

> Read docs/contribute-compute.md in this repository and set up GTOpen
> training data generation on this machine for contributor name YOUR_NAME.
> Install what's missing, run one test job with
> `solve-cli datagen run --contributor YOUR_NAME --jobs 1`, then start
> `tools/datagen/contribute` in the background and stop watching it.

For a one-off test of a single job, end the prompt with this instead: "then
run `tools/datagen/contribute YOUR_NAME --jobs 1` (the .cmd on Windows) and
tell me when it has uploaded."

The generation itself is a long-running command and needs no agent, so
there is no reason to keep an agent session open (it only spends tokens).

### More than one GPU

Run one generator per GPU, each with its own slot:

```sh
CUDA_VISIBLE_DEVICES=0 ./target/release/solve-cli datagen run --contributor YOUR_NAME --worker 0 --workers 2
CUDA_VISIBLE_DEVICES=1 ./target/release/solve-cli datagen run --contributor YOUR_NAME --worker 1 --workers 2
python tools/datagen/upload.py --contributor YOUR_NAME --watch 30
```

### More than one solve on a GPU

Two `solve-cli` processes on the same card (a generator and a validator, or
two generators) take turns: each GPU solve waits until the one before it has
finished, and says so while it waits. Without turns two big trees can start
together, overflow the card and, on Windows, crawl in shared system memory
for as long as both are alive. Turns cost no speed, because solves that
share a card only time-slice it. Cards chosen with `CUDA_VISIBLE_DEVICES`
have a turn each. `GTOPEN_GPU_TURN=0` switches turns off. Both processes
must be a build that takes turns, so update and restart the generator and
the validator together.

### Running unattended (Windows)

To leave a machine solving for days, have Windows start the generator at
every sign-in and keep it running:

```
tools\datagen\autostart.cmd YOUR_GITHUB_LOGIN
```

This creates the scheduled task "GTOpen generator" for your user (not
elevated, no time limit). It runs `tools\datagen\keep-running.cmd`, which
starts the generator in a window, starts it again whenever it ends, and
restarts it when no solve has been written for three hours (a stuck solve).
Every 15 minutes the task looks that this is still running. Jobs carry on
from where they stopped; an example that was stopped twice is left out the
third time, so one bad solve cannot hold the machine. What it did is in
`datagen_out\keep-running.log`.

A restart only brings the generator back once someone is signed in, so set
Windows to sign in by itself if the machine may restart for updates. To stop
for good, run `tools\datagen\autostart.cmd remove` and close the window.
Creating the file `datagen_out\STOP` pauses it until the file is deleted.
Options after the login are passed to the generator, for example
`--max-vram 21 --reserve-gb 4` to leave room on the card for another program.

If the same machine also serves the GTOpen app (for example through a tunnel
while you travel), have the generator step aside for it:

```
powershell -ExecutionPolicy Bypass -File tools\datagen\yield-to-app.ps1 -Install
```

This creates the scheduled task "GTOpen yield". While the app solves
anything, or has the page open through the tunnel, it pauses the generator
(the same stop file, written by itself) and ends the generator's solve, so
the card is free within seconds. Ten quiet minutes later it starts the
generator again. The solve that was cut short is solved again and does not
count as a failed try. A pause you made by hand stays a pause. What it did
is in `yield-to-app.log` beside the script; a file named `OFF` there switches
it off, and `-Remove` takes the task away. A validator on the same machine is
not paused: its checks are short and take turns with the generator only.

## Game mixes

What the pool needs changes over time: more live rake structures one month,
a set of specific situations from GTOpen's own preflop solves the next. What
your generator solves is therefore a **game mix**, a short published
description: which pot sizes, stacks and rake to draw and how often, and
which published lists of situations to draw from.

You do not have to do anything when the mix changes. Before every job (and
at most every five minutes) the generator reads the current list of mixes
from this repository,
[`tools/datagen/mixes.json`](../tools/datagen/mixes.json) on the `master`
branch, and starts its next job on the newest one. Its window says so:

```
NEW GAME MIX: moving from mix 1 to mix 2: ... Nothing to do on your side.
```

The job in progress is finished and uploaded as usual, so nothing is lost.
`solve-cli datagen mixes` shows the mixes and which one is current.

- **It is only ever a description.** A mix holds shares, ranges of numbers
  and the names of situation lists, all checked against fixed limits before
  use. It cannot name a program, a file on your machine or a web address,
  and your generator never downloads or runs new code by itself.
- **Situation lists** are files in the public dataset (`situations/`). A mix
  names a list together with its SHA-256, and your generator uses the file
  only if it matches.
- **Without a network** the generator carries on with the newest mix it has
  seen (it remembers the list in `datagen_out/.mix/`), and says once that it
  could not look.
- **When a mix needs new program code** (a new kind of solve, say), the
  window shows `PLEASE UPDATE` with what to do: stop it, `git pull`, start it
  again. Until you do, it keeps solving the newest mix it can, and those jobs
  still count.

The list is read with `curl`, which Windows 10 and later, macOS and nearly
every Linux system already have.

### Cards of different sizes

A card only solves trees that fit it: when a drawn spot is too big, the
generator draws again (the example's `attempt` counts how often). On its own
that would tilt the pool towards small trees, short stacks and 3-bet and
4-bet pots, because many contributors have smaller cards, while the big
spots (deep single-raised and limped pots) rest on the few big ones. Three
things keep the pool balanced:

- **Bigger cards get bigger games.** From generator v6 a mix can carry card
  rules: a card from a given size passes over most of the small trees, which
  any card can solve, and spends the time on the trees only it can hold. The
  window says so once (`this card keeps about 1 in 4 of the games under 6
  GB...`). Nothing changes for a small card.
- **Every example records its tree's size** (`tree_bytes`), and the progress
  graph counts the pool by size and a list's target by pot type, so a target
  cannot be met with small spots alone.
- **Training weighs the pool as the mix intends** (`tools/leafnet/balance.py`):
  a spot only big cards can hold counts for what the mix wanted of it, a spot
  every card can hold counts for less. What no contributor's card can hold
  stays missing, so big cards remain the most valuable.

### Turn spots

From generator v8 a mix can be of **turn spots** (`"turn"`): two players, a
flop and a turn card, both ranges, the pot, the stack behind and the rake,
solved to the end of the river. Mixes 5 and 6 are the first. They are the
training data for a net that a flop solve can ask "what is each hand worth
here?" when the turn is dealt, instead of solving every turn and river.

- **Every hand, not every hand class.** After the turn, A♠K♠ and A♥K♥ can be
  worth very different amounts, so a spot stores a value for each of the
  1,128 hands the board leaves, for both players. A hand a range does not hold gets a
  trace of weight (one part in 10,000), so its value is solved too: a flop
  solve needs to know what a hand would earn if it did get there.
- **Half with random ranges** (`"source": "random"`). A range is drawn as for
  a flop and thinned out once or twice the way betting thins a range, or it
  is made up from the strength of the hands on that board. The pot has grown
  by the flop's bets. This half teaches the net to cope with any range. No
  flop is solved, so a computer without a graphics card can do it (mix 5).
- **Half with ranges a flop solve arrived at** (`"source": "reached"`). A
  flop is solved for somewhere between 20 and 300 rounds, some of its lines
  are followed to the turn, and the ranges found there are solved on a few
  turn cards. The number of rounds varies on purpose: a solve that uses the
  net asks it about early, unfinished ranges as well as late ones. These need
  the flop on a card that holds it (mix 6, trees of 4 GB and more).
- **The bet sizes are the pool's own** for the turn and river, which are also
  the ones the app starts with: bet 75% of the pot, raise 60%, at most a bet
  and a raise per street. When the first player to act called a bet on the
  flop, they do not lead into the turn; `lead` says whether they may.
- **More accurate than the flops**: each is solved to 0.2% of the pot (flops
  to 0.5%).
- **A job is 500 spots** in 50 groups of ten. A job that is stopped starts
  again from its beginning.
- **Files.** `datagen_out/<login>/jobt-<n>.jsonl` on your machine and
  `turn/<login>/job-<n>.jsonl.gz` in the dataset.

Three-player turn spots are a later step.

### Three-player flops

From generator v7 a mix can be of **three-player flops** (`"players": 3`):
three random ranges, one stack, and an exact three-player solve of the flop.
The Preflop Lab prices a flop with three players in the hand as showdown
equity today, with no position and no betting; these solves say what such a
flop is really worth to each player. Game mix 4 is the first.

- **They are big.** A three-player tree is many times a heads-up one, so a
  job holds 10 examples, a solve takes minutes, and one solve ends after an
  hour whatever it has reached (`--max-minutes`). The bet menu `lean3-v1` is
  the heads-up menu with one raise per street on the flop and the turn and no
  raise on the river, which is what lets a 100 bb single-raised pot fit a
  32 GB card.
- **A solve uses the card that is free.** The more of the card a solve may
  use, the faster it runs, so it plans for the free memory up to four fifths
  of the card (often three times the size `--max-vram` goes by), and without
  `--max-vram` it draws trees up to 70% of the card. The fifth left free is
  for the desktop and small programs: a card filled past its memory spills
  into system memory and a solve then runs ten times slower. To keep more
  room for another program on the card, pass `--reserve-gb G`: a solve then
  leaves G GB of the memory that is free when it starts.
- **Small cards keep to heads-up flops.** A mix can ask for a card of a size
  (`min_card_gb`: the trees it must hold). A generator on a smaller card, or
  without a GPU, passes that mix over, says so once, and solves the mix
  before it, which still counts.
- **Jobs carry on after a stop.** A three-player job is written an example at
  a time, and a generator that is started again picks it up from the last
  finished example. An example the card could not hold beside whatever else
  was running is written as a `skipped` line and the job goes on.
- **Files.** A three-player job is `datagen_out/<login>/job3-<n>.jsonl` on
  your machine and `three/<login>/job-<n>.jsonl.gz` in the dataset, so it
  never mixes with the heads-up jobs under `data/`. The uploader handles
  both.

## What runs on your machine and what is uploaded

`solve-cli datagen` solves poker spots and nothing else. Each uploaded job
file holds the spots (board, pot, stack, rake and the ranges, all drawn by
the program), the solved values for every player, the solve's accuracy and
time, your contributor name, the GTOpen version and
whether it ran on GPU or CPU. Nothing else from your computer is read or
sent. The only things it fetches are the list of game mixes from this
repository and the situation lists a mix names from the dataset. Uploads go to a public dataset under the
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) license, so by
uploading you agree to share your examples under it.

## How uploads are checked

Anyone can upload, so every upload is checked before it is merged:

- **Inputs are not chosen by contributors.** A job number and the game mix
  it belongs to determine all of its spots, and each login gets its own
  block of job numbers. The validator regenerates every example's inputs
  from the published mix and rejects any mismatch, and a job that names a
  mix that was never published is rejected.
  (The exceptions are the [real-range game files](#real-range-game-files),
  which only the maintainers upload for now, and the
  [solves shared from the app](#sharing-solves-from-the-app), whose ranges
  come from the sender's own Preflop Lab solve.)
- **A sample is re-solved.** The maintainer's machine re-solves three
  examples of every job and compares the values. For a job of turn spots it
  also solves one of the flops again and checks that the ranges come out the
  same. Another version of GTOpen may price a rare hand of a turn spot
  differently, so what counts there is the whole range. A failed check rejects
  the upload, and a contributor caught sending bad data has all of their
  data removed.
- **Versions are pinned.** Each file records the generator version, the
  game mix and the bet menu. The validator accepts every generator version
  from 3 on, so jobs finished before an update still count; their merge note
  then asks you to update when it suits you. Anything older is rejected with
  a note asking you to `git pull` and rebuild. Jobs of an earlier mix are accepted too, unless that mix was
  withdrawn.

Rejected uploads get a comment on their Hugging Face pull request saying why.

## Sharing solves from the app

There is a second way to add to the dataset that needs no command, no
account and no setup: the app's **SHARE SOLVES** switch, at the right of the
top bar. It is off until you turn it on.

With it on, each flop you solve with ranges from a Preflop Lab solve is
given to the pool just as you solved it: the flop, the two ranges, the pot,
stacks and rake, the bet sizes of your solve and the solved values. Nothing
is solved a second time, so sharing costs no solving. The pool's own solves
all use one fixed set of bet sizes; solves with many other sizes are worth
having beside them, and each shared solve carries its sizes so it can be
picked, skipped or solved again. Examples go out a file at a time.

- **A postflop solve** that reaches its target on a flop shares that solve.
- **A report** shares each flop it solved (not a size sweep, and not a
  report against a villain).
- **My Hands** shares the solve of each hand's flop: the Preflop Lab's two
  ranges on the flop that was played, with that hand's pot and stacks. The
  bet sizes of that solve include the sizes that were bet in the hand, on
  every street. Nothing else of the hand is sent: not your cards, not the
  turn or river cards, not who did what, no names and no dates. A hand
  whose cards had to be added to a range is left out. Untick My Hands under
  "Set up" to keep these to yourself.

Only a plain, finished solve is shared: none with a lock, a player model, a
trust dial, tournament payouts, a side game, the bet size `e` or an all-in size
with a limit (`a300`) in it, and none that stopped before it was accurate to 1%
of the pot.

One option under "Set up", off unless you tick it, also solves each shared
spot **once more on the pool's bet sizes** while nothing else is solving
(from My Hands on a new random flop). That doubles the solving, for data
that compares directly with the rest of the pool. It stops the moment you
solve something yourself.

**What is sent:** the flop, both ranges, the pot, the stacks behind, the
rake, the bet sizes of the solve, the solved values, equities and reach, the
solve's accuracy and time, where in the app it came from (postflop, report
or my-hands), the two seat names, the table's size, stack and ante, the
GTOpen version and whether it ran on GPU or CPU. **What is never sent:** hand
histories, your cards, turn and river cards, screen names, dates, file names
or anything else from your computer. The panel's "see what was sent" lists
the last files exactly as they left, and they stay on your PC in
`saves/share/sent/`.

**Only ranges GTOpen solved.** A flop is shared only when its two ranges
(and, outside My Hands, its pot and stack) are exactly what your Preflop Lab
solve exported. A range you
typed, pasted or edited is never sent, nor one from the Pre-solved GTO
charts, nor a game with player models, a fixed hero, tournament payouts or a
side game, nor a game solved for fewer than 50 rounds. So the rule of the
dataset holds: every range in it was drawn by the generator or came out of a
GTOpen solve.

**Anonymous unless you give a name.** Your solves go into a folder of their
own, `user/anon-<id>/`, where the id is made from a random key that never
leaves your PC as it is; nobody else can write into your folder. Under "Set
up" you can give a public name to be credited under instead
(`user/<name>-<id>/`), and untick the kinds of solve you do not want to
share. Shared solves are published under
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) like the rest.

**No account.** The app sends each file to GTOpen's relay, a small public
service (`tools/datagen/relay/`). The relay checks that the file is a file of shared solves
and nothing else, and opens the pull request on the dataset. It cannot
merge anything, it keeps nothing, and it limits how much one sender can
send.

**Checked like every upload.** The validator reads each file as plain data
of a limited size, holds it to exact fields and sane numbers, and solves a
sample again that the sender cannot predict: a solve with its own bet sizes
on those very sizes, built under a size limit. A file that fails is closed
with the reason.

**Kept apart for training.** Shared solves sit under `user/`, not `data/`,
and a training snapshot holds none of them unless somebody picks them.
`tools/leafnet/catalog.py` counts what is there (by bet sizes, where in the
app, kind of pot, table size, stack depth, sender, day) and writes the kinds
a filter keeps as training files, with a note of the filter that chose them.
A pick takes solves on the pool's bet sizes only, and says how many with
other sizes it left out; `menu=own` picks those, `menu=*` both:

```sh
python tools/leafnet/catalog.py fetch
python tools/leafnet/catalog.py list
python tools/leafnet/catalog.py pick --select "pot_type=3bet,4bet players=6 stack=80..120" --out PICK
python tools/leafnet/prepare.py --files-from SNAPSHOT --extra PICK/train --side --name with-shared
```

### Shared solve files

`user/<sender>/<batch>.jsonl.gz` (format `gtopen-user-solves`, version 2):
a header line (sender, file name, number of examples, GTOpen version,
engine), up to 200 examples and a done line. An example has the fields of a
pooled example below and these:

| Field | Meaning |
| --- | --- |
| `menu` | `own`: the user's own solve, with its bet sizes in `tree`. `lean-v2`: solved on the pool's bet sizes (to 0.5% of the pot, like a pooled job) |
| `tree` | Only with `menu: own`: `oop` and `ip` (per street, flop to river: lists `bet`, `raise`, `donk` of sizes `{"PotPct": 75}`, `{"PrevMult": 3}` or `"AllIn"`), `allin_threshold` (a fraction of the stack), `add_allin`, `max_raises`. With the example's pot, stack and rake it is the whole tree |
| `source` | `postflop`, `report` or `my-hands`: where in the app the spot was studied |
| `seats` | The two seats, first to act after the flop first |
| `table` | The preflop game the ranges come from: `players`, `stack_bb` (deepest stack), `ante_bb` (all antes in the pot), `straddle` |

`job` is a number of the spot (the same ranges, pot, stack and rake, and for
an own solve the same bet sizes, give the same number on every PC) and
`index` a number of the flop, so one solve is one example whoever sends it.
An own solve has its ranges as they were solved: a hand a range does not
hold has weight 0 and no value. On the pool's menu each range has its most
played hand at 1 and a weight of 0.0001 on every hand it does not hold, so
the solve prices those hands too. An own solve is as accurate as its
`exploit_pct_pot` says (1% of the pot at most).

Version 1 files (GTOpen 1.34 and 1.35) hold solves on the pool's menu only:
the header names the menu once and the examples have no `menu` or `tree`.

## The data

Each example is one line of JSON:

| Field | Meaning |
| --- | --- |
| `board`, `pot_type`, `pot_bb`, `stack_bb`, `rake_pct`, `rake_cap_bb` | The spot. Stacks are behind at the flop; `rake_pct` is a fraction (0.05 = 5%), capped at `rake_cap_bb`. |
| `pot_scale` | Present only when the pot was scaled up from its pot type's usual size: v4 1.3x to 2x for live tables and 2x to 4x for straddled ones, v3 1.6x to 2.6x. |
| `range` | Two lists of 169 class weights (OOP, IP) in the Preflop Lab class order. |
| `reach` | Combo mass per class after board card removal. |
| `eq` | Equity per class against the other range. |
| `value` | Solved value per class, as a fraction of the pot (pot-share convention: the two players' range averages add up to about 1 minus rake). |
| `iterations`, `exploit_pct_pot`, `seconds` | How the solve went. Solves stop at 0.5% of the pot. |
| `attempt` | How many draws were passed over before this one: trees over the job's memory cap (`max_vram_gb` in the file header), and from v6 small trees a card rule had a big card pass over. Training reweights by it. |
| `tree_bytes` | From generator v6: the estimated GPU memory of the example's tree, in bytes. Checked like the inputs. `solve-cli datagen tree-sizes FILE` gives it for older files too. |
| `situation` | Present only on an example drawn from a published situation list: `LIST/ID`. Its ranges, pot, stack and rake are that entry's (the output of a GTOpen preflop solve); the flop is random. |

The header line of a job file names the game mix it was drawn from (`mix`,
with `mix_key`, a fingerprint of what that mix draws).

The postflop menu is fixed and lean (`lean-v2`): one bet size per street
(33% on the flop, 75% on the turn and river), raises to 60% of the pot, and
at most a bet and a raise per street. Stacks are capped at 40 times the pot.

From generator v5 (2026-11-20) the mix of games is no longer part of the
program: it is a published [game mix](#game-mixes), and
[`tools/datagen/mixes.json`](../tools/datagen/mixes.json) lists every mix
there has been, with its shares. Mix 1 draws the same games as generator v4.
Generator v6 (2026-11-23) adds card rules to mixes and `tree_bytes` to
examples, v7 (2026-11-26) three-player flops and v8 (2026-12-27) turn spots.
Each draws the jobs of earlier mixes exactly as before, and uploads of v3 to
v8 are all accepted.

Generator v4 (from 2026-11-16) adds the games people commonly play live
and online. Pot types are 10% limped, 55% single-raised, 20% 3-bet and 15%
4-bet. Each pot comes from an online table (40%: pots as in v3, starting
stacks 25 to 200 bb), a live table (40%: pots 1.3x to 2x bigger for 3 to
6 bb opens and live re-raise sizes, stacks 50 to 300 bb) or a straddled
table (20%: pots 2x to 4x, stacks 50 to 400 bb); `pot_scale` records which.
Rake is none (20%), 5% capped at 0.5 to 12 bb (35%, online), 10% capped at
1 to 10 bb (35%, live rooms) or anything from 3% to 10% capped at 0.5 to
12 bb (10%).
Generator v3 (2026-11-09 to 11-16) drew 10% / 65% / 15% / 10%, scaled a
fifth of the pots up 1.6x to 2.6x, and drew rake none (30%), 5% capped at
2 to 4 bb (35%), 10% capped at 6 to 10 bb (20%) or 3% to 10% capped at 1 to
10 bb (15%). Generator v2 drew 15% / 45% / 28% / 12% with either no rake or
5% capped at 3 bb. Their examples stay in the dataset.
Ranges are sampled broadly
(top-x% and capped ranges, DeepStack-style random ranges, polarized and
mixed ranges) because the net has to be right on ranges the Preflop Lab
may produce later, not just today's.

To regenerate an example's inputs yourself:
`solve-cli datagen inputs JOB INDEX`, or `solve-cli datagen spot JOB INDEX`
for a config that `solve-cli` can solve directly. (A job number carries its
game mix, so nothing else is needed.)

### Weighing the pool for training

`python tools/leafnet/balance.py SNAPSHOT` writes `balance.npy` and
`balance.json` into a `prepare.py` snapshot: a weight per row that makes each
mix count as it was meant to, given the caps and card rules the pool's cards
drew under. Sizes of examples from before v6 are counted with `solve-cli
datagen tree-sizes` (no solve; about a fifth of a second per example on one
core, cached per file). `train.py` uses the weights with `CONFIG["balance"]`
(off by default). The report gives, per mix, each card size's share and how
often it took a draw, the share of big trees before and after weighing, and
the effective number of rows.

### Turn job files

Files under `turn/` hold turn spots (format `gtopen-turn-values`, menu
`lean-turn-v1`): a header line, 500 examples and a done line.

| Field | Meaning |
| --- | --- |
| `board` | Flop and turn, `"AcTd3h5s"`: the fourth card is the turn |
| `source` | `random` or `reached`, see [Turn spots](#turn-spots) |
| `pot_type` | The preflop pot it started as: `limped`, `srp`, `3bet` or `4bet` |
| `pot_bb`, `stack_bb` | The pot at the start of the turn and the stack each player has behind |
| `rake_pct`, `rake_cap_bb` | As for a flop |
| `lead` | Whether the first player may bet the turn before the other has acted |
| `situation` | The entry of a situation list the preflop ranges came from, if any |
| `flop` | Only for `reached`: pot, stack and tree size of the flop that was solved, its betting line (`x` check, `b` bet, `c` call, `r` raise) and how many rounds it ran |
| `range` | Two texts, first to act first: each is 1,326 whole numbers of 16 bits (low byte first) in base64, a hand's weight from 0 to 10,000. Hands the board blocks are 0 |
| `value`, `scale` | What each hand earns from here on, as a share of the pot: the same packing with signed numbers, times `scale` of that player, divided by 32,767. The lowest number, -32,768, stands for no value |
| `iterations`, `exploit_pct_pot`, `seconds` | Rounds, accuracy (percent of the pot) and time of the solve |

Hands are in the solver's order. The cards are numbered 0 to 51: 2c, 2d, 2h,
2s, 3c and so on up to As. The hand of cards a and b, with a the higher
number, is hand number a × (a − 1) / 2 + b.

### Three-player job files

Files under `three/` hold three-player flop solves (format
`gtopen-flop-values-3p`, menu `lean3-v1`). An example has the same spot
fields as a heads-up one, with these differences: `range`, `reach`, `eq` and
`value` are three lists of 169, in postflop action order (the first acts
first on every street); `stack_bb` is the stack behind of all three; `value`
is each class's share of the starting pot, the three range averages adding
up to 1 minus the rake; `gaps_pct_pot` is each player's own best-response
gap and `exploit_pct_pot` their mean; `ended` says whether the solve reached
its target, its iteration limit or its time limit. A `skipped` line stands
for an example its machine could not solve. A game with three players has
more than one equilibrium and no guarantee of reaching one, so read the gaps
with the values.

### Real-range game files

The pooled jobs use random ranges on purpose. A second, smaller part of the
dataset, under `real/`, holds exact flop solves of the ranges GTOpen's own
preflop solves produce: a preflop game is solved in the Preflop Lab, the
heads-up flop situations that carry the most chips are exported with a few
random flops each, and each is solved with the same bet menu and accuracy
target as a pooled example. There is one file per solved preflop game,
`real/<contributor>/<set>/<game>.jsonl.gz`. Its examples have the fields
above, and its header describes the game (its preflop settings, the model
and net it was solved with, the exported lines, and whether GTOpen's own
training holds the game out as a check).

They exist because a net is least accurate exactly where its own solves go:
a preflop solve steers ranges toward the flop situations its value model
overrates. Exact solves of those ranges are what corrects that.

No ranges from charts, other solvers or any other outside source are ever
uploaded. Every range in the dataset is either drawn by the generator or the
output of a GTOpen solve.

These inputs cannot be regenerated from a job number, so the validator takes
game files only from the logins in `tools/datagen/config.json`
(`real_contributors`), checks every example's inputs and values for
plausibility and re-solves a sample. `real/README.md` in the dataset has the
field list.

A game mix can also hand such ranges to every contributor: the maintainers
publish a **situation list** (`situations/<list>.jsonl` in the dataset: one
entry per heads-up flop situation of a solved game, without a flop), a mix
gives it a share, and pooled jobs then draw entries from it on random flops.
Those examples sit under `data/` like any pooled job, carry `situation`, and
are checked like any pooled job, because the validator draws them again from
the same list. The rule above holds for lists too: only ranges that a GTOpen
solve produced.

## For the maintainer

```sh
cargo build --release -p solver --features gpu --bin solve-cli
python tools/datagen/validate.py --dry-run     # check open pull requests
python tools/datagen/validate.py --watch 60    # check, merge, update progress.json hourly
python tools/datagen/validate.py --local datagen_out   # check local files only
python tools/datagen/validate.py --recount     # only add merges that progress.json is missing
```

Each merge is written to `progress.json` straight away, and every pass starts
by adding any merged pull request that `progress.json` does not hold yet. So
the validator can be closed at any time: nothing it merged goes uncounted.
When Hugging Face answers "too many requests" it waits the pause it is asked
for and carries on, and a pass that fails in `--watch` mode is tried again
within five minutes.

A job file sent in by someone without a Hugging Face account: keep it as
`FOLDER/NAME/job-NUMBER.jsonl` (NAME is the contributor name in its first
line), check it, then upload it for them. It goes up under your Hugging Face
account and is still credited to NAME.

```sh
python tools/datagen/validate.py --local FOLDER
python tools/datagen/upload.py --contributor NAME --out FOLDER
```

At the first checkpoint, `tools/datagen/gonogo.py --wait 50000` waits for
50,000 validated examples, downloads the dataset, trains a small leaf-value
net on most jobs and scores it on held-out jobs against the realization
models Preflop Lab uses today. It writes the verdict to
`datagen_gonogo/report.md`, plus the net as `leaf_net.bin` (the format
solve-cli loads; `tools/datagen/export_net.py` converts an older `net.npz`).
`solve-cli datagen leafnet NET.bin < examples.jsonl` prints a net's values
per example.

To check a net on the ranges a real Preflop Lab solution reaches (rather
than the generator's), export a solved game's heads-up flop leaves, solve
them exactly and score them:

```
solve-cli datagen leaves GAME.bin --out datagen_leafcheck --leaves 40 --boards 8
solve-cli datagen solve datagen_leafcheck      # resumes if interrupted
python tools/datagen/leafcheck.py datagen_leafcheck
```

The report (`datagen_leafcheck/report.md`) compares the net with today's
models leaf by leaf.

To publish real-range game files from a folder of solved games (a
`manifest.json` plus one `datagen leaves` + `datagen solve` folder per game,
see `tools/leafnet/README.md`):

```sh
python tools/leafnet/realrange.py publish PILOT --contributor NAME --set round1 --out PUBLISH
python tools/datagen/validate.py --local PUBLISH/real      # the same checks the validator runs
python tools/datagen/upload.py --contributor NAME --real PUBLISH
python tools/datagen/validate.py --publish-notes           # once: real/README.md and the card's section
```

A published game file is never changed: solves that finish later go up as
another set. On a GPU that is shared with a generator, give the validator
`--real-max-vram 8` so it re-solves only trees that fit in 8 GB (a file with
no such tree is rejected rather than merged unchecked).

### The relay for shared solves

The app's SHARE SOLVES switch sends files to the relay, a small web service
made from `tools/datagen/relay/space/`. It runs on Render's free plan
(`render.yaml` at the root of the repository), and the app finds it through
`tools/datagen/relay/address.json` on `master`, which it reads before it
sends. So the relay can move to another host by changing that one file; no
app has to be rebuilt. `"relay": ""` in that file pauses sharing everywhere:
apps keep their solves and send them when an address is back. The relay
does not deploy itself on a push: after a change to `tools/datagen/relay/`
press "Manual Deploy" on Render. Its `/health` answer lists the file
versions it reads (`"formats"`), and an app asks before it sends a file of a
newer version, so a relay that was not deployed again yet makes apps wait
instead of refusing their files.

The relay's one secret is a token it opens pull requests with: a
fine-grained Hugging Face token that can open pull requests on the dataset
and nothing else, so it cannot change the dataset or anything besides it.
The validator then checks and merges as for any upload; give it
`--real-max-vram` as above and it re-solves only shared examples that fit
(a file with none has its smallest example solved again, never merged
unchecked).

To put it online:

1. Update and restart the validator first: an older validator closes shared
   files as unexpected (and files of a newer format version than it knows).
2. Make the token and check it: `python tools/datagen/relay/deploy.py` asks
   for it, hidden, and says what it may do. Its text says which boxes to
   tick.
3. Open <https://render.com/deploy?repo=https://github.com/MatthewPDingle/GTOpen>,
   sign in to Render, paste the token where it asks for `HF_TOKEN` and
   deploy. The token is kept by Render as a secret and is never in the
   repository.
4. Put the service's address into `tools/datagen/relay/address.json` and
   merge that to `master`.

A free service sleeps when nobody has used it for a while and takes about a
minute to wake. The app waits for the answer, or keeps its file and tries
again later, so nothing is lost. The relay never changes by a push
(`autoDeployTrigger: off`): after a change to its code, press Manual Deploy
on the service's page. Suspend there takes it offline.
`python tools/datagen/relay/test_relay.py` runs its tests (nothing is sent).
Until July 2026 it could have been a free Hugging Face Space; those now need
a paid plan (`deploy.py --hf-space` is kept for an account that has one).

The relay limits a sender to 12 files an hour and 80 a day, an address to 24
an hour and everybody together to 150 an hour; a file is 4 MB and 200
examples at most. Its counters are kept in memory, so they start again after
a sleep; the validator, not the relay, is what decides what gets in. Senders
without a name are counted together as `anonymous` in `progress.json` and on
the graph.

### Changing what contributors solve

Add a mix with the next id to `tools/datagen/mixes.json` and merge it to
`master`. Running generators pick it up before their next job, and the
validator reads the same file while it checks, so nobody restarts or updates
anything. The shares of a mix's parts add up to 1, and so do the shares
inside a `random` part (pot types, tables, rake). `cargo test -p solver --lib
datagen_mix` checks the file.

- **Say what it is for.** Add the mix to `"stages"` in
  `tools/datagen/config.json` (since when, what is solved, what the data is
  for, and a target if it draws from a situation list). The progress graph
  lists the stages under the total and marks where each began.
- **Never edit a published mix.** Uploads are checked by drawing their
  inputs again from the mix they name, so an edit would fail every job made
  under it. To change anything, add a new mix (to go back to an earlier one,
  add it again under the next id).
- To stop a mix whose jobs must not be accepted any more, set
  `"withdrawn": true` on it and add the mix that replaces it.
- A mix that needs new code in the generator says so with `needs_generator`
  (and that code raises `GENERATOR_VERSION`). Older generators then keep to
  the newest mix they can draw and ask their owners to update.
- **Card rules** (`"card_rules"`, needs generator 6): a list of
  `{"cap_from_gb": C, "under_gb": U, "keep": K}`, in ascending order of `C`. A
  card whose memory cap is `C` GB or more (80% of its memory, whole GB; the
  `max_vram_gb` of its jobs) keeps a drawn spot whose tree is under `U` GB
  only with probability `K` and otherwise draws again; the highest rule a card
  reaches applies. Pick `U` near what small cards can hold, so big cards leave
  those spots to them. Training undoes the rule's tilt as it undoes the caps'
  (`balance.py` reads the rules from this file), so a rule changes who solves
  what, not what the pool is worth.
- **A target by pot type**: a stage's `target` can say how many solves of
  each pot type it needs (`"by_pot_type"`, adding up to `"solves"`). The graph
  then counts a pot type only up to its share and shows a row for each, so
  extra small spots cannot fill the bar while big ones are short. Use the
  list's own shares (entries by pot type, times the target).
- **A mix of turn spots** has `"turn": {"reached": R, "spots": N, "rounds":
  [A, B]}`: the share of groups that start from a solved flop, the spots in a
  group, and the fewest and most rounds a flop is solved for. Its parts say
  which games and ranges the spots start from. Publish one with `"reached": 0`
  under it for computers without a card.
- **What the data is made of**: `"types"` in `config.json` are the rows of the
  second graph (`types.svg`), each with its first goal; `"now": true` marks
  what is being solved. Keep both in step when a mix changes.

To have contributors solve the situations of solved games (ranges from GTOpen
solves only, never from charts or other tools):

```sh
solve-cli datagen leaves GAME.bin --out leaves/g01 --leaves 40      # per game
solve-cli datagen situations LISTNAME leaves/g01 leaves/g02 --out lists
python tools/datagen/validate.py --publish-situations lists/LISTNAME.jsonl
```

The last two commands print the part to put in the new mix
(`{"kind": "situations", "list": ..., "sha256": ..., "share": ...}`). Publish
the list before the mix is merged. A published list is never changed either;
a new round gets a new name.

Add `--tokens 0.0001` to `datagen leaves` to give every hand a range does not
hold that share of the range's largest weight. The flop solves then price the
hands just outside each range as well, which a leaf net needs to learn what
they are worth; the hands the range does hold keep their values.

`validate.py` needs a Hugging Face token with write access to the dataset.
After a merge it redraws the progress graph and force-pushes it to the
`datagen-progress` branch with your git credentials (at most every ten
minutes during a long pass, and once at its end; `--no-graph` skips this). `.github/workflows/datagen-progress.yml` does the same on a schedule
as a fallback, but GitHub often skips scheduled runs for hours. The dataset name, the go/no-go point and the goals live in
`tools/datagen/config.json`.
