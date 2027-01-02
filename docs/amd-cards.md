# GTOpen on an AMD card

GTOpen solves on AMD graphics cards: spots after the flop with two, three or four
players, those of reports and My Hands among them, and Preflop Lab games. On Windows
the card's driver is all it needs, on [Linux](#on-linux) AMD's ROCm.

For now that takes a GTOpen you [build yourself](../README.md#build-it-yourself),
which is one command once Rust and Git are there: the launcher finds the card and
builds for it. The app from the download page does not solve on AMD cards yet. In
a computer with an NVIDIA card too, that one solves.

**Six cards have been tried so far**, all by their owners in December 2026: a
Radeon RX 9070 XT in the fork [gag0712/GTOpen](https://github.com/gag0712/GTOpen),
where this was written, and a Radeon RX 9070, an RX 6800 XT, an RX 6800, an
RX 6800S in a laptop and an RX 5700 XT that passed [the check](#the-check)
([issue 483](https://github.com/MatthewPDingle/GTOpen/issues/483)). The RX 9070 and
the RX 6800S ran on Linux, the RX 5700 XT on Windows 10 and the others on
Windows 11. The RX 6800S and the RX 5700 XT have 8 GB, the others 16. What they run
also compiles for every other Radeon from the RX 5000 series on. So the other cards
may work too, and GTOpen finds out by itself (see
[below](#how-gtopen-knows-the-card-is-right)). Four players came later (January
2027) and have run on the RX 9070 XT only.

## How fast it is

The RX 9070 XT, in a PC with a Ryzen 7 9800X3D:

| | On the card | For comparison |
| --- | --- | --- |
| Two players, a flop of 1.35 million nodes (`bench_spot.json`) | 50 ms a round, 0.3% of the pot after 8 seconds | RTX 3090 about 52 ms, the PC's processor 0.26 s |
| Three players, a turn (`bench/multiway/turn_srp.json`) | 13 ms a round | |
| Three players, a flop that takes 8.3 GB on the card | 0.29 s a round | |
| Four players, a turn with 100 hands each | 3.1 seconds for 20 rounds | the PC's processor 6.1 seconds, most likely beside a game |
| Preflop Lab, six players, 145,590 spots | 28 ms a round | |

The RX 6800 XT, beside the same processor, takes 70 ms a round for the first of
these (3.8 times as fast as the processor) and 13 ms for the second (3.2 times).
The RX 5700 XT does 50 rounds of the first in 5.7 seconds, a Ryzen 5 3600 in 32.
The RX 9070 on Linux does them in 2.6 seconds, a Ryzen 5 9600X in 17. The RX 6800S
in a laptop takes 7.1 seconds, its Ryzen 7 6800HS 34.

A three-player flop too big for the card is solved in parts, in numbers that take
less room.

## On Linux

GTOpen needs AMD's ROCm there. `./start.sh` finds it where AMD or your Linux
installs it. If yours is somewhere else, for example unpacked from an archive, name
its folder, the one that has `lib` in it:

```sh
HIP_PATH=/folder/of/rocm ./start.sh
```

`ROCM_PATH` does as well. If you see "building CPU-only", it was not found. Without
`start.sh`, set `LD_LIBRARY_PATH` to that `lib` folder instead: ROCm's libraries need
one another, and Linux does not always look for them there by itself. It was tried
with ROCm 7.1 and 7.2.

## What solves on the card

The same as on an NVIDIA card. These go to the processor:

- A spot or game that does not fit the card's memory in any of the smaller
  forms GTOpen has.
- Four players, where the processor is done first: every river, small trees, and
  in cash games wide ranges when it has more than six cores. **Solve on** in Setup
  says otherwise.
- Everything, when the only AMD graphics are a small unit inside the processor.
  It would be slower than the processor itself, so GTOpen works as in a computer
  without a graphics card.

## When other programs use the card

A game, a video or an AI program can hold much of the card's memory. On Windows
GTOpen asks how much, and solves in what they leave: in smaller parts, or in
numbers that take less room. That costs little. With half of the card taken, a
two-player flop of the size above went on at the same speed.

What they hold also lies all over the card, so there can be plenty of room but no
large gap. Windows wants each block of memory in one gap, and puts one that finds
none into the computer's own memory without a word, where the card works ten times
slower. GTOpen notices and makes such a block of small pieces, one for each gap.

If even the smallest form does not fit beside them, GTOpen takes the memory all
the same. Windows then moves something into the computer's own memory, and the
solve can take many times as long. It helps to close the other program before
SOLVE.

## How GTOpen knows the card is right

The first time a solve wants the card, GTOpen gives it a few small spots or
games and compares with what the processor finds. If the card gets one wrong,
the processor solves instead. The line under **SOLVE** says what solves, and why
if it is not the card. In the Preflop Lab the lines about the size of the game say
it before a solve, and a mark, `CPU`, after one that the card did not do: the
mouse on it shows the reason.

So the first solve after every start of GTOpen begins a little later. The very
first one ever takes longest: the driver then compiles the programs for your
card. It keeps them.

A graphics driver can also crash the program that uses it. So whatever is new, a
card, a driver or a version of GTOpen, is first tried by a second GTOpen in the
background that you do not see. If that one crashes, yours goes on with the
processor, and what you have not saved yet is still there.

## If the card is not used

The reason stands under SOLVE (see above). The likely ones:

- **"AMD's compiler for the card's programs (amd_comgr) is not on this
  computer."** The driver is too old. Install the newest one from AMD's website.
- **"this AMD card failed GTOpen's own check and is not used".** The card got a
  spot wrong. Please [tell us](https://github.com/MatthewPDingle/GTOpen/issues),
  with the check below.
- **"AMD's graphics driver crashed"**, or **"did not answer when GTOpen tried the
  card"**, or **"cannot compile GTOpen's programs for this card".** The newest
  driver from AMD's website may do better. GTOpen tries again after every start.
- **No word of a card.** You have the app from the download page (see above), or
  the launcher built GTOpen without the AMD part because it did not find the
  driver (`amdhip64_7.dll`, or `amdhip64_6.dll` in the ones for older cards).
  Install the newest one and start the launcher again. On Linux it did not find
  ROCm: see [above](#on-linux).

A report says above its table how many boards the processor solved, and why. My
Hands leaves such hands out if you tick **GPU only**, and says why there too.

After a new driver stop GTOpen before you start it again: end `gto-server.exe` in
Windows' Task Manager. Save first.

## The check

It looks at everything one by one and says what works. In GTOpen's folder, in
PowerShell:

```powershell
cmd /c "cargo run --release -p solver --features rocm --bin solve-cli -- hip-check 2>&1" | Tee-Object hip-check.log
```

On Linux:

```sh
cargo run --release -p solver --features rocm --bin solve-cli -- hip-check 2>&1 | tee hip-check.log
```

It shows the libraries and the card, compiles the programs, runs small tests on
the card and solves small spots on both the processor and the card: seventeen
with two players, fourteen with three, thirteen with four, and 23 Preflop Lab
games. It also measures how fast the card is. The RX 9070 XT needs about a minute.
Near the end, `engines:` says for each of the four whether it works, and the last line
is `RESULT: PASS` or `RESULT: FAIL` with a reason. The screen may stutter while
it runs. Lines such as `preflop gpu: …` are notes of the engines.

If you have another AMD card, `hip-check.log` tells us whether GTOpen works on
it, also when all is well: please attach it to an
[issue](https://github.com/MatthewPDingle/GTOpen/issues). It contains the name of
the card, versions and folder names (which can include your Windows user name),
nothing else about you.

The tests, for more:

```powershell
cmd /c "cargo test --release -p solver --features rocm --test hip --test hip_apart --test gpu --test gpu_fit --test gpu_rnr --test first_pass --test preflop_gpu --test preflop_gpu_rnr --no-fail-fast -- --test-threads=1 --nocapture 2>&1" | Tee-Object hip-tests.log
cmd /c "cargo test --release -p solver --features rocm --lib multiway -- --ignored --skip write_the_small_save_of_today --test-threads=1 --nocapture 2>&1" | Tee-Object hip-tests-three.log
cmd /c "cargo test --release -p solver --features rocm --lib multiway4::gpu -- --test-threads=1 --nocapture 2>&1" | Tee-Object hip-tests-four.log
```

## If the screen goes black for a moment

Windows restarts a graphics driver that does not answer for about two seconds,
and what the card was solving is lost. GTOpen sends the card its work in short
pieces to stay well below that: the longest on the RX 9070 XT was 0.1 seconds,
and 0.5 while another program kept the card busy. It never happened there, but
that PC allows its driver 20 seconds. The three other cards passed the check with
Windows' usual two, and the longest there was 0.16 seconds. On the RX 6800S, under
Linux, it was 0.56.

If it happens, GTOpen notices that the card no longer answers and says so, and the
processor goes on with the solve. One with three players ends there; press SOLVE
and the processor goes on with it. Save, stop GTOpen and start it again to use the
card. And please tell us in an
[issue](https://github.com/MatthewPDingle/GTOpen/issues), with the log of the
check.
