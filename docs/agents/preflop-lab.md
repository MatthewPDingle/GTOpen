# Preflop Lab

The game settings, the HTTP API, the ready-made charts and how to run a study. Part of the notes for agents; the rules for every change are in [AGENTS.md](../../AGENTS.md).

## Game settings and HTTP API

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
- Which scenario a game comes from (`syncScenarioSelection`, after a refresh and
  LOAD): a game does not keep the name, and its settings come back written out (a
  stack for every seat, the sizes an empty box stood for). So the games are
  compared that two scenarios build (`scenarioGame` in
  `web/js/preflop_scenarios.js`), not what is in their boxes. A new box of the form
  goes into `scenarioConfig` as into `config()`. Some sites have tables with the
  same numbers: then the list names the one picked or saved last on this browser
  (`gtopen-pfl-scenario` in localStorage). A game with older flop values
  reads "Older flop values: <scenario>" there, as an entry of its own: picking the
  scenario is how to get today's values, and a list fires nothing for the entry
  that is chosen already. `node tools/test_preflop_saved.mjs`
  builds, saves and opens every built-in one, `node tools/test_preflop_scenarios.mjs`
  has the rule.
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
  blind ante need 8, a splash pot 12, a side game 42, seven-deuce 45, cold calls 79 and limps by
  seat 80), never sends `rake_threebet` with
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
- Limps: `limp` allows them, and `no_limp_seats` (the form's Limps line) takes
  them from the listed seats, which then raise or fold with no raise in. A
  stack no bigger than the blind keeps its all-in call. The page offers only
  seats that owe something, sends `limp: false` when all of those are off, and
  finds the small blind by its seat name (heads-up it is the button). Saves as
  `GTOPREFLOPI` (v18), never offered to the pool. See "Limps by seat" in
  `docs/technical_reference.md`; tests in
  `crates/solver/src/preflop/limp_tests.rs` and
  `node tools/test_preflop_limps.mjs`. Limps and cold calls share one
  control (`web/js/preflop_seat_list.js`): a tick box for everyone or nobody
  and every seat in view, a dash where a seat has no such choice. Matt picked
  it on 2026-12-30 over the two drop-down lists it was before. Keep the two
  alike. "Only the small blind" and "only the big blind" are kept as such
  (`sb`, `bb`), so they still hold when the number of players changes.
- Cold calls: `no_cold_call_seats` (the form's Cold calls line) takes the call
  from the listed seats where they face a raise before they have acted, the
  blinds included. The rule is one line at the end of `legal_actions_of`
  (`cold_call_barred`), which the builder and the size estimate share. A seat
  keeps the call against an all-in, or without a raise of its own to make: do
  not drop that, or aces fold to a shove. The page never offers it to the first
  seat to act. Saves as `GTOPREFLOPH` (v17), never offered to the pool. See "Cold
  calls by seat" in `docs/technical_reference.md`; tests in
  `crates/solver/src/preflop/cold_call_tests.rs` and
  `node tools/test_preflop_cold_calls.mjs`.
- `realization`: new UI scenarios use "leafnet" with `leaf_net: "v4"`
  ("learned flop values", on by default since 2026-11): the balanced model
  plus a net's correction at heads-up flop leaves, trained on exact flop
  solves. Since 1.56.0 a new game (one with tournament payouts since 1.89.0,
  server level 55) also names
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
- No blinds (both blind boxes at 0, the user's choice over a list of its own,
  2026-12-30; `smallBlind` and `bigBlind` 0 in a scenario): everyone antes and
  all `posts` are 0. The engine needs no field for it. The big blind box is 0
  or 1, nothing else: every amount is in big blinds. The page names
  the seats `positionsFor(n, false)`, button last, and sends `limp: false`:
  with nothing to call a seat checks. Without posts the seats act in the same
  order before and after the flop. Not for two players: `postflop_order` puts
  the first of them last after the flop, as for a small blind on the button.
  Tests in `crates/solver/src/preflop/no_blinds_tests.rs` and
  `node tools/test_preflop_no_blinds.mjs`.
- Splash pots: `splash` (default 0, the form's Splash box) is money the card
  room adds to the pot before the deal. No seat pays it: it is in every
  node's `pot` and in no seat's `invested`, so never rebuild a pot by summing
  `invested` (use the node's `pot`, or `pot_of`). The winner of the hand
  takes it, a preflop fold-out included; it is raked with the pot; not with
  ICM. Saves as `GTOPREFLOPA` (v10). See "Splash pots" in
  `docs/technical_reference.md`; tests in
  `crates/solver/src/preflop/splash_tests.rs` and
  `node tools/test_preflop_splash.mjs`.
- Side games: `side_game` (the form's Side game list: stand-up, squid, a prize
  for one seat) is money that depends on who wins the pot and never on the
  cards. `SideGame::gains` turns it into `gains[winner][seat]`, and every
  terminal goes through the ICM tables (`IcmTables::build_side`), so
  `s.icm` is set in a cash game too: ask `cfg.icm` when you mean tournament
  prizes. Rake and the three-player leaf net work with it, ICM does not. The
  leaf nets see `felt_pot`, the pot plus what winning it is worth. Never on
  the shared-CDF GPU plans. A flop export carries `side_gains`,
  and every page path that copies an export's `icm` to a spot copies that too.
  Saves as `GTOPREFLOPF` (v15). See "Side games" in
  `docs/technical_reference.md`; tests in `crates/solver/src/side_game.rs`,
  `crates/solver/src/preflop/side_game_tests.rs`,
  `crates/solver/tests/side_game.rs` and `node tools/test_preflop_side_game.mjs`.
- Folded cards: `folded_cards` (the page sends it with `card_removal` for every
  new game of three or more players, no switch) counts what the cards of the
  other seats do to each other, folded seats included. It is one factor per
  terminal and traverser in `reach_chances` (`CardsOut` in
  `preflop/removal.rs`; on the card `pf_removal_scale`): change the two together.
  Matt's rule for it (2026-12-31): it must not make solves slower. So the ranges
  of the seats still in are not reweighted: that doubled the time of a game with
  payouts. Read chances through `PreflopSolver::reach_chances`, never by
  multiplying `conditioned_mass` yourself. Saves as `GTOPREFLOPJ` (v19). The tag
  under 4 · MODEL says what a game counts (`blockersTag` in
  `web/js/preflop_blockers.js`). See "Folded cards" in
  `docs/technical_reference.md`; tests in `preflop/removal.rs`,
  `preflop/removal_tests.rs`, `gpu::removal_tests` and
  `node tools/test_preflop_blockers.mjs`.
- Seven-deuce (`side_game` kind `seven_deuce`) is the one side game that goes
  with the winner's cards. It has no `gains` (`SideGame::gains` is `None`,
  `s.side` and `s.icm` stay `None`): terminals price chips as in the plain
  game, then `add_seven_deuce` (`preflop/seven_deuce.rs`; on the card
  `gpu/seven_deuce.cu`, after every chip kernel and before the blockers
  rescale) adds the prize hand by hand. A flop with chips behind uses the
  numbers of `FlopPlay`, fitted on solved flops. Ask `pays_beyond_chips()` for
  "not chips alone", `has_side_game()` for "money moves to seats that
  folded". A two-player export carries `seven_deuce` (see
  `docs/agents/postflop.md`), a three-player one a `side_note` that the
  postflop page shows, because that solver has no such prize. Tests: `seven_deuce_*` in `side_game_tests.rs` and
  the seven-deuce cases of the GPU suites.
- Tournament payouts: `icm.stack_off` (0.4) is how often a flop is played for
  the stacks, `icm.stack_off_3p` the same for a flop three or more players
  see with chips behind. A game without the second one uses the first for
  both, as every game before it did, so keep it absent in a loaded game, and
  never send it without `leaf_net_3p` (`createIcmControls` in
  `web/js/preflop_icm.js`, `node tools/test_lab_prizes.mjs`).
  `IcmTables::build` turns them into weights and the card gets those.
  Measure a change with the examples `leafnet_icm_check` and
  `leafnet_icm_check3` and the scripts in `tools/stack_off/`.
- Hands ahead: `icm.hands_ahead` (3) plays the next hands, shove or fold,
  before the prizes are shared out. `web/js/preflop_ahead.js` decides which new
  games get it (somebody with 12 bb or less, no bounties, no straddle, server
  level 91) and `IcmConfig::validate_ahead` refuses the rest. All of it is in
  the values `IcmTables::build` makes, so no kernel knows of it. `icm/ahead.rs`
  plays every hand out with three players; with more it adds a stack's
  correction up from a few hundred played hands: after a change
  compare `Ahead::change` with hands played out, as its tests do. Endings where
  three are all in are the roughest. `icm/race.rs` prices tables with many
  players elsewhere. See "Hands ahead" in `docs/technical_reference.md`; tests
  in both files, `crates/solver/src/preflop/icm/tests.rs` and
  `node tools/test_preflop_ahead.mjs`.
- Bounties: `icm.bounties` (`{seats, elsewhere, paid, start?}`, the payouts'
  unit; the form counts in starting bounties) adds the bounties taken and a
  chip share of the ones left to every ICM outcome (`icm/bounty.rs`,
  `Endings` in `preflop/icm.rs`). `EquityTable` counts a tie as half a win,
  which pays half a bounty that nobody won: two-player all-ins take the split
  apart with `TieTable`, on the CPU in `icm_add_split`, on the GPU in
  `pf_icm_split`. Payouts without bounties need it too, because nobody busts
  in a split pot (issue 345); only payouts linear in chips, such as winner
  takes all, go without. Any new kernel that prices an all-in must do the same.
  Saves as `GTOPREFLOPD` (v13). After the flop `PostflopIcm.bounties` does
  the same in `IcmPricer` for two and three players (`takers` says who won
  the busted player's last chips). Not in My Hands yet.
  See "Bounties" in `docs/technical_reference.md`; tests in
  `crates/solver/src/preflop/icm/tests.rs` and
  `node tools/test_preflop_bounties.mjs`.
- Side pots with payouts: a seat's chance to win a side pot comes off the
  ways to lose everything in which that pot goes to a new winner
  (`icm_lost_later` in `preflop/icm.rs`, `STEP_LATER` in `gpu/icm.cu`), so
  `v_t[t] - v_t[t + 1]` alone is not a pot's coefficient. Check a change
  there with `side_pots_pay_the_prizes_of_really_dealt_hands`.
- On the normal GPU plan, `PreflopGpu::packed` also covers coupled side
  pots. Keep the sample windows on whole batches. The writer stores the
  class and batch-relative prefix location together. For different stacks
  the ICM pass can share the inner win and split sums by reach block.
  Refresh every row for a check and the first learning seat, then only the
  rows owned by the last seat that updated. Test with `gpu::icm_tests`,
  `gpu::side_pot_tests` and `crates/solver/tests/preflop_side_pot_perf.rs`.
- New games price a pot that three players can win with all three hands dealt
  from one deck (`three_way_table_v1`, `preflop/three_way.rs`, since January 2027),
  and pots of four and more by `coupled_deck_v1`: 1,024 deterministic
  latent-strength samples (seed 90210), whole-pot shares net configured rake,
  no positional realization multiplier. The samples are not a shared physical
  deal; overlapping premium ranges still expose large card-removal errors there.
  Do not claim full multiway postflop solving, or exact equity for four and
  more. A save keeps the model it was solved with (`legacy_product`,
  `coupled_deck_v1`), and so does RE-SOLVE. Build a fresh game to change models.
  V2 saves require model metadata and are refused by old binaries.
- The exact table itself (`cache/preflop_eq169x3_exact.bin`) is read by tests and
  by `build_three_way_table`, which makes what a solve prices with from it, two
  files compiled into the program: the short form (`preflop/three_way/short.bin`)
  and the deals with a pair that both opponents hold most of the time
  (`blocked.bin`: without them aces against two such ranges of aces were off by
  more than half of the pot). Run it from the repository's root after a change of
  `three_way/squeeze.rs` or `three_way/blocked.rs`. The processor and the cards
  read both, so change their layout and the sums in `three_way.rs` and in
  `gpu/three_way.cu`. Tests: `cargo test --release -p solver --lib three_way`, on
  a card `--lib three_way_tests`.
- Nearly all of a preflop solve on the processor is spent in
  `CoupledDeck::equities`. It goes through eight particles at a time and works
  out each group of equal hands once, without branches. In the plain loops it
  had before, groups with branches for ties and zeros gave the same strategies
  and were slower: a round of a six-max game 0.72 to 1.13 s, 2026-12-27 (#360).
  Time a six-max game before and after any change to it.

## Endpoints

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
"final_check"`; a build or load over a running solve skips the check; `phase:
"waiting"` is a solve that waits for a stopped postflop solve to free the card,
`"starting"` one whose AMD card is checked first),
`node` `{"path":[i,j,...]}` (action indices; returns actor, actions+freqs,
`strategy` as na×169 action-major flat array, per-class reach), `action-evs` `{"path":[i,j,...]}` (plus optional `"hands": false` to skip the
per-hand array, used by My Hands at server level ≥ 56; what each hand and action
is worth at a decision, see "EV view of the grid"; 409 while a solve runs), `generate`
`{"seat":i,"stats":{...},"name":"..."}` (stat-driven profile from the CURRENT
solved equilibrium — solve a baseline first; returns `profile` + `implied`
readback), `table` `{"seats":[{"frozen":bool,"profile":obj|null}...]}` (rule
seats; a table where all non-hero seats are ruled makes a plain solve = hero
max-exploit; 409 while running), `hero`, `lock`/`unlock`, `save`/`load`/`saves`
(named baselines — save solved baselines, reloading beats re-solving; a save
keeps the last accuracy check when it was taken at the game's last round,
`Measured` in `preflop/save.rs`, an optional field that an older GTOpen skips;
`saves` lists `{name, bytes, saved, rev}`, the newest first, and `saves/delete`
`{"name":"...","rev":"..."}` deletes one, see [Saves](postflop.md#saves)),
`export` (send a HU flop node to the postflop solver).

`HudStats` for `generate`: `vpip, pfr, threebet, fold_to_3bet, fold_to_4bet?, squeeze,
fourbet?, flatten` (naiveté 0..1), `raise_size` ("min"/"max"), and measured
overrides `cont_vs_raise?` / `cont_squeeze?` (use these — the VPIP-derived
blend can't express sticky pools). Class order for 169-vectors: index
`= hi*13+lo` for suited, `lo*13+hi` for offsuit, and `rank*14` for pairs; see
`class_parts()` in `crates/solver/src/preflop/equity.rs`.

`fold_to_4bet` is an optional percentage (0–100) of the player's 3-bets,
including squeezes. Blank, missing or null keeps the entire old VS 3-BET+
policy. A number creates `response.vs_4bet` alongside the five buckets. Only a
prior raiser facing a 4-bet or later raise uses it. Cold and called-only seats
keep their responses. The hands that stay are ranked by equity against the hands
that 4-bet (`hands_that_4bet`), not against any two cards, or AK folds. Point
locks, adaptive play and supported contextual predictions still take priority.
CUDA uploads the same `forced_sigma` as CPU. In the editor choose **VS 3-BET+ →
Vs 4-bet+ after raising**. Server level 69 understands this range and `vs_4bet:
true` on `model-evidence`. The field stays editable with measured 3-bets and
squeezes enabled. Older engines silently discard the new range on `table`, so
the page gates it. Run `preflop_fold_to_4bet` with and without the `gpu` feature
and `node tools/test_model_editor.mjs`.

### The row above the chart

One row, as wide as the grid (the user's wish, 2026-12-30, about the bars that
stood there: "the stuff in between looks sloppily arranged"). `pixel_grid.js`
writes the grid's width into `--grid-width` on the panel (`data-grid-width`), and
the row, the locks, the study steps and the lock box above the grid end there.

- Left, what the grid shows and how far to trust it: Strategy or EV, a state tag,
  the "not solved" warning with its steps, Evidence. Right, what can be done with
  it: node locking, copy range. A new control goes into one of the two groups.
- A state is one word (`.pfl-state`), its tip the rest: PREVIEW (`previewTip`), or
  after a lock change OLD SOLVE with RE-SOLVE beside it and RE-SOLVING while that
  runs (`#pfl-stale`). One of them at a time, and no bar over the grid: it would
  move the grid each time a solve starts or ends. The tag must not become `inert`
  or be made anew at every poll, or its tip closes under the mouse.
- The locks have a line of their own, only while there are locks or an undo.
- The row says nothing about who acts or what they face: the ribbon does (the
  user's wish, 2026-12-29, when "UTG to act" and a box per seat went).
  `#pfl-nodetitle` has words only for what the ribbon cannot say: a flop's
  players, pots and SPR, who wins when everyone folds, an error.

### EV view of the grid

The Strategy | EV switch above the grid. `web/js/preflop_ev_grid.js` holds all of
it; the lab calls `show` when it has painted a decision and `leave` when a
player's range is opened for painting. The EVs are
`PreflopSolver::measured_node_evs_for` (`preflop/ev_view.rs`) through POST
`action-evs`, which needs server level 56. They are asked for only while EV is
on, one question at a time (each holds the solver), and kept by `publication`
and line. The grid asks with `"give_way": true` (server level 80): when a click, a
solve or another window waits for the game, the server breaks off (`chart_evs`) and
the reply is null. That is no failure: the grid asks again (`ASK_AGAIN`), or when the
player comes back to the decision. My Hands does not give way. For every non-seven-deuce game, `actions` and `hands` are computed in
one paired `traverse_checkpoint` pass over the decision's children (sharing all
terminal evaluations instead of traversing the subtree twice); only seven-deuce
games run a separate `avg` pass when `hands` are needed, and My Hands passes
`"hands": false` at server level ≥ 56 so it skips `avg` altogether.

- The grid counts from a fold, as Browse does (`foldEvs` in the page): a fold is 0,
  green beats folding. Counted from the deal, four in five of the hands the big blind
  rightly defends against a button raise were red. The reply's `zero` (169, server
  level 80) says what giving the hand up is worth: the fold where there is one, else
  (checking is free) what the seat has in. With payouts or a side game that is what the
  seat ends with when the hand is checked down and each of the others takes the pot alike
  often (`give_up_values`), as Browse counts it after the flop. The line under the grid
  says which zero it is. An older server sends none: `foldEvs`.
- The server sends both numbers counted from the start of the hand, like `status.evs` and My Hands:
  in a game for chips a fold is worth exactly minus what the seat has in (0 with
  nothing in, -0.5 for the small blind, -1 for the big blind). Prizes and side
  games also pay a folded seat by who wins, so there it is not. `diagnostic_action_evs`
  counts from a fold = 0 instead.
- `hand` (169) is the hand as the chart plays it, now and later: `traverse` mode 1
  from this decision. Over the first seat's range at the first decision it averages
  to that seat's EV as `evaluate` measures it. `status.evs` is measured just before
  a solve that ends prices its three-player flops for the last time, so it is a
  little off that while the gap is large. `evs` (na×169, `action_values`) is each
  action with the best play after it, so the best action is worth a little more
  than the hand. Never build `hand` from `evs` and the frequencies.
- After a lock or a changed player, and before the next solve, the learned flop
  values are worked out for the new ranges just for the answer (`evaluate` leaves
  them in place). With the values of the last solve, a small blind who calls a tenth
  more often put single hands off by up to 0.45 bb, one who always calls by 1.4
  (three players, 40 bb). Of the three-player flops only those behind the decision are
  priced again: in a 166,000-node game that made the first decision 6 s instead of 2,
  the big blind's stayed at 0.03 s. The next solve is the same whether or not somebody
  looked.
- In a seven-deuce game the prize on a flop goes by the whole range that gets
  there, and `evs` prices an action as if the whole range took it. So there a hand
  can stand a little above its best action (0.009 bb at most in a 60 bb game of
  three).
- An EV that does not exist is null, never 0: the hand does not get here, it has no
  strategy here, or the others never come. With Trust the read under 100% every
  `hand` is null and `note` says why.
- The unit is the built game's (`evUnit`): bb, ICM bb, or bb incl. side game. The
  color scale is the same on both sides of 0 and goes by the square root.
- Tests: `cargo test -p solver --lib --release --locked -- preflop::ev_view`,
  `cargo test -p server --bin gto-server --release --locked -- preflop_ev` and
  `node tools/test_preflop_ev_grid.mjs`.

### Node locking beside the chart (issue 312)

The box sits beside the chart only where a full-size chart leaves room (the
chart area is at least `BESIDE_WIDTH` in web/js/preflop_locks.js, 1200 px, the
same number as the container rule in app.css). Narrower, it goes above the
chart, so the chart never shrinks for it. The button `#pfl-lock-open` in the row
above the chart opens and closes it. Until the player presses that, it is open
beside the chart and closed above it. Their choice is kept in localStorage
(`gtopen.pflLockOpen`). A pick in the chart never opens a closed box; the button
names the pick. A finger that picks a hand gets no tip over the
chart but its numbers in the line under it
([browse-and-page.md](browse-and-page.md#tips-and-a-finger)).

In the solver tree, follow the strip to a decision. Leave the hands unpicked
to set frequencies for the arriving range. Click cells or use arrows and
Space/Enter to pick hand classes (← and → only while a cell has its ring, else
they [go along the line](browse-and-page.md#the-keys-that-walk-a-line)). Esc
drops the picks. Freeze keeps every hand's exact strategy, but for the hands
that hardly ever came there (below). Click a lock to go there, × to remove it,
or use Undo (Ctrl/Cmd+Z), Redo (Ctrl/Cmd+Shift+Z or Ctrl+Y) and Clear all.
RE-SOLVE in this box solves the game on screen, even if the setup form has been
edited. HERO, frozen seats and player models still constrain who can adjust.
The pre-solved GTO charts and decisions with no strategy have no lock editor.

- Under `/api/preflop`, POST `lock` with `{"path":[0,0,0,1,0],"target":{"method":"least_loss","freqs":[0.7,0.2,0.1]}}`
  for BB facing a BTN raise when the menus are fold/open and fold/call/3-bet.
  Follow the indices in `node.actions`, even when the box shows raises first.
  Each size is a separate action. The box requires 100% and sends fractions.
  The API normalizes finite nonnegative weights only when their sum is
  greater than 1e-9 and at most 1e9 (after reading each weight as f32).
  A path alone freezes a reachable decision. Unless the strategy is forced,
  every arriving class needs accumulated play. Re-solve after widening an
  earlier range if a newly arriving hand has none. The existing `policy` and
  flat, action-major `strategy` forms still work. Send at most one of
  `target`, `policy` and `strategy`.
- `scale` rescales the current mix. Pure hands can make the target impossible
  with multipliers alone, so excess mass then moves proportionally to actions
  that are short. `least_loss` uses Browse's quick fit at current action EVs.
  It respects downstream point locks, frozen seats and profile rules even
  where the seat's reported bleed allows a free best response. It refuses
  a fit without finite action values. With Trust the read active
  (`rnr_active`, including a dial explicitly set to 100%), use Scale or Hands.
  The adapting opponents and HERO both train in that mode.
  Scale and Least EV loss use the acting seat's reach including 6/4/12 combos per class. These
  are point strategies. If earlier play changes the arriving range, the
  displayed percentages can move. `{"method":"hands","hands":[168,167],"freqs":[0,0,1]}`
  edits AA and AKs. Like Browse, the decision holds every other hand at its
  current play. Suits within a class share a strategy.
- A seat that learns nothing more, with HERO on or frozen as solved, plays its
  averages whatever a lock brings it, and a decision locked as solved plays the
  lock. For a hand that hardly ever came to a decision the average is the play
  of the first rounds, which was still random. So `settle_averages` (when a
  seat is held) and `settled_average` (when a lock is made from the solve) in
  `locks.rs` give such a hand the play the solve would make now, from its
  regrets. "Hardly ever" is under 5% of the weight of the hand that came most
  (`NEWCOMER`). It was measured with three seats, 100 bb and 500 rounds: the
  button is made to open and faces a 3-bet, the others play as solved. What its
  answer loses per hand: 1.68 bb before and 0.000 now for its usual 2.5 bb
  open; for a 14 bb open the solve hardly uses 2.07 bb before, 1.92 at 0.1%,
  0.17 at 1% and 0.035 at 5%. Without a lock no seat's EV moved by more than
  0.00002 bb after 200 rounds. A held seat whose decision was locked all
  through the solve keeps the lock's play there when the lock is taken off.
- GET `locks` lists each path, line, actor, reachability, edited `hands` (when
  present) and whole-range action frequencies. `hand_freqs` is the mix of the
  edited hands if all of them play alike. POST `unlock` with a path, or
  POST `locks/clear`, `locks/undo` or `locks/redo` with no body. A clear counts as
  one edit. The game keeps up to 100 edits and 2,048 changed nodes, always
  retaining the latest edit. Saves keep strategies, picks and pending changes.
  A build or load starts a new history. Confirm before replacing locks.
- The box requires server level 43 and a game stamp. `spot`, `load`, `session`,
  `locks` and lock writes return `lock_state`. The same fields appear directly in
  `status` and `node.publication`. Use `lock_count` at that revision for the
  discard prompt while the list loads. Send `?expected=<session_id>.<revision>` on
  lock edits, `stop` and `spot` (`empty` for the first build), or `expected` in the JSON
  body of `solve`, `load`, `save`, `table`, `hero` and `trust`. The last three return
  `lock_state` for the next operation. A stale stamp or an edit during a solve
  gets 409. Older clients may omit the stamp. Only the explicit no-game
  response means empty. A page that outlives its game (GTOpen restarted, or
  another tab built one) says which it was and keeps the form, SOLVE, BUILD and
  LOAD working. Each asks `status` first. Recheck a failed session read before
  replacing a game. When another tab advances the revision, get the matching
  `session` before sending the whole table again. `session` and `load` return
  `table_frozen` for the table's own freezes. The effective `frozen` mask
  includes HERO's temporary freezes. The save indicator and the lock list
  each belong to their own revision, even when a model reset leaves zero
  iterations.
- SAVED OR NOT is the server's word (`crates/server/src/preflop_saved.rs`, server
  level 63): `status` and `session` have `saved`, the name of the save that holds
  the game exactly as it is now, or null. It goes by the revision, which every
  solve, lock and change of the table moves on, not by the number of iterations: a
  solve after a lock can end at the round the save was made at. And it goes by the
  size and time of the file, so a save that was deleted or written over names no
  game. `save` returns the name as the list has it ("a" over "A" is one file on
  macOS and Windows). `status.opened` is true from `load` to the next solve. The
  page takes the name from every status (`takeSaved`). It does not poll while
  nothing runs, so it asks once when the user comes back to it (`lookAgain`).
  Without the field (an older server) it goes by what it did itself.
  `locks_moved` keeps OLD SOLVE
  visible until a new answer is published. Strip comparisons use the line
  visible before the first pending edit and last only on this page.
- OLD VALUES (server level 99). Loading builds the prices of a game again, so after
  a fix to them a saved play answers amounts that are gone. A save therefore has
  a number, `values` in `crates/solver/src/preflop/save.rs`; with another number
  than today's the game opens as after a lock: `locks_moved` with `old_values`
  beside it (only the words differ), no accuracy, and the next solve weighs the
  play before it restarts. RAISE THE NUMBER with every change to what a
  tournament hand is worth, for the games it touches. `saved_values_tests.rs`
  has four such games and fails when one moves. Cash games have none: their
  nets and estimates are named in the save and stay as they were.
- Checks include `node tools/test_preflop_locks.mjs`,
  `cargo test -p solver --lib --release --locked -- preflop` and
  `cargo test -p server --bin gto-server --release --locked` (includes the
  session replacement and save isolation tests).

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
What the editor has to say goes to the dialog's own line (`managerStatus`), not
to the first `role="status"`: the editor above it has hidden ones
(`node tools/test_model_editor.mjs`).

A model's answer to a raise moves with what the call costs
(`crates/solver/src/preflop/price.rs`, counted in
[raise_sizes.md](../raise_sizes.md)). The policies in a profile are for an
ordinary raise. `ProfileResponse.usual_prices` says what that costs, by
situation, and `generate_profile` writes it. A situation that is not listed
answers every size alike: that is every profile saved before 1.121.0, so a
saved game keeps the answers it was solved with. A band by size
(`cont_vs_raise_bands`) has a price of its own there (`raise_3.5`) and moves
around it. Measured `spot_rule` ([spot_rule.md](../spot_rule.md)), `raise_tilts`
and `contextual_reraise` go first. The seats
move the folds too (`PreflopSolver::seats`), not heads-up. `fold_to_3bet` is the
raiser's own rate; who came in otherwise has `REBET`, `CALLED` or `LIMPED`.
`fold_to_4bet` (`response.vs_4bet`) is the 3-bettor's and moves the same way.
Antes and a splash are not in the price.
The share is one of the hands the seat has left there: `range_at` plays the
model through the line, every earlier decision at the price it had. Answers are
kept by `PNode::past`, one number for all the model looked at on the way, so a
new input of `profile_sigma` goes into `past` too (a test asks every node alone
and after all others: `--lib preflop::price`).
A lock on one of the seat's earlier decisions goes before the model there, and
its key holds it too (`locks_above`).
Hands painted in the editor are listed in `ProfileResponse.painted_hands` and
stay as painted. Tests: `--test preflop_price`.

## Pre-solved GTO charts (Range Lab data)

The Preflop Lab's "Ranges from" choice can walk ready-made charts instead of
solving. The app calls them "Pre-solved GTO charts" everywhere a user reads
(never "Range Lab", which nobody outside the project knows, and no longer
"Canonical GTO charts"); the solver choice reads "GTOpen's solver (Leafnet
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

## Folders of ranges

The third "Ranges from" choice opens one folder in the tab. Players name their
own folders. See the examples in
[Using GTOpen](../using_gtopen.md#open-a-folder-of-ranges).
`web/js/range_folder_window.js` previews a pick or drop. `range_folder.js` reads the
line from each path, keeps games apart by parent folder and sends only the
range text to Setup's `/api/range/parse`. Limit the selection to 5,000 files,
128 KiB each and 8 MiB of ranges in all. A folder that names a seat or an action we
cannot read means no answer (`gameOf`): left out, a 3-bet passed for an open. This
goes for the picked folder too: the browser gives its name and nothing above it, so
"vs_3bet" with `BTN_raise.txt` inside is no open. Some names look the same at the top of a
library and inside one ("BTN"), so the window asks for the bigger folder (`midHand`). When
you change the names it reads, try every folder of a library as the picked one. The names
were checked on four public libraries (read their names, never copy their ranges here).

A range in such a file already includes the earlier actions of that seat. Check duplicates and overlapping
weights on the 1,326 combos before averaging suits. The grid uses the Lab's
usual reach and action-major strategy in 169 classes. Copy range uses the
combos. Copying a complete decision into a player uses the model editor's
existing paste, undo and save. Keep the solve, the ready-made charts and the
folder on their own lines. A folder supplies no stacks, pot, EVs or locks.
Tests run with `node tools/test_range_folder.mjs` and
`cargo test --locked -p solver --lib range::`.

## The standard study recipe (used for everything in gtopen-studies)

Recent study outputs and a findings summary live in
`C:\Storage\dev\coinpoker\gtopen-studies\` (Windows) — read `FINDINGS.md` there
before redoing analysis that already exists.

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
`node tools/test_preflop_reach.mjs`). "How to study this line" takes the player
back to the earlier decision. Give the rare action a higher frequency, lock it
and re-solve. The player model guide still names the editor tab, brush and
stat for that step (`web/js/preflop_study.js`, `node tools/test_preflop_study.mjs`).

Caveats to carry into any writeup: EVs vs frozen profiles are ceilings;
calibrated HU realization is pessimistic on no-initiative flatting (call ranges
are the soft numbers; folds and value-raises are robust); ordinary villain fold-vs-raise remains fixed per bucket/band. New app-generated
profiles learn responses from 25% of stack, so keep HERO off for joint solves.
Adaptive-seat gaps respect their fixed actions, and the gap of a seat with a
point lock its lock (`constrained_br`: what the lock costs it is no gap, or the
solve would never reach its target); fully fixed/frozen gaps remain bleed. Historical fully fixed results and old saves keep their original model.
See `docs/preflop_modeling_fix.md`; the Data sample is online, not live casino.
