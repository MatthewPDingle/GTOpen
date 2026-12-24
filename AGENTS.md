# AGENTS.md — working with GTOpen as a coding/analysis agent

GTOpen is a from-scratch NLHE solver: Rust workspace (`crates/solver` = CFR
engine + multiway Preflop Lab; `crates/server` = HTTP API that also serves the
`web/` UI). Read `README.md` for the architecture; this file is the agent
quickstart. Recent study outputs and a findings summary live in
`C:\Storage\dev\coinpoker\gtopen-studies\` (Windows) — read `FINDINGS.md` there
before redoing analysis that already exists.

## Current workspace (user cleanup, 2026-10-30)

- Keep one working checkout at `X:\Dev\GTOpen` and one local research data folder
  at `X:\Dev\GTOpen-research`. The running app uses the main checkout.
- Useful source, benchmark tools, the dashboard and bounded reports belong in Git.
  Raw dumps, saved research fixtures, build outputs and preserved checkout files
  stay in the research data folder. Do not upload raw dumps or commit runtime caches.
- The previous `GTOpen-fix` and `GTOpen-gpu-research-20261016` checkouts were
  preserved on GitHub before retirement. The unfinished adaptive-HERO changes
  are archived at `archive/unfinished-hero-fix-20261030`; they are not an accepted
  application fix. The active local and GitHub branch is `master`.
- Read `research/postflop-gpu-20261016/workspace-layout.json` before continuing
  GPU research. Historical inputs, hashes and absolute paths remain immutable.
  Do not rewrite frozen custody records to make an old run appear current.
- New bulk output goes to X:. Keep the old S: archive read-only and do not
  access the retired T: drive. These current rules supersede the historical
  storage and old desktop-path notes below. Research is stopped after E127;
  workspace cleanup does not resume experiments or change the accepted E080 solver.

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
  (`.cargo/config.toml`: `-C target-cpu=native`). GTOpen is compiled where it
  runs, so nothing is shipped that an older processor could not start. Results
  are the same to the last bit (the saved solve of a turn spot has the same
  SHA-256 with and without it, in the cloud and on the 5950X); the processor
  parts of a solve are faster (5950X: bench flop, 60 rounds on the CPU, 37.0 s
  to 30.6 s). `RUSTFLAGS`, even empty, replaces the list: set
  `RUSTFLAGS="-C target-cpu=x86-64"` to build a program for another machine.
  Changing the flags rebuilds every crate once.

- Home desktop (2026-09): Windows 11, Ryzen 5950X (16 solver threads), 128 GB,
  RTX 3090 (24 GB). Repo at `T:\Dev\GTOpen`; nvrtc DLLs in `.cuda-nvrtc/`
  (pip wheel, gitignored). Everything runs on the GPU: postflop solves,
  reports, the Preflop Lab with calibrated realization, profiles/locks/hero.
  Current performance: `research/autoresearch/gpu-pass.md`. On the measured
  RTX 3090 cases, preflop 6/8 uses 503/1309 MB and compressed postflop
  rainbow/two-tone uses 5906/3624 MB. These are workload-specific device
  allocations; UI VRAM is a conservative estimate and the final plan may be
  smaller. Actual fit is checked at solve time; oversized or unavailable
  CUDA falls back to CPU and reports retain the chosen engine.
- Laptop notes (kept for the road): WSL server reachable at
  `http://localhost:3737` via `wsl -d Ubuntu-22.04 -- bash -lc "cd ~/dev/gtopen && ./target/release/gto-server"`;
  8 threads, ~0.4–1.5 it/s on 0.5–1.5M-node preflop trees; set
  `PREFLOP_MAX_ARENA_MB=2600` for batch studies (the dynamic cap never
  rebounds after a big session is freed; known issue).
- Only ONE preflop session lives at a time; building a new spot replaces it.
  Free a large session by building a tiny spot first, or restart the server.
- Desktop maintenance authorization (user, 2026-09-08): perform routine local
  rebuilds, server starts/restarts and session restoration without asking again.
  Preserve current work: wait for active solves, save both sessions, verify the
  target process and check restored results. This does not authorize bypassing
  tool/system restrictions; report a continuing block if no permitted route exists.
- The laptop had a cron autosyncing this repo to GitHub every 30 min; the
  desktop pushes by hand (SSH remote). If both machines are live, make sure
  the cron is off or it will fight the desktop's pushes.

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

## Preflop Lab HTTP API (the analysis workhorse)

All POST bodies/responses are JSON. Request bodies reject unknown keys with
a 422 (a misspelled field used to be silently defaulted into a different
game). Config shape (see `PreflopConfig` in
`crates/solver/src/preflop/mod.rs`):

```json
{"positions":["UTG","HJ","CO","BTN","SB","BB"],"stack":100.0,
 "posts":[0,0,0,0,0.5,1.0],"ante":0.0,"limp":true,
 "open_raises":[2.5],"raise_mults":[3.0],"max_raises":4,"add_allin":false,
 "rake_pct":5.0,"rake_cap":10.0,"no_flop_no_drop":true,
 "realization":"calibrated","call_only_seats":[],
 "open_raises_by_seat":null,"raise_mults_by_seat":null}
```

