# AGENTS.md — working with GTOpen as a coding/analysis agent

GTOpen is a from-scratch NLHE solver: Rust workspace (`crates/solver` = CFR
engine + multiway Preflop Lab; `crates/server` = HTTP API that also serves the
`web/` UI). Read `README.md` for the architecture. This page holds what every
change needs; each part of the app has a page of its own below.

**Asked a poker question, not for a change to the code?** Then read
[skills/gtopen/SKILL.md](skills/gtopen/SKILL.md) instead: how to solve a spot with
the running app and read the answer.

## Read the page for the part you work on

Read it before you change that part, or use its API. The pages say which tests
to run, which choices are the owner's and what went wrong before.

| Working on | Read |
| --- | --- |
| Preflop Lab: game settings, API, saves, scenarios, ready-made charts, running a study | [preflop-lab.md](docs/agents/preflop-lab.md) |
| Postflop API for two and three players, locks, player models, position names | [postflop.md](docs/agents/postflop.md) |
| Browse, hand grids, hover tips, screen sizes, which tab opens | [browse-and-page.md](docs/agents/browse-and-page.md) |
| WHY: the split, its words, the hidden solve | [why.md](docs/agents/why.md) |
| Reports, turn and river reports, the report queue, batches that overlap | [reports.md](docs/agents/reports.md) |
| My Hands: reading files, the check, typed-in hands, tournaments, filters, leaks, charts | [my-hands.md](docs/agents/my-hands.md) |
| My Hands, the opened hand: replay, WHY, ODDS, SIZES, layout, OPEN IN BROWSE | [my-hands-replay.md](docs/agents/my-hands-replay.md) |
| Practice | [practice.md](docs/agents/practice.md) |
| Share solves, its relay and what may be sent | [share-solves.md](docs/agents/share-solves.md) |
| Size comparisons, warm starts, the first pass, accuracy checks, re-solves, the card's programs after a start | [solving.md](docs/agents/solving.md) |
| Solving on a Mac's GPU: what it covers, its limits, its tests | [metal.md](docs/metal.md) |
| Solving on an AMD card, a new kernel file, a new CUDA call | [solving.md](docs/agents/solving.md#amd-cards), for players [amd-cards.md](docs/amd-cards.md) |
| The installed app, its folders, the installers, the weekly release | [releases.md](docs/agents/releases.md) |
| The skill players give their AI agent (`skills/gtopen`) | [skill.md](docs/agents/skill.md) |
| The website gtopen.org | [website.md](docs/agents/website.md) |
| Older notes on the owner's computers and research drives | [machines-and-storage.md](docs/agents/machines-and-storage.md) |

How the engine works is in `docs/technical_reference.md`, the data pool in
`docs/contribute-compute.md`, the leaf nets in `tools/leafnet/README.md` and
`tools/leafnet3/README.md`, the turn net (not in the solver yet) in
`tools/turnnet/README.md`.

## Rules that hold everywhere

- GitHub checks that a pull request builds, lints and is formatted, and runs
  the page tests (`node --test tools/test_*.mjs`). It runs the Rust tests only
  before a weekly release, so run the ones the part's page names, and say which
  you ran. The one exception: code that only ARM processors run (Macs) is tested
  on every pull request by the job "ARM code (Macs)" in `check.yml`. Name the
  tests of any new such code there.
- A file that ships with the app is opened through `solver::files::shipped`:
  the installed app does not run in a checkout.
- What the pages mark with a name or as the user's wish ("Pan, 2026-12-17",
  "the user's choice") is what the owner asked for. Do not undo it without
  asking.
- The app picks the best way to solve by itself: no technical settings for
  users. Variables such as `SOLVER_WARM` are switches for tests.
