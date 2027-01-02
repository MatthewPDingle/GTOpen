# Notes for developers

For installing and using the app, start with the [README](../README.md). For working in this repository as a coding agent, read [AGENTS.md](../AGENTS.md).

## Layout

| Path | Contents |
| --- | --- |
| `crates/solver` | The Rust engine: the postflop solver, the Preflop Lab and the CUDA kernels |
| `crates/server` | The local HTTP server and API; it also serves `web/` |
| `crates/desktop` | The installed app for Windows and Mac: starts the server and shows the page |
| `installer` | Builds and checks the two installers; [the weekly release](agents/releases.md) |
| `web` | The browser page: plain HTML, CSS and JavaScript modules, no build step |
| `tools` | Launchers, page tests (`test_*.mjs`), the data generator and the leaf-net training harness |
| `research` | Reports, scripts and figures from performance and modeling studies; [where the raw records are](../research/README.md) |
| `docs` | Guides and reference |

[Engine, runtime settings, CLI and API](technical_reference.md) is the main reference.

### Using the solver crate on its own

`crates/solver` does not build from `crates/` alone. It compiles in three files from
other folders, so a sparse or vendored checkout needs these as well:

- `tools/datagen/mixes.json`
- `cache/contextual/ignition-nl10-reraise-v1.json`
- `research/preflop-evolution/behavior/pass3/evidence-metadata.json`

Keep `.cargo/config.toml` too: it builds for your own processor, which makes CPU solves
faster. The Preflop Lab also reads its models from `cache/` when it runs, relative to
the working directory.

### The whole history

The README's `git clone --filter=blob:none` brings every commit but only the current files. Git
downloads an old version of a file when a command asks for it, so `git log` works at once, while
`git blame` or an older commit needs a connection. `git fetch --refetch --no-filter` brings
everything at once (more than 1 GB). `--depth 1` is no good for a copy that is kept: once a
branch older than the copy is merged, the next `git pull` downloads the whole history. On Windows run
`git config core.longpaths true` before checking out a commit older than 26 December 2026:
those hold research records with very long file names.

## Tests

```sh
# CPU tests
cargo test --release -p solver

# GPU integration tests (NVIDIA; for an AMD card write rocm instead of gpu)
cargo test --release --features gpu --test gpu --test preflop_gpu -- --test-threads=1

# Three-player GPU tests (marked ignored, so the plain command skips them)
cargo test --release --features gpu -p solver --lib multiway -- --ignored --test-threads=1

# Page tests, one file each
node tools/test_version.mjs
```

### Using the app at random

`node tools/random_use.mjs api` asks a server of its own for two minutes: spots, locks,
solves, saves, walks through the trees, in any order and sometimes several at once. It
checks what has to be true of every answer: a hand's shares add up to 1, the players'
EVs to the pot, a save gives back the same play. `node tools/random_use.mjs page` clicks
and writes on the page in Chrome and looks for errors. `--seed` and `--seconds` say which
way and how long. What goes wrong is told with the last things done before it. Try a few
seeds after a change of the server's sessions or of a whole tab: what several features do
to each other is seldom in a test of one of them.

### Using the app on a graphics card

`node tools/app_check.mjs` goes through the app in one order, as a person would, on the
card of this computer: a wide flop looked at in Browse while it is solved, STOP, a save, a
lock, a report, three players on a flop too big for the card, the Preflop Lab. It takes
about 20 minutes (`quick`: small spots, a few minutes), prints how long everything took,
and counts what did not end on the card or looks wrong. The tests above show that a card
computes the right numbers, this one that the app gets along with it.

## Versions

The newest entry of [CHANGELOG.md](../CHANGELOG.md) is the app's version. Every change a user of the app can see adds an entry on top. The rules are in [AGENTS.md](../AGENTS.md#versions-and-the-change-log).

## Research records

| Topic | Where |
| --- | --- |
| Performance | [GPU benchmarks](../research/autoresearch/gpu-pass.md) · [Preflop performance results](../research/autoresearch/passes/03-preflop-20260910/README.md) · [Research setup](../research/autoresearch/setup.md) |
| Preflop modeling | [Preflop research](../research/preflop-evolution/README.md) · [Contextual preflop](contextual_preflop.md) · [Contextual postflop](postflop_contextual_model.md) |
| Leaf net | [Contribute compute](contribute-compute.md) · `tools/leafnet/README.md` |

### Local workspace and GPU research

The maintainer's desktop uses two folders:

| Folder | Contents |
| --- | --- |
| `X:\Dev\GTOpen` | The application, source, research tools, dashboard and published reports. This is the only working Git checkout. |
| `X:\Dev\GTOpen-research` | Raw dumps, saved research fixtures, build outputs and checksum-verified backups. These stay local. |

The current application and consolidated reports are on
[`master`](https://github.com/MatthewPDingle/GTOpen/tree/master).
The [postflop GPU dashboard](../web/research/postflop-gpu-20261016/index.html),
[experiment ledger](../research/postflop-gpu-20261016/experiments.md) and
[workspace record](../research/postflop-gpu-20261016/workspace-layout.json) explain the results and retained local evidence.
Open the dashboard through the local server at `/research/postflop-gpu-20261016/`.
Its evidence links open the files on GitHub, in the last commit that had them.
Links marked **local dump** require that desktop's research data; the raw dumps are not distributed through GitHub.

The former `GTOpen-fix` and `GTOpen-gpu-research-20261016` checkouts are preserved as archive tags:
[`archive/unfinished-hero-fix-20261030`](https://github.com/MatthewPDingle/GTOpen/tree/archive/unfinished-hero-fix-20261030)
and [`archive/research-through-E127-20261030`](https://github.com/MatthewPDingle/GTOpen/tree/archive/research-through-E127-20261030).
The adaptive-HERO fix is unfinished and is not applied to the running app.
Historical research records retain their original paths and hashes; consult the workspace record before attempting to replay them.

The active research tools default to the local `GTOpen-research/postflop-gpu-20261028` data folder.
Set `GTOPEN_RESEARCH_DIR` to choose a different data directory for a new, explicitly started research pass.
The older archive on `S:` is read-only; the retired `T:` paths are historical references.
