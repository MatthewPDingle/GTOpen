# GPU tests on a rented Colab card

For whoever develops GTOpen, people and coding agents alike: run the tests and
benchmarks that need an NVIDIA card on a Google Colab machine, so the card in
your own computer stays free. One command builds the programs here, starts a
machine, runs them there, brings back the log and stops the machine.

```sh
python3 tools/cloud-gpu/cloud_gpu.py run -- cargo test --release --features gpu -p solver --test gpu --test preflop_gpu -- --test-threads=1
```

Needs Linux or macOS on an Intel or AMD processor (Google's command line tool does not run
on Windows; WSL works), Rust, and a Google account with Colab compute units.

## What stays on your own card

- Any speed the change log or README gives for a particular card ("on an RTX
  5090"). Before-and-after comparisons are fine here if both versions run in
  the same job (below).
- Anything about Windows: the driver, memory spilling into shared memory, the
  launcher, the installed app.
- A single solve or test that takes longer than about 15 minutes there. An L4
  took 4 to 5 times as long as an RTX 5090 on a six-max preflop solve.

## Using it

- **Several commands on one machine:** repeat `--step`. Starting a machine
  takes longer than most tests, so put them together.
- **Compare with another version:** start a step with `@` and any git name.
  Each is built in a folder of its own, and both run on the same card, one
  after the other:
  ```sh
  python3 tools/cloud-gpu/cloud_gpu.py run --step '@origin/master cargo test --release --features gpu -p solver --test gpu_bench -- --ignored --nocapture' --step 'cargo test --release --features gpu -p solver --test gpu_bench -- --ignored --nocapture'
  ```
- **Something that is not cargo:** `--step 'cargo build --release --features gpu -p solver' --step 'sh ./target/release/solve-cli ...'`
  `sh` only marks the step: bash runs what follows it, so a script is
  `sh python3 my.py`. A step with `@` starts in that version's own folder: give
  it a file you sent by its full path.
- **Files:** what git knows and what you changed travel by themselves.
  `--send PATH` adds a file git ignores, `--get 'PATTERN'` brings back files the
  job wrote. `research/`, `web/research/` and `docs/` are left out; `--need
  research/some-folder` lays one out. A job runs under your own account, but
  think before sending private data.
- **At most 17 minutes with a card** (`--minutes`). Colab takes such a machine
  back 20 to 22 minutes after its start when no browser is connected to it,
  busy or not (four of four, December 2026). Share long work out over several
  runs; what did not fit is listed at the end. A machine without a card may run
  up to 360 minutes; one was still there after 26.
- **Leaving before the end:** `--detach`, then `cloud_gpu.py wait NAME`, from
  any session. `wait` also picks up a run whose terminal was closed. With a
  card, come back before the 20 minutes are over.
- **Which card:** `--gpu G4,A100,L4,T4` is the default, in that order of trying.
  G4 is an RTX PRO 6000 (96 GB), the RTX 5090's chip family. T4 and L4 cost the least.
  `--gpu none` takes a machine without a card, for processor work. The large
  cards are often all in use; the command keeps asking until it gets one.
- `cloud_gpu.py status` shows the units left and what runs; `stop NAME` ends a
  job early.

Results land in `output/cloud-gpu/NAME/` (git ignores it): `log.txt`,
`status.json` (card, times, how busy the card was) and `files/`. The exit code
is 0 when every step passed, 1 when one failed, 2 when the job could not run.

## What it costs, and what stops it

A machine is paid for by the hour in compute units for as long as it exists.
Rates seen in December 2026, in units an hour: T4 (with 8 processor threads)
2.2, L4 2.7.

- The command stops the machine when the results are in, also after an error.
- The machine also ends itself, when its time is up or its results were not
  collected, even if the computer that started it is gone.
- Every run first looks for machines of ours that should have ended and stops
  them. It never touches a machine it did not start.
- At most 3 of ours run at once, and none starts with fewer than 200 units left.
- Colab gives an account one card at a time, the owner's own notebooks included
  (seen on a Google AI Ultra plan, December 2026). A run that finds the card
  taken keeps asking for `--wait-minutes` (default 60), so keep jobs short and
  put steps that belong together in one run. Machines without a card do not
  count.

Which machines are ours is kept in one small file each, in
`$GTOPEN_CLOUD_LEDGER` (default `/mnt/project-files/cloud-gpu/jobs` where that
shared folder exists, else `~/.cache/gtopen-cloud-gpu/jobs`).

## Setting up, once

1. On your own computer, with a browser: `python tools/cloud-gpu/sign_in.py`.
   Sign in and allow Colab. The key it copies to your clipboard can use Colab
   and see the account's address, nothing else. Treat it like a password.
2. Give it to the machine that runs `cloud_gpu.py`, one of two ways:
   - Claude Code in the cloud, in the environment's settings: a network secret of
     type *Body parameter*, parameter `refresh_token`, with
     `oauth2.googleapis.com` as its only website. The sessions can use it but
     never see it.
   - Anywhere else: the environment variable `GTOPEN_COLAB_LOGIN`.
3. If that machine's network is limited, add `colab.research.google.com` and
   `*.colab.dev` to its allowed domains (and `oauth2.googleapis.com`, unless the
   network secret has it). They do not belong in the secret.
4. `python3 tools/cloud-gpu/cloud_gpu.py status` shows your units when it works.

To take the key back: [Google account, connections](https://myaccount.google.com/connections).

## How it works

`cloud_gpu.py` drives Google's
[Colab command line tool](https://github.com/googlecolab/google-colab-cli) at a
fixed version. Programs are built where you are, for any Colab processor, and
sent with your changed files; the machine takes the rest of the checkout from
GitHub and puts it at the same path, because tests look for their data where
they were compiled. `vm_runner.py` runs on the machine and does the rest there.

Tests of the tool itself: `python -m unittest tools/cloud-gpu/test_cloud_gpu.py`.