- Do not name other solvers anywhere on GitHub: files and their names, pictures,
  commits, pull requests, replies (the owner's wish, 2027-01-01). Say what the
  thing is instead: "another solver", "a folder of ranges", "a tree as text".
- This repository is public. The ready-made charts (`cache/rangelab/`) and
  everything a user keeps in `saves/` never go into it.
- A new note goes on the page of its part, not here. Add a line here only when
  every change needs it, and correct a note in place when it stops being true.

## Current workspace (user cleanup, 2026-10-30)

- Keep one working checkout at `X:\Dev\GTOpen` and one local research data folder
  at `X:\Dev\GTOpen-research`. The running app uses the main checkout.
- Useful source, benchmark tools, the dashboard and bounded reports belong in Git.
  Raw dumps, saved research fixtures, build outputs and preserved checkout files
  stay in the research data folder. Do not upload raw dumps or commit runtime caches.
- `research/` and `web/research/` hold reports, scripts, figures and the files they
  link to. The raw records that used to be there (86,660 files, 4.2 GB) left on
  2026-12-26 because every new user downloaded them and their long names stopped
  `git clone` on Windows (issue 325). `research/README.md` says how to get them
  back. Keep new paths under 150 characters.
- The previous `GTOpen-fix` and `GTOpen-gpu-research-20261016` checkouts were
  preserved on GitHub before retirement. The unfinished adaptive-HERO changes
  are archived at `archive/unfinished-hero-fix-20261030`; they are not an accepted
  application fix. The active local and GitHub branch is `master`.
- Read `research/postflop-gpu-20261016/workspace-layout.json` before continuing
  GPU research. Historical inputs, hashes and absolute paths remain immutable.
  Do not rewrite frozen custody records to make an old run appear current.
- New bulk output goes to X:. Keep the old S: archive read-only and do not
  access the retired T: drive. These current rules supersede the historical
  storage and old desktop-path notes in `docs/agents/machines-and-storage.md`.
  Research is stopped after E127; workspace cleanup does not resume experiments
  or change the accepted E080 solver.

## Build / run / test

```bash
cargo build --release -p server --features gpu   # the desktop: native Windows + CUDA (see README "Windows")
GTOpen.cmd                                       # Windows launcher: builds, puts nvrtc on PATH, serves :3737, opens the browser
cargo test --release -p solver                   # full suite; keep green
cargo test --release --features gpu --test gpu --test preflop_gpu -- --test-threads=1   # GPU equivalence suites
cargo test --release --features gpu -p solver --lib multiway -- --ignored --test-threads=1   # three-player GPU tests (ignored without a card)
```

- No card in this machine, or the owner's card should stay free: put
  `python3 tools/cloud-gpu/cloud_gpu.py run --` in front of either GPU line.
  It builds here, runs on a rented Colab card, brings back the log and stops
  the machine (`tools/cloud-gpu/README.md`). A speed given for a particular
  card, and anything about Windows, is still measured on that computer.

- Every build is for the processor of the machine that builds
  (`.cargo/config.toml`: `-C target-cpu=native`), except the installers
  ([releases.md](docs/agents/releases.md)). Results
  are the same to the last bit (the saved solve of a turn spot has the same
  SHA-256 with and without it, in the cloud and on the 5950X); the processor
  parts of a solve are faster (5950X: bench flop, 60 rounds on the CPU, 37.0 s
  to 30.6 s). `RUSTFLAGS`, even empty, replaces the list: set
  `RUSTFLAGS="-C target-cpu=x86-64"` to build a program for another machine.
  Changing the flags rebuilds every crate once.

- Only ONE preflop session lives at a time; building a new spot replaces it.
  Free a large session by building a tiny spot first, or restart the server.
- Desktop maintenance authorization (user, 2026-09-08): perform routine local
  rebuilds, server starts/restarts and session restoration without asking again.
  Preserve current work: wait for active solves, save both sessions, verify the
  target process and check restored results. This does not authorize bypassing
  tool/system restrictions; report a continuing block if no permitted route exists.

## Versions and the change log

The newest entry of `CHANGELOG.md` (repo root) IS the app's version and release
date. Nothing else holds a version number: the server reads the file on each
page load (GET `/api/version`, `crates/server/src/version.rs`) and the header
shows it as a link to the change log (`web/js/version.js`).

Every pull request that changes what a user of the app sees or gets (the web
UI, the server, solver results or speed, a shipped net) adds an entry at the
top of `CHANGELOG.md`, above the previous one:

```markdown
## 1.0.1 - 2026-11-19

- One plain line per change, written for a poker player, not a developer.
```

- The heading format is exact: `## X.Y.Z - YYYY-MM-DD` (plain hyphen, today's date).
- Which number goes up: the last for fixes and small tweaks, the middle for a
  new feature (last back to 0), the first only when Pan says so.
- If master gained an entry while your branch was open, merge master and take
  the next number; keep both entries, newest on top.
- No entry for research tools, the data generator, tests or docs alone.
- The page and the change log are read from disk, so a `git pull` alone
  updates them, while the server keeps running old code until it is rebuilt
  and restarted (`GTOpen.cmd` reopens a running server without rebuilding).
  When the page starts to need something new from the server (a reply field,
  an endpoint), raise `SERVER_LEVEL` (`crates/server/src/version.rs`) and
  `NEEDS_SERVER_LEVEL` (`web/js/version.js`) together: the header then shows
  "restart GTOpen" to anyone whose running server is older. New page code must
  also cope with a reply from an older server (a missing field is not a crash).
- Checks: `cargo test -p server version` and `node tools/test_version.mjs`
  (a heading that does not parse would leave the app on the old version).