- The Preflop Lab form takes every amount in bb, the blinds too (small blind
  0.4 and big blind 1 for $2/$5). Saved scenarios from before 2026-11-16 hold
  the stakes in `smallBlind` / `bigBlind` (2 and 5); only their ratio is used,
  so both convert to the same `posts`. API config remains normalized. Old saves retain their
  original posts. Call action `to` remains the total, while UI labels show
  the incremental call/completion, excluding antes. Every UI size is in bb:
  a raise shows its total ("3-bet 11 bb") with the multiple of the raise
  it faces as a note in brackets ("2.75x", or "3x + callers" when
  `caller_extra` added the callers' money); `web/js/preflop_actions.js`,
  `node tools/test_preflop_actions.mjs`.
- Built-in scenarios for poker sites (`web/js/preflop_sites.js`,
  `node tools/test_preflop_sites.mjs`): one scenario per stake for CoinPoker,
  GGPoker, PokerStars, WPT Global, iPoker and Winamax, made from one row per
  stake (`SITES`: blinds, rake percent, and the cap in the site's money as
  its own rake page lists it for five or more players; the scenario's cap is
  that in bb). The comment over each site says where its numbers come from
  and what is a choice of ours (the raise sizes everywhere; WPT Global's 100
  bb and no limps). A scenario with a `site` is listed under that site's name in the
  Scenario box (`renderScenarios`), the others under "built-in". Sites change
  their rake: when one does, change its rows and say so in the change log.
  A table's own rules (an ante, a forced straddle) are best read off a
  screenshot of the lobby or table, not an old hand history.
- Rake type (the form's "Rake type", `web/js/preflop_rake.js`,
  `node tools/test_preflop_rake.mjs`): No Flop, No Drop is the default
  (`no_flop_no_drop: true`); Full is `no_flop_no_drop: false` and rakes every
  pot; GG Network is `no_flop_no_drop: true` plus `rake_threebet: true`, which
  rakes a preflop fold-out once the line had a 3-bet or more (`PNode.raises
  >= 2`, open = raise 1), on the matched pot only. Any raise counts, including
  an all-in too small to reopen the betting. Postflop pots are raked the same
  way under all three. GG games save as `GTOPREFLOPB` (preflop v11, a superset
  of the splash v10), which older binaries refuse; the page asks for a restart
  before building one (`unsupportedPreflopFeatures` in `web/js/version.js`:
  GG Network rake alone needs server level 21, the new raise sizes and a big
  blind ante need 8 and a splash pot 12), never sends `rake_threebet` with
  `no_flop_no_drop: false`, and with rake 0 (including ICM's forced zero)
  sends the plain No Flop, No Drop game, which needs neither the restart nor
  the `GTOPREFLOPB` format.
- Seat names come from the page (`positionsFor` in `web/js/seat_names.js`,
  `node tools/test_seat_names.mjs`); the engine treats them as plain labels.
  The seat before HJ is `LJ` (UTG when it is the first seat). Up to 1.14.3 it
  was `MP` at 7 and 8 players, and older saves, sessions and scenarios still
  say so: the page reads them as LJ on arrival (`readSeatView`,
  `readSeatGame`, `readSeatScenario`, hooked in `web/js/api.js`), nothing on
  disk changes. Nine players keep MP (the seat before LJ). The straddling
  seat shows as "UTG (str)" in the Preflop Lab's results and in Browse's
  preflop boxes (`straddleLabel`); that is display only, because the page
  tells seats apart by name.
- `max_raises` counts ALL raises (open=1 … 5-bet=4). Re-raise TO = to_call ×
  mult, min-raise clamped; sizes ≥ `allin_threshold` of the stack become
  jams (API default 0.85). The form sets it with "Jam if a raise commits
  over [30] % of stack": 30 for new games and the built-in scenarios, sent a
  hair above (0.300000001) so a raise to exactly 30% stays a raise; empty
  sends 1 (off); a scenario saved before the box existed keeps 85
  (`web/js/preflop_jam.js`, `node tools/test_preflop_jam.mjs`).
- The last raise `max_raises` allows can never be re-raised, the all-in
  included, so it always sees a flop when called and a solve raises hands it
  would otherwise call with. To study a raise, allow one more than it; with
  the jam rule that extra raise is usually just an all-in. See "The raise
  cap" in `docs/technical_reference.md`.
- Per-seat overrides: `open_raises_by_seat`/`raise_mults_by_seat` (len-6 lists
  of lists; empty inner list = use global). Lets one seat explore a size menu
  while others stay pinned. `call_only_seats` bans raising for listed seats.
- `realization`: new UI scenarios use "leafnet" with `leaf_net: "v4"`
  ("learned flop values", on by default since 2026-11): the balanced model
  plus a net's correction at heads-up flop leaves, trained on exact flop
  solves. Since 1.56.0 a new game without tournament payouts also names
  `leaf_net_3p: "v1"`, the three-player leaf net (`preflop/leaf3.rs`,
  `tools/leafnet3`), which corrects the check-down value of flops three
  players see; such a game saves as `GTOPREFLOPC` (v12). The page sends it
  only to a server of level 29 or more (`createLeafNet` in
  `web/js/preflop_leafnet.js`, `node tools/test_preflop_leafnet.mjs`), and a
  loaded game keeps what it names, so older saves stay check-down games.
  Four or more players on a flop are still a check-down. Since 1.70.0 a new
  game WITH tournament payouts names `leaf_net_icm: "v1"`, the payout net
  (`preflop/leaf_icm.rs`, `gpu/leaf_icm.cu`, trained by
  `tools/leafnet/money.py`), which corrects two-player flops for what prizes
  and bounties change and is exactly zero for chips; such a game saves as
  `GTOPREFLOPE` (v14) and needs a server of level 38. The card test is
  `leaf_tests`; change the processor and the card code together.
  Through the API a game can also use "balanced"
  (relative class priors, pot-conserving HU shares, explicit configured
  rake, charged once on the pot at the flop). Neither is a newly trained
  rake-free model. "calibrated" retains embedded training rake;
  "static" (the API omission default) and "raw" retain legacy behavior.
  See `docs/preflop_balanced_model.md`. Optional `fourbet_mults` and
  `fourbet_mults_by_seat` split later raises from the 3-bet menu; omission
  retains the original all-round multiplier inheritance. These features
  save as v4, which older binaries refuse.
- Sizes that follow the action (all off unless set; the UI's built-in
  scenarios turn them on): `limper_extra` (bb added to every open per limper
  already in), `caller_extra` (1 = a re-raise adds what the callers of the
  raise it faces put in: 3x an open of 3 over two callers is 9 + 3 + 3),
  `raise_mults_oop` / `fourbet_mults_oop` (multipliers for a seat that acts
  before the raiser on the flop; a seat's own by-seat list still wins). The
  number of sizes per spot is unchanged. Such games save as v7. See "Sizes
  that follow the action" in `docs/preflop_balanced_model.md`; tests in
  `crates/solver/tests/preflop_situational_sizing.rs` and
  `node tools/test_preflop_sizing.mjs`.
- Antes: `ante` is dead money from every seat, `bb_ante` (default 0) dead
  money from the big blind alone (the form's "Paid by" choice). Both are paid
  on top of the stack. Compare what seats BET with `ante_of(seat)` taken off,
  never raw `invested`. A big blind ante saves as v8. See "Antes and the big
  blind ante" in `docs/technical_reference.md`; tests in
  `crates/solver/src/preflop/bb_ante_tests.rs` and
  `node tools/test_preflop_ante.mjs`.
- Splash pots: `splash` (default 0, the form's Splash box) is money the card
  room adds to the pot before the deal. No seat pays it: it is in every
  node's `pot` and in no seat's `invested`, so never rebuild a pot by summing
  `invested` (use the node's `pot`, or `pot_of`). The winner of the hand
  takes it, a preflop fold-out included; it is raked with the pot; not with
  ICM. Saves as `GTOPREFLOPA` (v10). See "Splash pots" in
  `docs/technical_reference.md`; tests in
  `crates/solver/src/preflop/splash_tests.rs` and
  `node tools/test_preflop_splash.mjs`.
- Bounties: `icm.bounties` (`{seats, elsewhere, paid, start?}`, the payouts'
  unit; the form counts in starting bounties) adds the bounties taken and a
  chip share of the ones left to every ICM outcome (`icm/bounty.rs`,
  `Endings` in `preflop/icm.rs`). `EquityTable` counts a tie as half a win,
  which pays half a bounty that nobody won: two-player all-ins take the split
  apart with `TieTable`, on the CPU in `icm_add_split`, on the GPU in
  `pf_icm_split`. Any new kernel that prices an all-in must do the same.
  Saves as `GTOPREFLOPD` (v13). After the flop `PostflopIcm.bounties` does
  the same in `IcmPricer` for two and three players (`takers` says who won
  the busted player's last chips). Not in My Hands yet.
  See "Bounties" in `docs/technical_reference.md`; tests in
  `crates/solver/src/preflop/icm/tests.rs` and
  `node tools/test_preflop_bounties.mjs`.
- New games use `coupled_deck_v1` for 3+ live-player leaves: 1,024 deterministic
  latent-strength samples (seed 90210), whole-pot shares net configured rake,
  no positional realization multiplier. This is not a shared physical deal;
  overlapping premium ranges still expose large card-removal errors. Do not
  claim full multiway postflop solving or exact equity. Legacy saves retain
  `legacy_product`; RE-SOLVE preserves that model. Build a fresh game to change
  models. V2 saves require model metadata and are refused by old binaries.

Endpoints (prefix `/api/preflop/`): `estimate` (tree size preflight), `spot`
(build), `solve` `{"iterations":N}` (stops early when `gap_total` — the BR
gaps summed over the seats still LEARNING; a frozen/ruled seat's gap is its
bleed and never converges — drops below `target_gap`), `status`
(state/iteration/per-seat `gaps`+`evs` in bb/hand/`hero`/`frozen`;
`realization_note` is non-empty when "calibrated" could not load its fit and
the HU game was priced with the static model; `multiway_equity_model` identifies
the active continuation version), `session` (GET: the live game —
config, seats, iteration, hero/frozen, state), `stop` (returns at once; the
solve then ends with one last accuracy check, so `gaps` and
`accuracy_iteration` belong to the strategies it leaves; until `state` leaves
"running", `status` has `stopping: true` and, during that check, `phase:
"final_check"`; a build or load over a running solve skips the check),
`node` `{"path":[i,j,...]}` (action indices; returns actor, actions+freqs,
`strategy` as na×169 action-major flat array, per-class reach), `generate`
`{"seat":i,"stats":{...},"name":"..."}` (stat-driven profile from the CURRENT
solved equilibrium — solve a baseline first; returns `profile` + `implied`
readback), `table` `{"seats":[{"frozen":bool,"profile":obj|null}...]}` (rule
seats; a table where all non-hero seats are ruled makes a plain solve = hero
max-exploit; 409 while running), `hero`, `lock`/`unlock`, `save`/`load`/`saves`
(named baselines — save solved baselines, reloading beats re-solving),
`export` (send a HU flop node to the postflop solver).

`HudStats` for `generate`: `vpip, pfr, threebet, fold_to_3bet, squeeze,
fourbet?, flatten` (naiveté 0..1), `raise_size` ("min"/"max"), and measured
overrides `cont_vs_raise?` / `cont_squeeze?` (use these — the VPIP-derived
blend can't express sticky pools). Class order for 169-vectors: index
`= hi*13+lo` for suited, `lo*13+hi` for offsuit, and `rank*14` for pairs; see
`class_parts()` in `crates/solver/src/preflop/equity.rs`.

Archetypes (GET `/api/preflop/archetypes`) include the built-in generated
ones and the measured "Data · <type>" entries from `cache/archetypes.json`
(seven preflop types × optional `· station` / `· folder` postflop
modifiers; see `docs/player_types.md`). `HudStats` also takes the first-in
rates `open_raise?` / `open_limp?` and the vs-limpers rates `iso_raise?` /
`limp_behind?` (percent); blank falls back to PFR and VPIP − PFR, which
over-limps regs. Range ORDER comes from `preflop/reference.rs` (a clean
9-max reference solve: open / call / 3-bet propensity per class, regenerate
with `cargo run --release -p solver --example reference_order`), blended
toward raw card appeal by naiveté — never from the current solve.

The player-model editor paints these ranges by hand ("The ranges this player
plays"). Its brush is a mix: a percent each for call, raise and jam, the rest
folds (checks where checking is free), and a click or drag gives every hand
exactly that mix. A name (FOLD / CALL / RAISE / JAM) sets a brush that only
does that; right-click copies a hand's mix into the brush. A `BucketPolicy`
already stores `call` / `raise` / `jam` per class, so this is page-only
(`web/js/preflop_brush.js`, `node tools/test_preflop_brush.mjs`).

### Pre-solved GTO charts (Range Lab data)

The Preflop Lab's "Ranges from" choice can walk ready-made charts instead of
solving. The app calls them "Pre-solved GTO charts" everywhere a user reads
(never "Range Lab", which nobody outside the project knows, and no longer
"Canonical GTO charts"); the other choice reads "GTOpen's solver (Leafnet
model)". The charts come from
Pan's Range Lab trainer and code names keep `rangelab`
(`web/js/rangelab_ref.js`, `crates/server/src/rangelab.rs`). The data
is private and is NEVER committed (this repo is public): the
server reads `data.js` / `cash-data.js` / crawl JSON from `cache/rangelab/`
(gitignored) and `../Range Lab/` (`X:\Dev\Range Lab`), or the `;`-separated
folders in `GTOPEN_RANGELAB_DIR`, and reloads when those files change.
Endpoints: GET `/api/preflop/rangelab` (files, games, open sizes/stages with
their depths), `rangelab/node {tag, variant, depth, path, extend?}` (the charts
walked as a preflop tree, shaped like `/api/preflop/node`; seats without a
chart fold when later charts assume it, `extend` follows those folds and
returns the longer `path`) and `rangelab/export {…, rake_pct, rake_cap}` (a
heads-up flop in the `/api/preflop/export` shape). A seat folded that way has
`forced: true` in the history; the ribbon shows it as "no chart" / "Auto-fold"
with a tooltip saying why. The app no longer shows a chart under a solved grid;
the endpoints that served it remain for scripts: POST `rangelab/situations
{tag, variant, depth}`, `rangelab/spot {id}` (actions, `strategy` na×169 in
GTOpen class order, `ev_loss` in bb, `reach`) and `rangelab/match {tag,
players, line:["F","R",…], stack, open_to?}` (same kind-only action history,
then nearest open size and depth). Charts are
8-max cash (10% live rake; straddle game), 9-max chip-EV and 8-max ICM
tournaments, so they are a shape reference, not the same game as a GTOpen solve.

## Postflop API (heads-up solver)

`/api/spot` (build; refuses over-budget trees), `/api/solve`, `/api/status`,
`/api/node` (per-hand strategy/EV/EQ; `valid` = blocker-adjusted opponent mass —
weight range aggregates by reach×valid or EV_OOP+EV_IP≠pot), `/api/exploit`
(best response), `/api/lock` (node locking; `lock_path_own: true` also keeps the
locked player's own earlier decisions on the line as solved, `lock_path: true`
keeps both players'), GET `/api/locks/list` (every lock with its path, player,
actions and reach-weighted frequencies; the Browse tab's list of locks) and
POST `/api/locks/clear` (one undoable edit), `/api/save`|`load`, `/api/runouts`,
`/api/reports/*` (batch flop reports; `/api/reports/lines {name, line}` reads a
finished report at any node — `a<i>` per action, `c` per any-card step). The
web UI at :3737 drives all of it. `/api/stop` returns when the solve has ended;
a stopped solve measures its exploitability once more, so `exploit_pct` and the
last `history` point belong to the iteration it stopped at.

Three-player postflop (`crates/server/src/multiway_api.rs`, solver in
`crates/solver/src/multiway/`): `/api/mw/spot` takes `{board, ranges[3],
starting_pot, stacks[3], sizes[3 streets]{bet, raise}, rake_pct, rake_cap,
max_raises, allin_threshold (a percent), add_allin, seats[3]?, icm?}`;
`/api/mw/solve` (adds `engine`: `auto|gpu|cpu`, `algorithm`), `stop`, `status`
(echoes `spot_request`), `node {path}` and `exploit {path, exploiter}` in the
heads-up reply shapes with three `players` (plus `put`, `live`, `ev_skipped`),
`save|load {name}`, `saves`. No locks, runouts or reports. ONE postflop spot is
loaded at a time: `/api/spot`, `/api/load`, `/api/mw/spot` and `/api/mw/load`
each drop the other kind's session. Per-hand `eq` is showdown equity against
both other ranges; EVs are pot-share, so the three range EVs sum to the pot
without rake. On big trees EVs at root-street nodes are cut back (`ev_skipped`:
`others` = actor only, `all` = none). The page (`web/js/api.js`) routes the
same calls by which kind is loaded; the Players switch on Setup/Solve Postflop picks
the kind to build (`node tools/test_three_players.mjs`).

Player models after the flop (`PostflopStats`, `crates/solver/src/query.rs`;
used only by Play as model, `/api/profile_locks`, and vs-villain reports):
`cbet[3]`, `fold_to_bet[3]`, `raise_bet`, then `lead` (bets first into the
player who made the last bet or raise and has not checked since) and `stab`
(bets without the initiative once that player checked, this street or by
checking the last one through, or when nobody raised), and `bet_pct`, the
usual bet in percent of the pot: all bet and raise mass goes to the size on
the menu nearest to it (a raise is measured against the pot after the call;
a tie goes to the smaller size), and each hand first moves all its solved
betting onto that size, so who bets follows the solve at any size. All three
are optional: without them `donk` serves both rates and `bet_size`
("min" / "max") picks the smallest or largest size, which is how every
profile saved before 2026-11-29 keeps playing until it is edited. The
built-in types carry all three (judgment, not measured); the "Data ·" types
do not. Page logic: `web/js/postflop_context.js`,
`node tools/test_postflop_context.mjs`; solver tests in
`crates/solver/tests/postflop_profile.rs`.

Position names of a two-player spot (BB, BTN; `web/js/positions.js`,
`node tools/test_positions.mjs`): `/api/spot` takes an optional
`positions: [first to act, last to act]`. They are labels only, never part of
the tree or the page's spot fingerprint. The server keeps them on the
session's `spot_request` (echoed by `/api/status`), `POST /api/spot/positions
{positions}` renames the loaded spot without a rebuild, and `/api/save` writes
them to the save header (`Solver::positions`; older saves load without). The
page fills them from a Preflop Lab export or the two SETUP boxes, and Browse
(`posLabel`) falls back to OOP / IP for a player with no name.

Browse's COMPARE tab (`web/js/range_compare.js`, `renderComparePanel` in
`browse.js`, `node tools/test_range_compare.mjs`): the ranges side by side at
the node on screen, in the panel under the actions. Four rows (combos, EV,
equity, EQR) come from `rangeStats`, which the cards beside the equity graph
use too, so the two cannot disagree; seven rows are the equity buckets of
`EQA_LABELS` (`eqaKey` in `classify.js`, the FILTERS tab's rule), the share of
each range by reach. Two players face each other across the row's name with
bars growing out from the middle; three get a column each, and a folded
player's column is empty. A bucket row is a filter row (`.cmp-row[data-key]`:
point to preview, click to keep), and the numbers stay the whole ranges'
whatever filters are on. Page only.

Hover tips on the hand grids (the Browse combo popup `#hand-pop` and the
Preflop Lab cell tip) are placed by `web/js/tip_place.js`
(`node tools/test_tip_place.mjs`): inside the grid's own panel, so never over
the panel beside it; never on the hovered hand; on a side that covers no hand
of the range when there is one (`.cell.empty` is free space), else on the
usual side (Browse right, Lab below) unless another covers two hands less.

Text on the hand grids (`.cell .tag` the name, `.cell .sub` the number) is
plain black or plain white, no outline and no shadow (the user's choice,
2026-11-29): `web/js/cell_text.js` (`node tools/test_cell_text.mjs`) picks the
one that reads better on what the cell shows behind that piece of text, and
splits the letters only where no single colour reads (half on a bright bar,
half on the dark cell). It reads the `.bars` / `.fill` inline styles the grid
code wrote, so a grid only calls `paintGridText(grid)` after painting (or
`paintCellText(cell)`); a new way of filling a cell must stay readable from
those inline sizes and colours. The EV / EQ combo tiles use `textOn(colour)`.

Tablets and unfolded foldable phones get the desktop page, not the
narrow-window one (the user's wish, 2026-12-01): `web/js/viewport.js`
(`node tools/test_viewport.mjs`), a plain script in `<head>`, sets the
viewport tag to `width=1640` when the screen's short side is 600 CSS pixels
or more and the screen is narrower than that, so the browser lays the desktop
page out and shrinks it to fit. 1640 sits above the widest narrow-window rule
in `app.css` (1600px); a wider rule needs that number raised, and the test
says so. Normal phones keep `width=device-width`; desktop browsers ignore the
tag. When the screen changes under an open page (the phone is unfolded), the
tag names the fitting scale once so the browser zooms out to the whole page.

The page opens on the Preflop Lab (the user's wish, 2026-12-03), whatever the
server holds: `web/js/start_tab.js` (`node tools/test_start_tab.mjs`). Only a
refresh of the page keeps the tab it was on (kept in `sessionStorage`, read
with the navigation type `reload`), and a `/#line=...` link opens Browse.
Do not send a fresh open to another tab because a solve is finished.

Browse's WHY view (why a hand bets; `crates/solver/src/reasons.rs`,
`crates/server/src/why.rs`, `web/js/why.js`): with both strategies fixed a
hand's value is linear in the other player's reach, so `POST /api/why {path,
base?, target?, groups}` values every hand against each piece of that range (a
combo with its suit twins) after the check and after each reply to the bet,
and returns per hand the bet-minus-check EV split into `parts` (gains
value / denial / bluff / draw / later / block; costs lost / pays / bloat /
raised; `split` is a gain from hands level with the hand: a fold gives up
their half of the pot, a call against a fold wins the other). What one kind of the other
player's hands on one side of the hand brings by one reply goes WHOLE to one
part, by the reply, its sign and who is ahead on the board AS IT LIES (not on
equity). A gain from a better hand that stays in is `draw`, `later` or
`block` by HOW THE POT ENDS (`traverse_ends_against`, `Ends` in
`best_response.rs`: the value by showdown won, pot taken, split, fold,
showdown lost): the hand gets there, the better hand folds to a later bet, or
the hand only loses less. Until 1.67 all three were `draw`, and Matt's A4 on
T55 read "Improves: called by quads, with a bigger pot for when it improves"
(23 Dec 2026). `how` gives every part's amount by those five endings (a part
of folds goes by the endings the fold saves the hand from), then how much of it
the other player's raises bring, how often its hands meet the hand, and how
often the hand then gives up (`HOW` in `why.js`). `kinds` says of every kind
on every side how much of the range it is and how much of it folds, calls and
raises. The page picks its words by them: "raised by worse: ace high" where the ace high that brings
the value raises rather than calls, "folds out air before they can bluff or
catch up" where a check would mostly end in a fold, "before a free card" where
it would end in a lost showdown, "Wins less: called by top pair, which pays
more after a check" where the pot is not what costs, "and has to fold" by how
often it does, "most / half the / some" for a kind that folds on one line and
stays in on another (`namesOf`), and a last line that says what they do and how
much of what stays in the hand is ahead of (`factsText`). Read by two Opus 5.6
agents over 100 flops, one of them blind (old words against new on 60 spots
nobody had worked on: 59 for the new); what they found is what these rules
are. THE WORDS ARE HELD AGAINST THE CARDS: `tools/why_check` solves flops
of a list, keeps every holding's numbers, prints the page's words over all of
them (`read.mjs`), tries rules without solving again (`rules.mjs`) and counts
every name of a hand that is untrue where it stands (`check.mjs`): run it
after any change to the rules or the words. The reply also has `who`: which of the
caller's `groups` (one label per hand of the other player, in `/api/node`
order; the page sends its own hand types) each part comes from. The other
player's hands that are LEVEL with the hand (as strong on the board as it
lies: AK against AK) are listed apart, as group 255 (`SAME_HAND`), whatever
the caller's label, and the page names them "the same hand": raw equity
alone put them "behind", and AK was told it was behind "better ace high"
(Matt, 21 Dec 2026). The parts sum
to the EV gap exactly (`cargo test --release -p solver --test reasons`). After
each of the two actions the hand plays its BEST REPLY to the other player's
solved strategy, worked out once against the whole range and held fixed
(`ReplyPolicy`, `best_reply_policy` / `traverse_reply` in
`best_response.rs`), not its average strategy: a hand that never checks has
no solved play after a check (the average is weighted by the hand's own
reach), and valuing the check by it made every such bet look too good
(audit of 2026-12-04, `why-audit` in the project files). So the gap equals
the one `/api/node` shows only for hands that take both actions. The best
reply is right only where the other player's side of the line is solved: an
action the range takes under 5% of the time (`PLAYED`; `ReasonsPlan::unsolved`)
is a line nobody was trained on, and reasons read off it ARE WRONG, not just
rough: the unsolved line plays badly against some hands, and that shows up
as a reason to bet (KK on As9h5s read "draw +1.8" against aces, where the
solved check says it pays them; 2026-12-05). So the server never splits on
such a line as it stands. `why.rs` makes a PRIVATE COPY of the session's
solver (`Solver::fork`), holds the play on the way to the decision as solved
and makes every hand take the hardly played action half the time
(`play_sometimes`, which also starts that line anew with `forget_below`),
solves the copy on (`line_copy`, `report_solve_watch`, GPU when there is
one), splits on the copy and shows the answer with the session's own
frequencies and shares (`ReasonsView::show_as`, `aside: true`). The
session's solver, strategy and locks are never touched, and nothing of this
is a control on the page: the user asked for exactly that (2026-12-05, after
a visible "SOLVE THE CHECK" button and its 10% lock confused him). Do not
bring a lock, a button or a "rough" mark back. One copy is kept per session
for the other bet sizes at the decision (`WhyState::aside`); it goes when a
solve starts or the spot is replaced. A decision BEHIND a hardly taken step
(`Solver::rare_step`) is refused with a plain sentence, and a bet the range
hardly makes is not explained unless its size is picked on the tiles
(`whyQuiet` in `browse.js`). Reports do the same per flop for a range bet
(`board_why`; the summary's `aside`), and their page leaves out only flops
whose bet is hardly made, or old reports' range-bet flops (`poolWhy`'s
`left`). Do not "fix" an unsolved line with the best reply: it feeds on the
other player's leftover play and reports about zero. `target` defaults to the bet or raise used most, `base` to
the check or call. It is refused (409) while a solve runs. The work is done
in short turns so Browse keeps answering; `GET /api/why/progress` is `{running,
done, total, line, line_rounds}` (`line`: the private copy is being solved
first); only the newest request is worked on, one in flight ends with a
409 if the iteration, the locks or the loaded spot change, and the last eight
answers are kept. Two players only. HOW IT IS WORKED OUT (2026-12-17, the
user asked for speed): not one EV traversal per piece for all the player's
hands (`traverse_reply`, the plain way: hundreds of walks of the whole tree
on a flop, minutes), but the tree walked the other way round, up to 32 of the
PLAYER'S hands at a time against every opponent hand at once
(`traverse_reply_against` in `best_response.rs`; `reasons_step` takes a range
of the player's hands, `ReasonsPlan::turn` says how many to give it at a
time). A hand with a written-down best reply takes one action at each of its
decisions, so it is only carried down that line, and the other player's
strategy at a node is read once for all the hands carried there. Same
numbers, about a fiftieth of the work: a wide single-raised flop (360 hands
against 472) took 179 s the plain way and 3.3 s this way on 4 cloud threads,
every gain and part equal to six decimals. The rows are summed in f64 on
purpose: a row adds thousands of wins and losses that mostly cancel, and in
f32 it drifted in the fourth digit. `tests/reasons.rs` keeps the plain way
(`split_piece_by_piece`) and holds the two together on turns, rivers and
flops with and without suit symmetry; keep that test when touching either.
What is still slow is a RANGE BET: the private copy has to be solved first
(next sentences), and that is a solve, not a split. The page's words, hand-type lines
and colours are in `web/js/why.js` (`node tools/test_why.mjs`); the bars draw
the gains in `GAINS`' order because red beside orange is hard to tell apart
for colour-blind readers. The words the user asked for (2026-12-05): the part
`denial` reads "Equity denial"; `draw` reads "Draw" for a hand that is drawing
and "Improves" for any other (ace high that can pair up; the user, 2026-12-18:
"is this draw WHY considering draws to two-pair or what?"; `partLabel`),
`later` "Bluffs later" (either is "Wins later" when it is as much the one as
the other), `block` "Loses less" ("called by" or "raised by ..., and loses less
than after a check"; a top pair that bet the river and folded to a raise once
read "folds out straights", the user, 2026-12-21: "I don't believe for a
second"), `split` "Takes the chop". `denial` is "Stops bluffs" on the river,
where no card comes, and a raise against a fold has all its folds in one line,
"Wins the pot" (`withPot`): a fold denies nothing there. A kind of hand that is
on lines of both sides gets its side said ("weaker flush draws", "better flush
draws"), as the hand's own kind always does. A split shows five lines, six when
the next weighs about as much, and the others as "The rest", so the lines add
up to the total (`popRows`). Numbers from a server or a
check of before 1.68 keep all three gains
under `draw`: they read "Draw / block ... still does better than after a
check" (`told`). Every hand that bets gets a KIND OF BET on top of the money
split (`betType`, `typeLabel`: value bet, equity denial, bluff, semi-bluff, block
bet, which only a small bet against a check can be); a range that hardly ever checks gets one "Range bet" line on top of the
WHY tab (`rangeBet`), since a range bet describes the range and not a hand;
and a hand that mixes is told that balance sets how often it bets
(`popFoot`). In a solved strategy no hand bets at a loss "for balance", so
balance is never a part of the split. The reason word in a cell sits bottom
left (`.matrix.why`), which `cell_text.js` reads from the style sheet
(`remeasureGridText`). The reply is per combo and the page shows it per combo
too (the user's wish, 2026-12-04): the hover popup has the hand's combos
together (`cellStory`, weighted by how often each bets), their total "bet −
check" (`netOf`), and one line per combo (`comboStories`: bets, gains, costs,
net); in the WHY view the HANDS tab shows each combo's own rows and words
(`whyCombosHtml`). The popup's top rows are the combos TOGETHER, so a row
that is true of half the combos or fewer says which (the user's wish,
2026-12-07, after Q8s on a spade flop read "Value: called by top pair" when
only Q♠8♠ bets for value): `partCombos` gives the combos a part comes from,
`comboSubset` / `subsetWords` name them the shortest way ("Q♠8♠", "with a
♠", "3 of 12 combos"), and the row starts "Only Q♠8♠:". The heading does the
same for the kind of bet (`comboKinds`): "Bluff (Q♠8♠: value bet)". A reason
most combos share is left untagged, to keep the popup short.

REPORTS "In short" (`web/js/report_short.js`, `node tools/test_report_short.mjs`):
the block on top of an open report that says its main points in words at the
ribbon's decision. It is page only and reads what the report already stores
per flop (action frequencies, the actor's EV, the `made` hand classes), each
flop weighted like the page's other aggregates, so it works on old reports
and solves nothing. `inShort(rows, {names})` returns lines made of pieces
(`t` text, `b` stressed, `tex` a kind of flop that is also a flop filter key,
`board` a flop), and the page turns `tex` and `board` into links. A kind of
flop needs three flops (and 5% of the report's) to be named, and a line shows
only when its two extremes differ enough; keep the wording plain. Ordinary
reports name the players with `posName` (the report's `spot.positions`, else
OOP / IP): never write OOP or IP into a Reports label.

The report queue and time estimate (`crates/server/src/report_queue.rs`,
`web/js/report_form.js`, `node tools/test_report_form.mjs`): one report runs
at a time. `POST /api/reports/queue` takes the body of `/api/reports/run`; it
starts the report when nothing runs and otherwise keeps it in line (`{ok,
queued, position, id}`; 409 for a name that is running or waiting). A report
worker starts the next one as its last step, `/api/reports/status` lists the
line in `queue`, `POST /api/reports/queue/remove {id}` takes one out, and STOP
stops only the running report. The line is in memory only. `/api/reports/run`
itself still answers 409 while a report runs (Browse's best size box relies
on it). `POST /api/reports/estimate` (same body, the name may be empty)
answers `{flops, estimate?: {seconds, basis, from, why_unknown?}}`: the flops
times the mean seconds per flop of the newest report of the same spot
(`basis: "same"`; the spot without board and seat names), else of the newest
report (`"other"`, rough; always for a sweep). The paces are taken when the
library is listed. The New report form shows the spot it runs, the estimate,
and ADD TO QUEUE while a report runs.

A batch's steps overlap (`crates/server/src/pipeline.rs`; reports and MY
HANDS): a flop is set up (`board_set_up`, `set_up_job`), solved (`board_play`,
`solve_job`) and read out (`board_read`, `read_job`), and with a usable card
the next flop is set up and the last one read out while the card solves. Only
when things run changes, never an answer: `Room` holds a flop back until it
fits the memory cap one flop was judged against (it is not stored smaller
instead), and `Card` lets one of the batch's solves on the card at a time and
measures the card's budget while none is on it, so anything a read-out solves
on the card must go through `Card::alone`. The set-up also works out the
card's start (`GpuReady`: the plan, and arenas the card zeroes itself; only
for a solver nothing has touched), and `KeepStaging` keeps the pinned buffer
for the batch. Without a card the flops go one after the other. A row's
`seconds` is the time spent on the flop, `wall_seconds` its share of the
report's clock, which the estimate goes by. `tools/research/batch_timing.py`
times two servers on the same reports and hands and says whether every answer
is the same; `crates/solver/examples/report_phases.rs` times the steps of a
flop on the card.

Turn cards in reports (`TURN_KINDS` / `turn_kinds` in
`crates/solver/src/report.rs`, `web/js/report_turns.js`,
`node tools/test_report_turns.mjs`): at a flop board's first turn decision and
the replies to it, a line summary also holds `turns`, the node's numbers once
per kind of turn card (over, pair_top, pair_low, flush, straight, blank; a
card can be several). The page pools them over flops in the Turn cards view
and adds a line to In short. The JS test reads the Rust test's cases, so the
two rules cannot drift apart. Reports from before 1.18 have no `turns`.

WHY in reports (`why_summary` / `STORY` in `crates/solver/src/reasons.rs`,
`board_why` in the server, `web/js/report_why.js`,
`node tools/test_report_why.mjs`): a run with `"why": true` also runs Browse's
WHY at each player's first bet on every board (the root, and the reply to a
root check) and keeps it by kind of hand as SUMS (`why` on those two line
summaries), so the page pools flops by adding and reuses `why.js` for shares
and words. `STORY` must match `GROUPS` in `web/js/why.js` (the test checks).
The explained bet is each flop's most used size. It is skipped for sweeps and
with a trust dial, costs run time (`why_seconds` per flop, which the estimate
counts when a report of the spot has timed it), and STOP is heard between its
steps.

Turn and river reports (`web/js/street_report.js` the arithmetic and words,
`web/js/street_report_view.js` the page, `node tools/test_street_report.mjs`):
Browse's TURN REPORT / RIVER REPORT button at the card picker
(`browser.onStreetReport`) hands its path to REPORTS, which reads ONE decision
of the new street on every card over `/api/node` (four at a time, seconds) and
keeps it as a "level" per line of the street (`''` the first to act, `'0'`
after action 0, ...). It is PAGE ONLY: no endpoint, no file on the server; a
report lives in the browser's IndexedDB (`gtopen-street-reports`, a small row
for the library and a big one with the numbers) and the library lists it
before the server's reports. Everything read later (another level, WHY per
card for KIND OF BET and Compare, the rivers of Barrel paths, the size sweep)
needs the same solve to be open still (`sameSolve`: the spot and the
iteration), else the page says so in one sentence. Rules worth keeping: every
card is exactly ONE kind (`cardKind`: pairs the board, flush, straight,
overcard, high card T+, blank, in that order; the pair, flush and straight
rules are `report_turns.js`'s and the test holds them together) so a grid per
kind adds up to the whole; hand kinds are `handGroup` (coarser than WHY's
list; a pocket pair under the top card is split at the board's second rank,
"KK to 88" against "Low pairs (66 to 33)") as held BEFORE the new card by
default, and the sentences of In short count a hand only on the cards that
did not change its kind (55 on a 5 is a set); range numbers weight a hand by
reach x valid like the rest of the app, the bar height of a grid cell is reach
alone; WHY is asked only on cards where the range takes both actions at
least 5% (`whyAsk`), never on the others, because the server would solve a
private copy per card; bets are a ramp of reds by size (`actionColors`) and
not Browse's four fixed shades, since two sizes side by side must be told
apart. "Try sizes that are not in the solve" builds the street as a spot of
its own (`streetSpot`: both ranges as their reach at the street's first
decision, the pot and stack there, the same menus) and runs the ordinary
size sweep on that one 4- or 5-card board, saved as "Best size <board>
<seat>". Two players only. Layout rules Pan set
while testing: the Chart is ONE CSS grid with a track per card, so columns
cannot overlap at any width; every hand grid is the same box in every view
(`.sr-grids`, four to a row, never under 330 px, text in a line that cannot
widen it); Chart, Grids and Barrel paths share one grouping (`S.by`: kind of
card, rank or suit); a river read keeps one sum per river card and its kind
(`rivers[..].v === 2`) so it can be grouped any way when drawn; a card in a
name or a menu is written in its suit colour (`cardsHtml`, `SUIT_COLOR` in
cards.js). The hand filter of the Grids is a FILTERS panel beside them that reuses
Browse's `.filter-row` look and rules (point to preview, click to keep,
INCLUDE / EXCLUDE, `S.hands`), not a row of chips. Browse's old runouts report was removed for these reports.

MY HANDS, played hands checked against the solve (tab `hands`; reader
`web/js/hand_history.js`, arithmetic `web/js/hand_check.js`, words
`web/js/hand_words.js`, page `web/js/my_hands.js`, server
`crates/server/src/hands.rs`; `node tools/test_hand_history.mjs`,
`test_hand_check.mjs`, `test_hand_words.mjs`, `cargo test -p server hands`).
A hand history file is read IN THE BROWSER into plain hands (amounts in bb,
seats in preflop order, nobody's name kept) and stored as a session document
the page owns (`POST /api/hands/save {name, doc, fresh?}`, `get {name,
results_only?}`, `delete`, GET `/api/hands`; files in `saves/hands/`, which is
gitignored: a user's hands never go into the repo). A drop makes a NEW
session of only the hands no other session holds (Pan, 2026-12-17, picked
this over one growing session: his export is one growing file, and a second
drop used to solve every flop again): `addFiles` reads each session's
document for its hand ids (`knownHands`; the ids are nowhere else, and this
keeps it page only), `newHands` keeps the rest and `repeatsText` says under
the drop area how many were skipped and where they are; with nothing new no
session is made. A hand an older session could not read (`odd`) and this
reading can is taken again. CHECK has two parts.
BEFORE THE FLOP the page walks each hand down the game open in the Preflop
Lab (`walkPreflop`): a hand with fewer players than the game has seats is
played from the later seats (the first ones fold), a real raise takes the
tree's nearest raise, and at each decision of the user it reads the solve's
mix for the hand class and `POST /api/preflop/action-evs {path}`
(`PreflopSolver::action_values`: bb per action and class, the seat's best
reply afterwards against the others' solved play; a fold is minus what the
seat has in). AFTER THE FLOP, two players only, the page builds one job per
hand (`flopJob`: the two ranges of `/api/preflop/export` at the line's end,
the real pot and stacks, the report menus with every real bet size put in
place of the nearest one, real raises as `N.NNx`) and `POST /api/hands/run
{name, jobs}` starts the hands worker: it solves each flop like a report
board (0.3% of the pot, 600 rounds), walks the hand and prices each decision
of the user with the best-reply values of `exploit_view`. Progress is GET
`/api/hands/status`, `POST /api/hands/stop` stops it; results are written
beside the session (`<name>.flops.json`) every few hands, so a stopped check
is picked up by CHECK THE REST. Reports and a hands run both want the solver,
so each refuses to start while the other runs (`claim_report`,
`hands::run`), and the worker starts the report queue when it ends. Rules:
a decision's loss is the best SOLVED action's value less the chosen one's
(solved: the range takes it 5% of the time after the flop, `PLAYED`, 1 in
1,000 before it, `RARE_STEP`, or it is the one chosen), under 0.05 bb counts
as nothing (`NOISE_BB`), and so does an action the solve itself takes with
the user's very cards 5% of the time or more (`MIXED`, `inTheMix`: a solve of
finite accuracy does not price the two sides of its own mix alike, and
calling that a mistake would be wrong); the user's fold ends the check of the
hand; nothing is read behind an action of the OTHER player
that the solve does not make (the walk is cut and the row gets a grey tag
that says why); the user's own unsolved action after the flop is priced by
`play_sometimes` and solving on, as WHY does, and before the flop it is
priced roughly and ends the check; the user's cards are added to their flop
range at weight 0.05 when the solve never brings them there (`ADDED_WEIGHT`).
Keep the page in Pan's taste: one slim sortable line per hand, numbers in a
formatted tooltip at the pointer, progress beside the CHECK button, cards in
suit colours, grey tags with a tooltip instead of boxes. The list's first
two columns are the hand's number (its place among the session's hands, the
file's order; the site's own hand id is in the tooltip) and the day it was
played (`dayText`, the clock in the tooltip as the file has it, no time zone
change); sorted by either, unchecked hands keep their place instead of
going to the bottom. How the flops are solved is the user's choice, kept in
the browser (`readOpts`, shown beside CHECK only against a server of level 18,
`OPTS_LEVEL`): `order` "quickest" (the default; the worker sizes every flop
up first on a few threads, `size_up`, status `phase: "sizing"`, then solves
by `vram_estimate_bytes` ascending and reports `work`, the share of the
summed sizes done, which the page's time left uses; the bar itself goes by
the NUMBER of flops, `barShare`, so it agrees with the words beside it, and
the pace shown is the last minute's, `recentPace`, with the check's average
in its tooltip) or
"file"; and
`gpu_only`, which solves with `gpu_solve` alone and never on the processor.
A flop that fails on the card is judged by `card_verdict`: with no card
answering, under 2 GB free (full, or a stopped driver that reports 0), or a
flop that had plenty of room (under 60% of the free memory by the estimate)
the card itself cannot be used and the run ENDS with a sentence, because
going on would leave out every flop; any other flop is too big for what is
free now and is left out (`{ok: false, left: "gpu"}`, tag "too big for the
GPU", counted as not solved, tried again by CHECK THE REST, since closing
another program may make room). CHECK THE REST carries the number of hands
it is for, and beside it how many of them were left out as too big (Pan,
2026-12-11: "It's unclear to me how many of My Hands I can Check The Rest
for"). Pan's overnight check once crawled on the processor for hours
after a driver crash; that is what GPU only is for. Not built yet:
three players on the flop.
LIVE HANDS, typed in (Matt, 2026-12-22, from pictures: "Looks good, just
polish the look & professionalism of the phone view. Implement all of it.";
rules `web/js/live_hand.js`, page `web/js/live_page.js`, table
`web/js/hand_table.js`; `node tools/test_live_hand.mjs`,
`test_hand_table.mjs`). A DRAFT is the game, the user's seat and cards, odd
stacks and a list of events in CHIPS (never bb); `play(draft, upto)` runs
them and says whose move it is or which card is wanted, and everything else
is built on it. A changed step keeps what came after it as far as it still
fits (`refit`); a call carries no amount, so it follows a changed raise.
`toHand` makes the same hand object the file reader makes, plus `typed: true`
and `straddle: {seat, to}`, so check, replay, leaks and charts need nothing
of their own; `draftOf` is the way back for CHANGE THIS HAND. One place takes
every answer (the dock under the table; `stage()` says what is asked). The
draft lives in the browser's storage until it is saved. A typed session's
document has `title` (what people read; `name` is the file's, plain letters
only) and `live` (the table it was played at), and its summary `typed`. A
changed hand gets a NEW id in the old one's place, so nothing kept for the
old hand is read for it. `check('new')` checks only the hands without a
`pre` and keeps the others' results, unless the Lab has another game open
now: then it checks everything. `gameFit` compares straddles: a hand with
one needs a game with the same one, and the other way round. It takes the
game's own config, never `gameInfo`'s summary: that one has no `posts` and
no straddle, and up to 1.64.1 CHECK THIS HAND refused every straddle hand
and every game with a big blind ante. A hand has ONE ante, from each player;
a game's `bb_ante` is compared as each player's share of it.
TOURNAMENT HANDS (issue 216; made-up file tools/fixtures/hands_tournament.txt):
the reader gives such a hand `tour` (the tournament's number), and
`tourMisfit` in `gameFit` decides: the game takes no rake, and the stacks
that could be won or lost are within `FAR_DEPTH` (a quarter) of the game's,
the user's against the biggest other one and against every player who called
or raised before the flop. A site's stacks are before the ante, the Lab's
after it. With payouts that is not enough: `prizeMisfit` also compares how
often an all-in has to win to break even (`needToWin` in `web/js/icm.js`,
`node tools/test_icm.mjs`) at the hand's stacks and at the game's, within
`FAR_NEED` (5 points) against each player who put money in and on average
against those still in when the user first acts (10 bb beside 100 and 12 needs
69%, beside 56 and 56 it is 54%). Comparing every stack instead was tried on
the same solves: it refused nearly every hand and told good grades from bad
ones less well. A cash hand keeps its note instead: there the odd stack is the
exception, in a tournament it is every level. An ante the big blind
alone paid is `odd`: a hand has no place for it yet. In a
game with payouts `handIcm` gives the flop the hand's OWN stacks, for every
hand and not only a tournament's: the export's are the game's, and the
server refuses a flop played deeper than `behind`. How many players are left
is in no file, so the stage is what the user chose in the Lab.
KNOCKOUTS: `ko` ('ko' or 'mystery') comes from the name, a buy-in in three
parts ("$4.60+$4.60+$0.80", the middle is the starting bounty) or the seat
lines; `heads` is each seat's bounty in STARTING bounties and needs both the
seat lines ("(1500 in chips, $6.90 bounty)", PokerStars) and the three parts.
GGPoker writes no bounties: no `heads`, the game's are used, `gameNotes` says
so. `bountyMisfit` is asked of EVERY hand in `gameFit`, not in `tourMisfit`:
a typed or cash hand has no bounties and may not be graded in a game with
them. With bounties `prizeMisfit` also takes the other player's side (a big
bounty on the user's head changes who calls them, not their own price). In a
stage preset a bounty of up to about 2.3 times the average stays within
`FAR_NEED`. `handIcm` sends the hand's own bounties; the shorter stack's
`behind` must be `effective_stack` exactly, or an all-in leaves crumbs and
no bounty is paid.
THE PHONE (`PHONE`, 760 px, the same line in app.css): the live hand is the
whole screen (`.lh` fixed), an upright table (`tableHtml` shape 'tall', the
replay uses it there too), and the answers as a sheet at the bottom; fields
are 16 px or the phone zooms in on them; a folded seat goes quiet by its ink
and not by fading, or the felt's edge shows through it. The tabs are one line
that slides. An unfolded folding phone gets the desktop page (viewport.js).
PRACTICE, the fifth tab (Matt, 2026-12-22, from the same pictures; page
`web/js/practice.js`, rules `web/js/practice_deck.js`, `node
tools/test_practice.mjs`; server `practice.rs`, server level 33,
`PRACTICE_LEVEL`). Whatever a hand comes from, it is a My Hands hand cut off
at a decision (`leadTo`, `solveHand`, `preflopHand`) plus that decision as the
check keeps one, so the table, ODDS and WHY are the replay's own
(`hand_table.js`, `hand_panel.js`). A hand of the open solve has two seats and
the spot's pot as antes; `hand.button` names the button's seat there. The
leaks need no server work and no newer server. The solver part is
`solver/src/deal.rs` (deals two hands that can be held together by their
weights, plays the other seat and the board to the user's next decision) and
`preflop/deal.rs`. Rules that matter: both only follow actions the range
takes at least `PLAYED` (5%); a user's answer under that is `off` in
`graded` (no price, a small miss, the hand ends) unless it ends the betting
(`ends`), is in the mix of those cards, or is what the check solved on
aside. The solve is only read, and a hand carries the name of the solve it
was dealt from: `/act` and `/why` refuse it once another spot is open. `/act`
and `/why` are asked while the user reads, so CONTINUE is ready. The first
answer counts, TRY IT AGAIN does not. Rounds are kept in
`saves/practice.json` (the last 200), saved after every answer.
WHY IN THE OPENED HAND (Pan, 2026-12-17: "show the WHY for each of my
decisions in the hand review"; server level 26, `WHY_LEVEL`): while a hand's
flop is solved the worker also splits, for the user's own two cards, what the
bet or raise gains over the check or call (`why_of` in `hands.rs`: one hand
of `reasons_step` against the other player's whole range, about 0.2 s on a
flop and a few thousandths on later streets, beside a solve of many
seconds) and keeps it on the decision as `why: {base, target, river, gain,
parts, who}`. The bet explained is the user's own when they made one, else
the one the range makes most. `who` names the other player's kinds of hand on
the board AT THE DECISION (`report::classify` with the turn and river cards,
not `story_groups`, which knows the flop only). Where nothing can be said it
is `why: {none}`: "fold", "plain" (nothing to compare), "range" (the range
hardly ever checks and the user bet too: no solved check, and the worker does
not run WHY's hidden solve, which would cost a second solve per hand; the page
points to Browse) or "quiet" (the range hardly ever bets and the user did
not). The user's own hardly played action was solved on already, so it always
has its WHY. The page part is `web/js/hand_why.js` (pure, `node
tools/test_hand_why.mjs`; rows and words come from `why.js`, so they read as
Browse's popup does) and `whyBlock` in `hand_panel.js` (the answer panel of
one decision, a page part of its own), under the solve's mix in
the replay panel. EVERY CHOICE (Pan, 2026-12-18, of a call the solve folds:
"it's comparing a raise to my call, but folding is the best action... I'd
also like to see why folding is best"; server level 27, `WHY_LEVEL`): the
worker also keeps `whys`, the user's action against every other choice at
the decision (`whys_of`, `split_of`), each the same exact split. The engine
compares any two actions as long as the one explained is the LOUDER (fold,
then check or call, then bets and raises by size; `reasons_plan`), so a fold
is explained by the call it is compared with. A call ends the betting, so
the other player has no reply to it: it gets one stand-in reply that every
hand takes (`closes`), and its split has six parts, read with their own
words (`CALL_LABELS` in `why.js`: Ahead, Catches up, Bluffs later, Loses,
Loses later, and Chops for the pot it splits with the same hand, the `split`
part; kinds of call in `callType`). A fold is always "solved" (nothing follows it);
a choice the range hardly makes has no solved line and is left out, and the
hidden solve is still not run here. The page (`decisionWhys`) shows at most
three blocks: where the user's action lost chips the solve's best action
comes first with "X is best" in its heading, then the others by how often
the solve takes them with these cards. Each split costs about what `why`
does, so a decision with four actions adds about half a second on a flop. A
hand checked before level 27 has no `whys` (`lacksWhy`; before 26 no `why`
either): the page shows the one comparison it has, and a WHY button under
the hand (`whyButton`, `whyOne`) runs that one job again through
`/api/hands/run`, without its Lab export so SHARE SOLVES is not offered the
flop twice, and the new result takes the old one's place. Only a result that
is `ok` may do that (`keep_result` in `hands.rs`, level 39): an error or a
flop left out for want of room on the card goes beside the kept check as
`refresh_failed: {error, left?}`, the page says so under the hand
(`refreshNote`, `node tools/test_hand_refresh.mjs`), and the next success
takes it away. A kept split says
which rules made it (`v`, `SPLIT_RULES` in `hands.rs`, `RULES` in
`hand_why.js`; 3 since level 37, `RULES_LEVEL`): a hand with a split of older
rules gets the same WHY button (`oldRules`), and where one of its lines may
not mean what it says also a sentence under the decision (`oldNote`), since
the kept numbers cannot be split again. Browse's WHY still
explains bets and raises only; WHY for every action there is scoped, not
built.
ODDS IN THE OPENED HAND (Pan, 2026-12-18: "see my pot odds when facing a
bet, how much equity I have, and what's my EQR. Seeing MDF would be helpful
too. Show the equations intuitively. When it recommends making a bluff, I
want to see how often that bluff needs to work"; server level 28,
`ODDS_LEVEL`; `web/js/hand_odds.js`, pure, `node tools/test_hand_odds.mjs`;
`oddsBlock` in `hand_panel.js`, on top of the WHY blocks): one block of rows at
a decision after the flop, each a name with a tooltip, the number, a bar with
a line at the number it is read against, and the sum written out in the
hand's own amounts. The amounts come from the played hand (`moneyAt`, off
`replayFrames`; a bet bigger than the user can call counts as far as they
can call it), the values from the decision. Facing a bet: pot odds = call ÷
(pot + call); equity = `d.eq`, the cards' showdown equity against the range
the other player brings to the decision (`HandView::eq`, kept by the worker);
EQR is defined so that the three close: the call is worth `got × (pot +
call) − call`, so `got = (EV call − EV fold + call) ÷ (pot + call)` and EQR =
`got ÷ equity`, and the net row's "you get less you need" times the pot is
exactly the gap between call and fold in the list above it. This is NOT
Browse's EQR (`rangeStats`: EV ÷ (equity × pot), which is 0 for a hand that
is indifferent between calling and folding): the hand review's is the one
that answers "is my equity enough for these pot odds". After a river or
all-in call nothing is left to come, so it is 100% less rake (the worker's
test holds that). MDF = pot before the bet ÷ (that pot + the bet), beside
`1 − freqs[fold]`, what the solve continues of the user's RANGE. A bluff:
for the user's own bet or raise, and for each one the solve makes with their
cards (the best action, or 5% of the mix), when its WHY split against the
quieter action is a bluff or semi-bluff (`betType`, read off `d.why` /
`d.whys`; a size with no split of its own takes the kind of the user's own
bet): folds needed = risk ÷ (risk + pot), beside `d.folds[a]`, how often the
other player folds to action `a` as the solve replies to someone holding the
user's two cards (`folds_of` in `hands.rs`, `Solver::action_shares`, which
leaves out the hands those cards block; null for a bet the range hardly
makes that the user did not make). A value bet gets no bluff row. A hand
checked before level 28 has no `eq` and no `folds` (`lacksOdds`): the sums
that need neither show at once, and the button under the hand (it reads ODDS
when the hand has its WHY already) runs the one job again as WHY's does.
Colours: the bars are grey-blue on purpose; green, yellow and red mean a
decision against the solve in this panel. Not before the flop (no equity is
kept there) and two players only.
WHICH HANDS A WHY LINE MEANS (Pan, 2026-12-21, of "Value: called by second
pair, third pair and weaker top pair": "I'd like a more detailed breakdown
of which of those are calling me. Any second pair? Just third pairs with a
flush draw or backdoors? ... tooltips showing a mini hand grid with which
hands are being referenced, and what percentage of their range it makes
up"; server level 32, `WHO_LEVEL`; `web/js/hand_who.js`, pure, `node
tools/test_hand_who.mjs`; `whoTip` in `hand_panel.js`). The worker gets a
hand's split with `Solver::reasons_one`: the same single walk as
`reasons_step` for one hand, the same numbers, and beside them one `Against`
per holding of the other player (its share of the range as the user's cards
meet it, whether the user is ahead of it, and per reply the part it went to,
the amount and how often the holding gives the reply). A PIECE (a holding
with its suit twins) stays the unit of the split: with shared card branches
only the twins' sum is the hand's value against them, so a piece's amount is
shared among its holdings by weight, never read per twin (the test
`one_hand_at_a_time...` in `tests/reasons.rs` fails on a suit-symmetric
board otherwise). `hands.rs` keeps that compactly, as flat lists of whole
numbers, because a session holds thousands of decisions and the page reads
the whole results file: `opp` on the decision (`opp_of`: per kind of hand,
`8 * made + draw` of `report::classify`, the share of the range the user is
ahead of and behind; per chart cell, `chart_cell`, its share) and `from` on
each split of `whys` (`from_of`: per part, per kind an amount in thousandths
of a bb and the share of the range that is hands of that kind GIVING THE
REPLY, and that share per chart cell). Shares are hundredths of a percent.
A holding level with the user's cards is the kind `SAME_HAND` ("The same
hand" in the tip), on no side. A RAISE can feed a line named for a call (a
weaker hand's raise is value): it counts like a call and the line then
reads "call or raise" (`raises` in `from`); in a line about folds (the
river bluff of raising back) its amount counts and its share does not.
`why` (the one comparison older pages read) does not carry `from` a second
time. The page: a WHY line is one tip target (`.wr`, `display: contents`,
so `tooltip.js` takes its children's boxes; `data-tip-click` opens it on a
tap), and its tip shows a 13 x 13 chart of the other player's range (a
block as tall as the hand's weight in the range, its left part in the
line's colour as wide as the share of that hand in the line; a cost has no
colour of its own, its bar is grey, so its hands are lit in one blue,
`WHO_COST`: a lighter grey on the range's grey could not be told apart,
Matt, 2026-12-23) and a table:
the kinds of hand that bring most (`WHO_ROWS`, the small ones as one last
row), each with its amount, its share of the range and how many of that
kind give the reply, counted against the hands of that kind on the line's
side of the user's hand (weaker top pair against the top pair the user
beats). A kind that comes with and without a draw gets a row for each
(`EXTRAS`: flush draw, open-ender, gutshot, backdoor flush draw on the
flop, no draw), which is what answers "only the third pairs with a flush
draw?". A call against a fold has no reply to count, so that column is
left out. The box is the chart with the table beside it and nothing else,
at every place on the screen (Matt, 2026-12-23, twice: "look at all the
empty space"): `#tip` has `width: max-content`, because a fixed box left to
the browser is only as wide as the room right of its `left` and came out
narrower at the window's edge than `position()` had measured it, and the
room is the window LESS its scroll bar (`clientWidth`, not `innerWidth`: a
bar takes 15 px on Windows and none in headless Chromium, so test tips with
`--hide-scrollbars` off). Under 860 px of window the table goes under the
chart. A hand checked before level 32 has no `from` (`lacksWho`): its
lines say so in their tip and a WHICH HANDS button under the hand runs the
one job again, as WHY's and ODDS's do. Browse's WHY does not have this yet.
THE OPENED HAND'S LAYOUT (Pan, 2026-12-19, of ODDS and WHY in one long
column beside the table: "it seems suboptimally arranged. The Odds & Why
headers blend in a bit too much", then "I wonder if the odds and why
sections would be better as collapsible sections"): `replayPanel` returns a
step in two parts. `say` goes beside the table (the action with its verdict
on the same line, the solve's mix, ODDS, the notes); `under` goes under the
table across the whole width (`.mh-under`): the WHY blocks two side by
side (`.mh-whys`). The top and the WHY blocks use ONE grid template
(`--mh-cols` on `.mh-replay`: two columns of one width, one column under
954 px of room), so the table stands over the first WHY block and the
words and ODDS over the second, edge on edge (Pan, the same day: "align
the top sections ... with the why boxes below"); keep the two on that one
template, and the table no wider than its column. The arrows and street
dots (`.mh-strip`) sit right under the table, inside its column
(`.mh-left`), over the WHY blocks (Pan, the same day: "directly below the
table, above the WHY sections ... I don't think it'll move"): nothing over
them changes height, so they are in one place at every step of every
hand. That line is ALWAYS one line (Pan, the same day: "Fit that all into
a single line"): `.mh-left` is a size container, and a column under 780 px
(his own is about 715 to 760) closes the gaps and shows the short street
names (PRE, END; `STRIP_NAME`'s `.c` and `.s` parts), one under 640 px the
first letters; after that the dots shrink (never wrap it). The table is
300 px tall (Pan, the same day: "make the table less vertically tall so
that the navigation line ... doesn't extend below the Odds box"): table
plus arrows end at 341 px, ODDS when facing a bet at 344; 300 is the least
that holds two seats with cards and badges, the board, the pot line and
two rows of chips (`ry: 32.3` and `chip` of the 'wide' shape in
`hand_table.js` go with that height, change them together). Only the step on screen is drawn
(`.mh-say`, `.mh-under`); no room is kept for longer steps, so the table of
streets comes right under what the step shows (Pan, the same day: "move
the hand history section at the bottom up ... No need to leave blank space
when Odds/Why aren't shown"). The arrows do not need that room, they are
over it. One thing must hold: a shorter step makes the page shorter, and
with the page scrolled further than it is then long the browser would
slide the arrows down under the pointer; `drawOpen` keeps that much empty
room at the very END of the page (a bottom margin on the panel, never
inside the hand) and gives it back when it can. Step and fold through
`drawOpen`, not `cell.innerHTML`. A
block is `blockHtml`: a band (`.bh`, a button) with the name on a lit tag
and what the block is about in plain ink, the rows under it. The band must
not be called `.hd`: `.mh-open .hd` is the street table's header and its
small spaced capitals were what made the headers blend in. A click on a
band folds ODDS, or every WHY block, to the band alone with the block's
main numbers on it (`S.fold`, `readFold`, kept in the browser under
`gtopen-hands-fold`; open by default). Not tooltips: too much to read in
a box that goes away, and two WHY blocks could not be compared. In ODDS a
line (`.sep`) parts the call's rows, MDF and the bluffs. The user's own
bluff bet counts the chips they put in (`moneyAt`'s `did`), not the tree's
nearest size for it (a bet of 36.4% of the pot is solved as 36%, so a
raise to 7.5 over it was 7.42 in the tree). Page only.
OPEN IN BROWSE in an open hand (`browse` in `my_hands.js`, `openHandSpot` in
`app.js`) puts the hand's flop into Setup, builds, solves and opens Browse at
the user's decision with their cards picked. Its Bet sizing is WIDER than the
check's (Pan, 2026-12-17: the fields should match the hand "but also
include/enable other common bet sizes and lines"): `browseMenus(hand)` gives
`BROWSE_MENUS`, a ladder from 33 / 75 / 125 on every street with turn and
river leads down to the flop's two sizes alone, each with the hand's real
sizes on it (`handTree(…, wide)`: a real bet within 15% of a menu size takes
its place, `SAME_BET`, any other is added; a real raise is added beside the
menu's 60). The page builds them widest first and keeps the first one with
room (`roomFor`: the tree solves whole on the graphics card as it is now,
`vram_mb <= gpu_cap_mb`, or with no card has at most `CPU_ROOM` decision
points); a build the server refuses for memory is passed over without an
error (`buildTree({ quiet })`), and with room for none the check's own spot
is built as before. This is automatic on purpose, with no setting (Pan wants
none): a single-raised pot 100 bb deep with the whole top rung is over 70 GB
on a card, a 3-bet pot 16 GB, and each build takes under a second. The tree
is then not the check's, so a decision's stored `path` (action indices in the
check's tree) is not used: `browsePath` walks the job's own steps down the
tree that was built (an action by kind, a bet or raise by the nearest amount,
as `pick_action` does). The check itself keeps its small menus: it solves a
session's worth of flops.
The list has FILTERS (Pan, 2026-12-11: "by date, spot type, lost bb, worst
decision street, seat, hole card type at least"; `web/js/hand_filter.js` the
pure part, `node tools/test_hand_filter.mjs`; the view is `filtersHtml` /
`popHtml` in `my_hands.js`): one line of buttons over the list, each opens a
small box (`S.pop`, one at a time; a click elsewhere or Escape closes it).
`S.filter` holds a set per kind; picks of one kind are alternatives, the
kinds narrow each other (`keeps`). The kind of spot is `spotOf(hand)`: the
pot by the number of raises before the flop, the user's part (the last raise
is theirs, they stayed in without it, they folded) and who saw the flop. The
hole cards are a 13 x 13 grid with groups (`SHAPES`). The line sits in
`#mh-filters`, outside `#mh-listbox`, so the list can be drawn again under an
open box while a check runs; typing in a box redraws only the list and the
words on the buttons (`filtered(true)`), so the box keeps the focus. The
tiles and In short stay the whole session's; the line gives the count and the
loss of what is left. Filters go back to empty when another session opens.
Page only. `.mh-chip` is the replay table's chips: the picks are `.mh-pick`.
Under the tiles a switch picks the VIEW (`S.view`): HANDS (the list), LEAKS,
YOU VS THE SOLVE, PREFLOP CHART or OVER TIME. LEAKS came first
(Pan, 2026-12-11, after reading DriveHUD's manual: "My Hands is missing a lot
of potential analytics ... to help identify leaks"; he picked four views,
leaks first; `web/js/hand_leaks.js` the pure part,
`node tools/test_hand_leaks.mjs`; the view is `leaksHtml` in `my_hands.js`).
Every checked decision gets a place in words (`contexts(hand)`, one per
timeline entry: the spot, the street, the line that led there, what the user
held), and a group's mistakes of one kind of action are one leak
(`leaksOf(rows, by)`): `times` the decisions of the group where the action
could be taken, `you` and `solve` how often it was taken there by the user
and by the solve WITH THE USER'S VERY CARDS (the mean of `mixOf(d)`, counted
only where the solve holds those cards), `mistakes` and `lost` by `counted`,
so the leaks add up to the list's losses. "Too often" needs the user two
points over the solve (`OFTEN`); otherwise the line reads "the wrong hands",
and a bet where the best action is another bet is "the wrong size". A bet is
an aggressive action where a check is on the menu after the flop, a raise
everywhere else, all-ins included (`kindOf`). The filters narrow the hands
the leaks are counted from (`passing`). A click on a leak goes to the list
with only its hands (`S.leak`, shown as one more button of the filter line),
and the replay of such a hand opens at the deal like any other (`replayAt`;
`at` still names the leak's decision for each hand). No
letter grades, no radar chart, no "healthy range" taken from other players:
the yardstick is the solve of the user's own spots. Page only.
The third view is YOU VS THE SOLVE (`statsHtml`; the second of the four
views): a fixed list of known numbers (`STATS` in `hand_leaks.js`: VPIP, PFR,
raise first in, 3-bet, fold to a 3-bet, big blind defence, c-bet, fold to a
c-bet, turn and river bets, folds and raises), counted by `statsOf(rows)`.
Each context carries a `tag` for this (before the flop: what the user faced,
the seat, whether it is the hand's first choice; after it: the street, what
they face, who made the last raise or bet before, position), a number is the
decisions its `in(f)` takes and the kinds of action its `does` names, and
`you` / `solve` are counted like a leak's. Its cost is the mistakes that
moved the number (the user did the thing where the best action is not it, or
the other way round). VPIP and PFR go by the first choice of a hand, and a
walk in the big blind is no choice. A click goes to the list with those
hands, like a leak. Known poker terms stay (VPIP, PFR, 3-bet, c-bet), each
with plain words in the tooltip. Page only.
The fourth view is the PREFLOP CHART (`chartHtml`; `chartOf(rows, { pre,
vs })`, `chartSpots`, `chartWords`, `CHART_SPOTS` in `hand_leaks.js`): for one
spot before the flop (`tag.pre`; against an open also by the seat that
opened, `tag.vs`) two 13 x 13 charts, what the user did with each hand class
and the solve's mix WITH THOSE VERY DEALS (the mean of the mix over the times
the class was dealt there, so no Preflop Lab game has to be open and a class
never dealt is dark in both). A class is "far from the solve" (yellow frame)
with two mistakes or more that are at least half its deals (`FAR_TIMES`): one
spot gives a class only a few deals, so shares alone would mark noise.
WHERE YOU DIFFER adds the mistakes up by what was done and what the solve
likes best ("You fold, the solve raises") with the classes, costliest first.
A cell opens every deal of its class in the spot, a box its mistakes. The
SEAT buttons are the filter line's Seat (one seat or all; `cseat` writes
`S.filter.seats`), so there is one truth for the seat. Page only.
The fifth view is OVER TIME (`timeHtml`; `web/js/hand_trend.js` the pure
part, `node tools/test_hand_trend.mjs`): `periodsOf(rows, by)` cuts the
checked hands that have a date into sittings (a break over `SITTING_GAP`
minutes starts a new one), weeks (from Monday) or months, on the file's own
clock, and the page draws one bar of bb lost per 100 hands for each (the
last 60 at most; the scale goes by the bars with 50 hands or more, a taller
one is cut and marked). `trendsOf(rows)` takes the costliest leaks by spot
and compares the first third of the hands with the last third, by the
NUMBER of hands so both sides weigh the same: `fixed` or `worse` only when
the count of mistakes moved by two standard errors or more and the cost
moved the same way, `early` under `TREND_MISTAKES` mistakes, else `same`.
Do not call a trend from the bb alone: a few big pots swing them. A bar and
a leak row open their hands like a leak. Page only.
The open hand is a REPLAY (`web/js/hand_replay.js` the pure part,
`node tools/test_hand_replay.mjs`; the view is `replayHtml` in `my_hands.js`):
`replayFrames(hand)` is the table after each action (frame 0 the deal, one
frame for each later street's cards), and a frame of the user's own action
carries `mine`, its index in `timeline(hand)`, where the checker's decision
sits (`entries[k].d`), so the replay judges nothing itself. The seats are in
preflop order, which is clockwise, and `seatSpots` puts the user at the
bottom. Who is still in must be plain at a glance (Pan, 2026-12-17: "It's hard
to see who is the villain"): a seat still in against the user is `.mh-seat.vs`
(a lit box, bigger blue card backs), a folded one `.out` fades far back; keep
that gap when restyling the table. It opens at the deal (`S.step` null; Pan, 2026-12-17: "start these
from the beginning"), NEXT MISTAKE jumps to the next costly decision, it steps without
drawing the list again (`stepTo`), and the arrow keys work while it is on
screen. Green / yellow / red are `lossClass` of `counted(d)`, the same as the
list's numbers. A RUNNING CHECK must be plain to see wherever the user is
(Pan, 2026-12-10: "my gpu is pegged", "i can't tell what's happening from the
UI"): the module asks `/api/hands/status` every 5 s on any tab (`watch`) and
follows a check it did not start (`attach`), the top bar's status pill shows
`busyText` ("checking hands · flop 13 of 2,104"; `handsBusy` in app.js, a
click opens the tab), the run line has STOP, the hand on the solver, the pace
and the time left, and the session list marks the busy session. Two GTOpen
programs can run from one folder (Pan has one on port 3737 for the phone and
one from the Start Menu, and looked at the one that was not checking): they
share `saves/hands/` but not their state, so the program that runs a check
keeps `saves/hands/checking.now` fresh (`keep_mark` in `hands.rs`: its
process id, the time, its status, every two seconds) and the other answers
`/api/hands/status` from it, refuses `run`, a fresh `save` and `delete`, and
passes `stop` on through `checking.stop`. The mark only SHOWS a check; it
cannot keep two apart (both programs asked at the same moment read "nobody",
both start, and on one session each writes the whole results file over the
other's: 77 of 100 tries in a test with two real programs). What does is
`RunLock` (`claim_in`): `run` takes an operating-system lock on
`saves/hands/checking.lock` (`File::try_lock`) before it starts the worker
and the worker gives it back when it ends. A program that crashes or is
killed loses the lock with its process, so there is never a stale lock to
clear; the file itself stays and holds nothing. The page needs nothing for this: it
follows that check like any it did not start, and reads the session again
when it ends (`finish(name, own)`) instead of writing back its own copy.
Reports and solves are NOT told of each other across programs. The server's
`seconds` only moves when a flop ends, so until the first one has the page
counts the time itself.
The replay's last step is HOW THE HAND ENDED (Pan, 2026-12-17, at the last
action of a river bet that was called: "Do I not get to see the outcome of my
hands?"). The reader keeps it as `hand.end` (`endOf` in `hand_history.js`):
`won` by seat from the "collected" lines, `shown` only from a "shows [..]"
line (the SUMMARY says "showed" of the user even when nobody showed, so it is
not read), `rank` the file's own words for a shown hand, `out` a CoinPoker
cash-out ("cashed out the hand for", paid by the site and not from the pot),
and `runs` for a hand run more than once (each board with its winners; the
first board stays the hand's `board`). `replayFrames` adds one frame with
`end: true`: the uncalled part of the last bet goes back, the pot is paid,
`net` is the user's stack after less before, `rake` the pot less what was
taken (null with a cash-out). `endWords` writes the panel (`endPanel` in
`my_hands.js`), the table turns the shown cards over and puts WINS on the
seat, the strip gets a RESULT dot. The result is plain ink, never green or
red: those colours mean a decision against the solve, and losing a pot is
not a mistake. A session read in before 1.48 has no `end`; the last step
then says to drop the file again, and `addFiles` puts the endings on the
hands the sessions already hold (`fillEnds`, saved without `fresh`, so no
check is lost and no session is made). Checked on Pan's own export
(16,290 hands): see the pull request. Page only.
The list shows that result too (Pan, 2026-12-19: "Can you show a column of
how much I won/lost in the hand so I can sort by that as well"): the column
RESULT, BB after THE SPOT, the facts of the hand on its left and the check
on its right. `handNet(hand)` in `hand_replay.js` is the last frame's `net`
(kept per ending, the list is drawn often; 0 for a hand folded with nothing
in, null with no ending or no winner named) and `netText` writes it with its
sign, in plain ink like the replay. The first click on the heading sorts the
biggest loss first, the second the biggest win; hands with no result go to
the bottom either way, and unchecked hands keep their place (their result is
as real as any). Under 1,400 px of window the list's cells sit closer, so
the list is no wider than it was before the column. Page only.
CoinPoker's own export is NOT the PokerStars text (1.30.0 read every hand of
it as "not no-limit hold'em"; made-up hands in every shape are in
`tools/fixtures/hands_coinpoker.txt`): the header says `NLH (₮sb/₮bb)` or
`(₮sb/₮bb/₮ante)`, and `NLH BombPot` or `PLO 4` for the games the reader
leaves out and counts (`gameOf`, `readHistory`'s `left`); the user is always
`Hero` and the others a new random id each hand; `P: ALLIN ₮x` is an all-in
call, bet or raise alike, x the chips put in NOW; `P: STRADDLE ₮x` is the
first line AFTER the cards; `P: posts auto big blind ₮x` is an extra blind;
a blind posted all-in ends in ` ALLIN`; `P: RETURN ₮x` is the uncalled bet;
`SPLASH dropped ₮x` before the blinds is a splash pot; a hand run twice
names its streets `FIRST FLOP` (even one with betting on it), `SECOND TURN`,
and the reader keeps the first board, since everyone is all-in before the
boards part. One table has small blind = big blind = ante, where the small
blind may check: `gameFit` does not check a hand whose ante or small blind
is more than `FAR_BB` from the game's. One export holds every stake the user
played, so a session is named by the usual one (`usualBb`).

SHARE SOLVES, the opt-in gift of studied flops to the public pool (top bar
item and panel `web/js/share.js`, `node tools/test_share.mjs`; server
`crates/server/src/share.rs`, `cargo test --release -p server share`; file
format and matching `crates/solver/src/share.rs`; relay
`tools/datagen/relay/`; user guide: docs/contribute-compute.md, "Sharing
solves from the app"). It is OFF until the user turns it on, and the user
agreed to exactly this (2026-12-11): every upload passes the pool's
validator; shared solves stay apart from the training mix (`user/` in the
dataset) and are picked by kind with `tools/leafnet/catalog.py`; no hand
history, none of the user's cards and no screen name is ever sent, and the
panel says beside the switch what is; no account of any kind and no name are
needed (anonymous is the default, the name an optional box). Keep all of
that true in any change, and when a change sends anything more, say it in
the panel's two lines first.
What is shared is the user's OWN SOLVE as it finished, with its bet sizes
(the user, 2026-12-11: "I just don't want users to have to be double-solving
everything if they select to share their solves", and a pool with varying
bet sizes is worth having beside the pool's one menu). `offer_solved` takes
a finished solver from three hooks: a postflop solve that ends "done" on a
flop, each flop a plain report solved (`solve_board`, never a sweep or one
with a villain), and each flop My Hands solved (`run_job`, before the walk).
`own_example` keeps it only when it is a plain solve (no locks, profile
locks, trust dial, fits or ICM), accurate to 1% of the pot
(`OWN_MAX_EXPLOIT`), and its ranges are a kept Lab situation's: the server
keeps what `/api/preflop/export` handed out while the switch is on
(`note_export`, `PreflopSolver::share_situation`: a plain Lab solve only, 50
rounds or more) and matches class weights, pot and stack
(`Situation::matches`), so typed, pasted or edited ranges and the charts
never match, which is how the dataset's promise (no outside ranges) holds.
My Hands names its Lab export in `job.lab` (set by CHECK; `nameLab` in
my_hands.js names it for sessions checked before the switch) and shares the
export's two ranges on the flop that was played with the hand's own pot and
stacks (`Situation::same_ranges`; the user chose the real flop on a card). A
hand whose cards were added to a range is not class-uniform and is left
out. That solve's bet sizes hold the sizes bet in the hand, and the panel
says so. The example is `menu: "own"` with a `tree` (`OwnTree`: the sizing
only), ranges as solved (no tokens), values from `datagen::values_of`, a job
number made from all of it. Nothing is solved again.
One option (`Settings::pool`, a tick under Set up, off by default) brings
the first version back ON TOP: the SITUATION is also solved once more on the
pool's menu (`offer`, `offer_hand` on a new random flop, `pool_solve`) by
the worker, only while nothing else wants the solver (`busy`), eight quiet
seconds after it; every job entry point calls `share.stand_down()`, which
ends such a solve at once. A new kind of job must call it too and be added
to `busy`. With a GPU build it uses the GPU only (takes `gpu_turn`), without
one only small trees. Unticked, whatever waited is forgotten (`drop_queue`).
Hooks write small files into `saves/share/inbox/` (`.ex` a finished example,
`.json` flops for the pool solve); the one program holding `worker.lock`
takes them in (each solve once, `seen.txt`), seals files of up to 200
examples (25 when nothing more is coming; while a hands check or a report
runs the file fills up) and sends them to the relay with the system's
`curl`; a refused file moves to `saves/share/refused/`, anything else is
retried. Everything is in `saves/share/` (gitignored). The top-bar item
reads SHARE SOLVES on and off (the user's wording) and says on every tab
when a pool solve is on the solver (the lesson of "my gpu is pegged"). The
relay (Render's free plan, `render.yaml` at the root, deployed by hand
there; Hugging Face Spaces stopped being free in July 2026) checks the
format strictly (`space/check.py`, versions 1 and 2) and opens the pull
request with a token that can do only that. The app reads the relay's
address from `tools/datagen/relay/address.json` on master before it sends
(`relay_now`, `relay_address`: a plain https host only; `""` pauses
sharing), so the relay moves without a rebuild, and asks its `/health`
whether it reads this build's file version (`relay_reads`), so an old relay
makes files wait instead of refusing them for good; `RELAY_URL` is the
fallback, `GTOPEN_SHARE_RELAY` names one outright for tests. A free relay
sleeps: a page that is not its JSON answer is never a taken file. The
validator (`validate.py`: `USER_PATH_RE`, `check_user`, size caps on every
file) and `solve-cli datagen verify` (`verify_user`: exact fields,
`OwnTree::check` before any tree is built, a node budget, a sample the
sender cannot predict, an own solve solved again on its stored sizes) treat
every file as a stranger's data. A format change needs all three updated:
validator first, then the relay, then apps. Hugging Face cannot be reached
from the cloud machines: uploads are tested on the maintainer's desktop.

Size sweeps ("dynamic sizing", `crates/server/src/sweep.rs`,
`crates/solver/src/size_sweep.rs`): `/api/reports/run` with
`"sweep": {"player": 0|1, "sizes": [25,33,50,75,125], "target": 0.15,
"refine": 3, "max_iterations": 1000, "keep_variants": true}` solves one
single-size tree per candidate size of that player's FIRST bet on the root
street (IP's = the bet after a check), everything else keeps the Setup menu.
Best = highest root EV for that player; up to `refine` golden-section solves
(log-size, 0.5% steps) between the best grid size's neighbours; sizes TIE when
the EV gap is within the two solves' summed exploitability. The sweep file has
`"kind": "sweep"`, per-board `points` + `verdict` (`best`, `ties`, `band`,
`edge` = best grid size is the smallest/largest, no refinement) and a
`summary` (EV lost by always using each grid size). `keep_variants` also writes
`<name> size <label>` ordinary reports (`sweep_parent` set); deleting the
sweep deletes them. `"boards": [...]` replaces the canonical flop subset (any
report; Browse uses it for one board). A villain lock works (`villain.player`
must not be the swept player): the hero re-adapts on every size.

Warm starts (`crates/solver/src/warm.rs`, `Carry` in `sweep.rs`): a size's solve
does not start from nothing. `Carry` keeps the regrets of the latest solve and
of the best-EV solve so far on the board (at most two, counted against the
memory cap), and `Solver::warm_start` copies the nearest one's regrets into the
new solver: trees walked together BY ACTION (fold/check/call alike, all-in with
all-in, other bets in size order; where the trees part the new one is cold),
average strategy empty, discount clock at `WARM_CLOCK` (20). The solver then
runs as always to the same target, on the CPU or the GPU, so the result is a
solve of the new tree to the usual accuracy, in fewer rounds. Measured: clock
0 / 10 / 20 / 40 gave 1710 / 1330 / 1260 / 1270 rounds against 2240 cold;
scaling the carried regrets up or down is worse than cold; a source more than
twice or less than half the size (`WARM_REACH`) is about break-even, so it
starts cold. With a villain lock the copy is taken before the lock goes on.
Only the branches the new solve walks are filled (one card of each group its
suit symmetries make alike, the same choice as `cfr.rs` and `gpu/plan.rs`);
on the GPU a filled twin branch would count as held data and be snapshotted.
On the 5090 (eight flops, grid + refine, 0.15%): warm-started solves 11,020 to
6,280 rounds, 232 s to 170-177 s; whole run 289 s to 237-248 s; rounds repeat
exactly run to run. About 2 s of each GPU report solve are not rounds (set-up,
download, read-out), which is why seconds fall less than rounds. A solve that
saves no rounds costs about 0.5 s more than cold (1 solve in 41).
`"warm_from"` in a detail row says which size a solve started from (null =
cold). `SOLVER_WARM=0` solves every size cold: a test switch for
`tools/research/size_sweep_timing.py` (run it against a cold and a warm server,
then `compare`), not a setting. Tests: `tests/warm.rs`, the `Carry` tests in
`sweep.rs`, `tests/gpu.rs::gpu_warm_start_is_a_head_start`; manual bench
`tests/warm_bench.rs`.

The quick first pass (`crates/solver/src/first_pass.rs`, card only; the idea is
Thomas-MMJ's, #291): before a flop is solved from nothing, a much smaller game
is, in which similar turn cards and similar river cards are one card
(`clusters.rs`). Its regrets go to every card (each hand takes them from the
hands that play alike on the card that was solved: suit for suit where that is
the same hand, else the nearest equities), and the real game then starts as
every warm start does, with an empty average and the clock at `WARM_CLOCK`.
- The regrets keep the clock of the rounds they come from (`regrets_ahead`);
  only the average starts at `WARM_CLOCK`. With both at 20, 6 of 16 flops
  slipped back after 60 to 170 rounds, to as much as three times their gap: one
  flop decision starts to swing, a little more each round. A plain solve can do
  that too (Tc7c3d with rich sizes, after round 280, just past its target), so
  a rise late in a solve is no proof of a fault in the pass.
- `Plan::of` / `Plan::of_three` decide by themselves whether a solve gets one:
  never a setting. Not with locks, fits, a player model or a saved solve, and
  not in reports, My Hands or the pool generator. It goes by how many strategy
  entries a round walks, suit twins left out (`walked_entries`): a smaller
  solve is over before the pass pays. 5090, to 0.3%, 2026-12-23: two players
  22 flops 65.6 to 58.3 s and four with rich sizes 60.5 to 57.6 s; three
  players Ks9d4c 236 to 183 s, Td9d6h 129 to 92 s, 380 to 630 million entries
  break even. A pass of 200 rounds or with 30:24 groups is no better.
- The small game's own accuracy means little (it called itself 0.3% where the
  real game stood at 2.2 and 2.9%): never show it. So the server shows no
  accuracy before the real game is measured, and STOP during the pass still
  plays and measures one round of the real game.
- `iteration` in the status runs from 0 to 20 during the pass and goes on from
  there; the time includes the pass. If anything about the pass fails, the
  solve starts from nothing.
- `SOLVER_FIRST_PASS=0` leaves it out and `1` gives one to every flop, however
  small: a test switch, not a setting. Tests:
  `tests/first_pass.rs` (card), those in `clusters.rs`; manual bench
  `tests/first_pass_bench.rs`.

When a solve checks its accuracy (`crates/solver/src/check_plan.rs`): a check
changes nothing in the solve but costs as much as a few rounds, so
`CheckPlan` leaves out those that cannot be the last one. Checks stay on the
old grid (every 10 rounds after the flop, two or three players; every 50 in the
Preflop Lab, where Leafnet refreshes). From the last checks it works out when
the gap will reach the target (a straight line in log round / log gap), goes 85%
of the way there, and never further than half the rounds done or four grid
steps. So a solve ends at the round where a check at every grid point would end
it. Preflop has a second mark, `SWITCH_GAP` (0.01 bb), where the card goes from
rotating samples to all 1,024: missing that round would change the digits.
Rounds and gaps are all it looks at, never the clock, so a solve ends at the
same round on every machine; keep it that way. `check_every` in `/api/solve`,
`/api/preflop/solve` and `/api/mw/solve` is a test switch: a number brings back
fixed spacing. Reports, My Hands and size comparisons still check every 20
rounds (the plan would save them 0.4%).

`CopyPace` (same file) says when a running solve is copied off the card so that
Browse can show it: at least a second apart and at most about 5% of the time.
This one does go by the clock, because a copy changes nothing. On a 5090 a copy
of a big flop costs as much as 17 rounds, more than all the checks. To
judge a change: `examples/check_trace.rs` records a solve's gap at every grid
point and replays a plan on it; `tools/research/check_timing.py app` runs
two builds of the server on ten spots and compares rounds, times and strategies.

Re-solves and edited spots go on from the last answer (same file, `warm.rs`):

- AFTER A LOCK. `Solver::locks_moved` is set by every change of the locks (and
  by a fit) and cleared by the next round; saves keep it. The solve loops then
  call `restart_after_locks`: the averages are scaled so that the old answer
  counts as `WARM_CLOCK` (20) rounds and the clock goes back to 20
  (`Solver::restart` in `rnr.rs`, `Kept`; the card does the same in
  `GpuSolver::update_locks`). Going on with every old round, as before 1.62,
  took two to three times the rounds, often more than a solve from nothing. A
  solve that still meets its target with the lock goes on as it was (a restart
  would cost it rounds). Scaling the regrets down is worse. So the iteration
  count RESTARTS with a re-solve: use `solves` in `/api/status`, not
  `iteration`, to tell whether a solve ran since (`solvesEnded` in
  `web/js/browse.js`).
- AGAINST A PLAYER MODEL (`read_villain`) only the hero learns. His regrets
  start from nothing at clock 0 and the averages keep a thousandth, so a line
  nobody plays still shows how it was played. On flops that takes 15 to 20
  rounds in place of 500 to 800, and ends nearer to a long solve than a start
  from his equilibrium regrets. `board_play` (reports) and WHY's private copy
  (`play_sometimes`) restart through the same call. Putting the model on the
  tree is a read-only walk over all cores (`ProfileWalk` in `query.rs`): on
  one thread it took longer than the solve (16 s on a flop of 1.1M nodes).
- AFTER AN EDIT of the spot. `build_spot` hands the regrets of the session it
  replaces to the new solver (`last_answer`) when `Solver::is_near` says so:
  same board, two thirds of both ranges in common, stack-to-pot ratio between
  two thirds and twice the old one, DCFR, no locks, no prizes, and room in
  memory for both. `carry_regrets` leaves the new solver at iteration 0
  ("ready"); `begin_carried` in `start_solve` puts the clock at 20. Hands are matched by their cards (new
  ones start cold), regrets scale with the pot, and when the number of sizes
  differs each new size starts from the nearest old one, sharing its positive
  regret. Very different ranges are WORSE than a cold start, hence the gate.
- NOT for a tree with many sizes: starting it from a few rounds of the same
  spot with fewer sizes gained nothing at 1.1M nodes, lost 15 to 30% on one of
  two flops at 3.4M and won 4 to 16% at 5.6M (RTX 5090).
- Tests: `tests/restart.rs`, `tests/warm.rs`, `resolve_tests.rs` in the server,
  `tests/gpu.rs::gpu_lock_change_restarts_the_averages_in_place`. Manual bench,
  old against new with a long solve as the judge: `tests/resolve_bench.rs`.

Browse's "find best size" box (`initBrowseBestSize` in `web/js/best_size.js`)
shows a thin progress bar while its one-board sweep runs. `/api/reports/status`
only says which solve is running (`step`: "size 50% (3/5)", then "refine 62%
(1/3)") and its `seconds` moves only when a solve starts, so the page works the
bar and the minutes out itself (`sweepProgress`,
`node tools/test_best_size_progress.mjs`): finished solves out of sizes +
`refine`, plus the clock inside the running solve. No refinement runs when the
best size is at an edge, so the result can show with the bar near 60%. The box
and the sweep's Reports view name the players by seat (BB, BTN) when the
sweep's saved `spot.positions` has them, else OOP / IP; the saved name ends in
the bettor's name ("Find best size JsTh6d BB").

## The standard study recipe (used for everything in gtopen-studies)

1. Build the villain-realistic tree; solve a baseline (~400-500 iters); SAVE it.
2. `generate` per-seat profiles from the baseline (use per-seat measured stats —
   position-blind averages produce identical villains, a known trap).
3. `table` to rule all non-hero seats → `solve` (≈best response, fast) →
   read `status.evs[hero]` and walk `node` for ranges.
4. Iterate hero seats; reload the saved baseline before regenerating profiles.

Do not read strategy off a rare line. `node` returns `branch_probability` (how
often the line comes up) and each `history` step's action frequencies. Behind a
step taken under 0.1% of the time, or below a `branch_probability` of 1e-6, the
ranges are not solved (two solves of one game differ by tens of points there);
below 1e-4 they are rough. The UI marks these spots (`web/js/preflop_reach.js`,
`node tools/test_preflop_reach.mjs`). To study such a line, rule the seat with
a profile or lock that takes the action and solve again. The UI has no control
for point locks, so its "How to study this line" steps (beside the title of a
spot that is not solved; `web/js/preflop_study.js`, `node tools/test_preflop_study.mjs`)
use a player model only: they name the editor tab, brush and stat for the
step, and the user does them.

Caveats to carry into any writeup: EVs vs frozen profiles are ceilings;
calibrated HU realization is pessimistic on no-initiative flatting (call ranges
are the soft numbers; folds and value-raises are robust); ordinary villain fold-vs-raise remains fixed per bucket/band. New app-generated
profiles learn responses from 25% of stack, so keep HERO off for joint solves.
Adaptive-seat gaps respect their fixed actions; fully fixed/frozen gaps remain
bleed. Historical fully fixed results and old saves keep their original model.
See `docs/preflop_modeling_fix.md`; the Data sample is online, not live casino.


## Research storage

- Research storage (user, 2026-10-03): keep at least 50 GiB
  (53,687,091,200 bytes) free on T:. Prefer `S:\GTOpen-research` for new
  bulk research output. Check actual free space and conservative peak output
  reservations before admitting work; defer writes that would breach the T:
  reserve. Keep useful research and verify full copies before retiring the T:
  copies. Preserve frozen scientific inputs and record any relocation explicitly.


- Research relocation (user, 2026-10-05): all remaining T:\GTOpen-research
  data was checksum verified and relocated to S:\GTOpen-research. T:\GTOpen-research
  is now a compatibility junction; keep bulk research physically on S. Inventory
  S once, avoiding double counting through the T alias. Relocation identities
  are recorded in S:\GTOpen-research\T-TO-S-RELOCATION-20261005.json; strict
  frozen identity checks must handle them explicitly before future admission.
  This storage-only request does not authorize resuming stopped research.
