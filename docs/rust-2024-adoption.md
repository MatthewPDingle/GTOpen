# Rust 2024 follow-ups: features that need design changes

Date: 2026-12-27. This page accompanies the edition-2024 migration (`edition = "2024"`, `resolver = "3"`, `rust-version = "1.98"` in both
crates; local toolchain 1.101.0, CI checks stable and 1.98.0, clippy pinned to 1.100.1). Mechanical candidates already in use: let-chains,
`is_some_and`/`is_none_or`, `div_ceil`, `is_multiple_of`, `array_windows`, `as_chunks`, and `LazyLock` for one-time statics. The tree has no
`split_at_checked`, `extract_if` or `next_multiple_of` callers, and `get_disjoint_mut` has one caller (`multiway/pairs.rs:162`). This page
lists features worth using here only with an API or design change. Paths are relative to `crates/solver/src` unless prefixed with `server/`;
solver examples and tests use `examples/...` and `tests/...`.

## 1. Windows-only migration leftovers

`sysmem.rs:41` has an `unsafe extern "system"` block inside `#[cfg(windows)] mod imp` (`:23-24`); no Linux build compiles it. New
`gpu/wddm.rs:135` also has `unsafe extern "system"` under `#[cfg(all(feature = "gpu", windows))] mod nvml`, and the two Windows-only test
files (`tests/postflop_memory_perf.rs:25,29`, `tests/postflop_full_memory_perf.rs:25,29`) declare `unsafe extern "system"` under
`#![cfg(all(feature = "gpu", target_os = "windows"))]`. Add a Windows `cargo check` job to `.github/workflows/check.yml` (all current jobs
are `ubuntu-latest`): `cargo check --workspace --all-targets --locked`, `cargo check -p solver --features gpu --all-targets --locked` and
`cargo check -p server --features gpu --all-targets --locked`, so `sysmem.rs`, `gpu/wddm.rs`, the test extern blocks and feature-gated
server code compile. `File::try_lock` is used at `server/src/hands.rs:407` (`claim_in`) and `gpu_turn.rs:174` (tests `:281,:301`); Windows
now compiles that lock path too, though not its runtime behavior.

Remaining `set_var`/`remove_var` sites: `preflop/leafnet_catalog.rs:451,519` (`#[cfg(test)]`), `examples/leafnet_preflop.rs:40`,
`examples/preflop_layouts.rs:140`, and `server/src/multiway_api.rs:1126,1133` (inside gpu-gated `first_pass_tests`), all wrapped in `unsafe`
with SAFETY comments. Readers: `LEAFNET_WORK` at `preflop/leafnet_catalog.rs:112`, `PREFLOP_LEAF_REFRESH` at `preflop/leaf_model.rs:118`,
`SOLVER_FIRST_PASS` at `first_pass.rs:94`. The catalog and multiway tests mutate process-wide state while other tests run in parallel, which
is unsound while another thread reads the environment. Better: pass work folder, refresh interval and first-pass override as parameters or
config. Effort: minutes for Windows check, few hours for env removal. Risk: medium until both verified.

## 2. async fn in traits, RPITIT, async closures, impl Trait aliases

No conversion target. All traits are synchronous: `Steps` (`preflop/gpu/large_game.rs:915`), `&mut self` returning `Result<(), String>`,
implemented by `OnDevice` (`:1042`) and test `Model` (`preflop/gpu/large_game/tests.rs:56`), plus small helper traits. `dyn` appears only in
callbacks and helpers: `dyn Fn` at `server/src/why.rs:381-383`, `hands.rs:1109`, `share.rs:797`, `multiway_api.rs:698` and `main.rs:5106`
onward; `Box<dyn Any + Send>` at `pipeline.rs:102`; `Box<dyn Error>` at `examples/research_sampled/research_bounded_output_v1.rs:12`. No
boxed futures or async trait objects. Server work is free `async fn` handlers over `tokio::task::spawn_blocking` (`why.rs:147`,
`report_queue.rs:255`, `multiway_api.rs:388`, `practice.rs:71`, `main.rs:1090`); solver work and cudarc are synchronous. Async closures
(1.85) and RPITIT (1.75) have nothing to attach to; `impl Trait` in type aliases is still unstable on 1.101. A future CPU/GPU trait should
stay synchronous with RPITIT, no `dyn Future`. Effort: none now. Risk: low.

## 3. gen blocks and coroutine-shaped traversals

`gen` blocks are still unstable on 1.101, so nothing can use them at MSRV 1.98. Recursion repeats one walk order for several consumers:
`report.rs:613 report_lines` and `:675 sweep`; `best_response.rs:443 br_into` and `:597 avg_into`;
`preflop/mod.rs:2970 traverse` and `:5342 visit` (`CountWalk`, from `estimate_tree` `:5277`);
`multiway/solver.rs:367 cfr` calling `:486 chance_node` (callback `:492`); `cfr.rs:741 cfr` and `:916 chance_node` with generic
`recurse: F`; `preflop/icm.rs:304 enumerate`. `warm.rs:204 pair_nodes` maps in one pass, and `reasons.rs:1141,1157` drives
`traverse_ends_against` in chunks.

A generator would remove `chance_node` callbacks and let one walk feed value, average and best-response consumers. The blocker is threading:
`preflop/mod.rs:1019 PAR_DEPTH` fans out with rayon at `:3048`, and the checkpoint traversal `:5792` fans out at `:5855,:5955`; a generator
cannot resume across workers. A rewrite must keep fan-out, accumulation order and bit-for-bit results. Effort: large. Risk: high. Revisit
after `gen` stabilizes with bit-for-bit fixtures.

## 4. const generics for NUM_CLASSES and seats, and as_chunks remainders

`NUM_CLASSES = 169` (`preflop/equity.rs:23`), `MAX_SEATS = 9` (`preflop/mod.rs:5325`) and `NP = 3` (`multiway/tree.rs:13`) are already
`const`; a const parameter adds a length proof, not speed. Precedent `rake_to_target_impl<const N: usize>` (`query.rs:99`, dispatched 2/3/4
at `:92-95`) unrolls a small loop. It does not extend to solver types: `PreflopSolver` keeps flat arenas with runtime `arena_len`
(`preflop/mod.rs:1047`, grown `:1581`), `PNode` keeps `Vec<PAction>` and byte offsets (`:643`), `MwSpot` keeps `[Vec<f32>; NP]`
(`multiway/game.rs:128`, `weights` `:134`), and saves, reports and HTTP payloads are `Vec<f32>` and JSON. `[f32; 169]` changes the save
format, GPU buffer lengths and many impl blocks. Seat count comes from `positions.len()`, so const needs separate heads-up and multiway
types.

`as_chunks` is already used at fixed-width decoders: `preflop/leaf_model.rs:971`, `preflop/leaf3.rs:206`, `preflop/leaf_icm.rs:175`,
`preflop/leafnet.rs:165,525`, `preflop/icm.rs:925-926`, `multiway/save.rs:122`, `preflop/equity.rs:249,564`, `datagen_mix.rs:958,960`,
`reasons.rs:1449`, `gpu/small.rs:452,590,610` and examples. The migration moved read-only `chunks_exact(NUM_CLASSES)` loops to
`as_chunks::<NUM_CLASSES>().0` at `preflop/convergence_policy_repair.rs:19,77` and `preflop/gpu.rs:5276`. Mutable
`chunks_exact_mut(NUM_CLASSES)` remain at `convergence_policy_repair.rs:82`, `preflop/gpu.rs:3889,4098,4538,4875,4990,5135` and three GPU
test files; variable-width `chunks_exact` remain in `multiway/solver.rs`, `clusters.rs`, `leafnet.rs` and tests. Converting needs proof the
tail is empty or handled: `chunks_exact` silently drops a tail and some GPU buffers are padded. `as_chunks::<0>()` panics (no current site).
Effort: large. Risk: high. Keep out of migration.

## 5. Vec::extract_if, get_disjoint_mut, split_at_checked

`extract_if` and `split_at_checked` are unused; `get_disjoint_mut` has one caller, `multiway/pairs.rs:162` (two card slots of a pair table).
`extract_if` pays only where removed items are needed. Current `retain`/`remove` sites are eviction or lookup: `server/src/main.rs:1390`
(history retain after GPU fallback), `:4873,:4922,:4924` (move, retain and trim `report_cache` under a mutex in `load_report_lines`),
`server/src/why.rs:326,332` (retire stale entries and drop oldest), `report_queue.rs:325` (cancel a waiting report). They drop or count
removed items; `extract_if` borrows the vector for its iterator, so callers would collect before releasing the guard or reusing the vector.
None becomes shorter or safer.

`get_disjoint_mut` cannot express the contiguous split at `preflop/gpu.rs:3647`, which does `split_at_mut(self.arena_len)` to fill two
adjacent halves. Seats are already separate borrows (`[Vec<f32>; NP]`); only the section 4 flattening creates more uses. `split_at_checked`
candidates: `rnr.rs:700`, `preflop/gpu.rs:3647`, `gpu/small.rs:395-396`; all split at lengths established just above or by the layout.
Converting pushes `Option`/`Result` through `mixed() -> Buf`, the GPU upload path and `unpack` for an impossible error. Effort: small.
Value: near zero.

## 6. OnceLock and LazyLock where initialization is fallible or conditional

After the migration, every plain infallible process-wide table uses `LazyLock`, including `server/src/multiway_api.rs:60` (`MW`),
`server/src/card.rs:24` (`CARD`), `server/src/rangelab.rs:39,1164`, `server/src/main.rs:2099`, `gpu/small.rs:605`, `gpu/wddm.rs:198`, the
preflop model/equity/removal/multiway/three_way/pair_control/evidence tables, and the test equity tables. Remaining `OnceLock` sites:

- 17 PTX static declarations (`OnceLock<Result<Ptx, String>>`, 16 files; arrays at `gpu/narrow_offsets.rs:69`, `gpu/cohort_reuse.rs:215`,
  `gpu/exact_reuse.rs:119`; scalar examples `gpu/mod.rs:2924`, `gpu/continuation_storage.rs:278`, `gpu/continuation.rs:105`,
  `preflop/gpu.rs:1698`, `multiway/gpu.rs:1526,1528`). Closures capture device compute capability and cache `Err` on purpose so repeated
  callers see the same NVRTC failure instead of recompiling. A plain `LazyLock<Ptx>` would unwrap and panic on failure;
  `LazyLock<Result<Ptx, String>>` preserves the cached error but gains little over `OnceLock`, so they stay.
- `preflop/mod.rs:1109` `balanced_cache` is a per-solver `OnceLock<Arc<BalancedTables>>`, filled at `:1144` by a closure borrowing `self`;
  `reasons.rs:364` `policy` is a per-plan `OnceLock<ReplyPolicy>`, filled at `:1120` from `self` and the plan. Neither is process-wide, and
  `LazyLock::new` cannot borrow without eager computation.
- `report.rs:623` is a per-call `Vec<OnceLock<BoardCats>>` keyed by board slot, not a static. `server/src/rangelab.rs:1164` is a
  `LazyLock<Mutex<CachedLibrary>>` that reloads on stamp change (the lazy lock only creates the mutex). `gpu/mod.rs:3092` `MEM_CTX` is a
  `Mutex<Option<Arc<CudaContext>>>` around a caught panic, and `vram_info_mb()` (`:3088`) reads live free memory via WDDM; neither is a
  one-time `LazyLock`.

`OnceLock::wait` (1.86) and `LazyLock::get` (1.94) are within MSRV 1.98. `get_or_init` already blocks other callers during init, so `wait`
would not change `preflop_equity()` (`server/src/main.rs:2099`) or `ThreeWayTable::shared()` (`preflop/three_way.rs:143`); it only helps if
init moves to a producer thread. `LazyLock::get` fits a status probe that must not force a build; none exists today. No `wait` call is
recommended. Effort: small for optional static changes. Risk: low.

## 7. #[expect] in place of #[allow]

The tree has 87 `#[allow]` attributes across 48 files and no `#[expect]`. By lint occurrence: 48 standalone `clippy::too_many_arguments`
plus one paired with `clippy::needless_range_loop` at `preflop/gpu/leafnet.rs:480` (49 occurrences), 27 `dead_code`, 5
`clippy::mut_from_ref`, 2 `clippy::type_complexity`, and one each `unused_variables`, `unused_mut`, `unreachable_code`,
`clippy::new_without_default` (`gpu/mod.rs:2962`). By location: 45 in `src/` over 25 files, 31 in `examples/` over 18 files, 11 in
`server/src/` over 5 files, none in `tests/`.

`#[expect]` checks only compiled items, but warns when the lint stops firing in a configuration that builds the item, which makes conversion
worthwhile. Feature and target gating matters:

- GPU module sites (`gpu/mod.rs:297,2962`, `gpu/arena.rs:47`, `gpu/small.rs:431,523,546`, `gpu/wddm.rs:117,127`, `preflop/gpu.rs:3699`,
  `preflop/gpu/leafnet.rs:480`, `preflop/gpu/leaf_icm.rs:105`, `server/src/main.rs:1823`, `server/src/multiway_api.rs:1120`) compile only
  with `--features gpu`, and clippy CI does not pass the feature. Verify with all features on Windows first.
- `datagen_cli.rs:243` (`unused_variables`) and `datagen3_cli.rs:383` (`unused_mut`) are conditional on `cfg(feature = "gpu")`: each lint
  fires only when the feature is off. Keep as `allow` (or `cfg_attr`) so neither configuration warns.
- Of the 18 example files with suppressions, 17 are auto-discovered and build under default features; `continuation_terminal_ranges.rs:41`
  is among the 55 examples with `required-features = ["preflop-research"]`, so it only builds with that feature. The 18 `dead_code` example
  suppressions and `examples/leafnet_icm_check.rs:66` (`unreachable_code`) can convert after checking both configurations.
- `server/src/hands.rs:397` guards the lock-holding `File` in a tuple field; a named `_file` field removes the need.
  `server/src/main.rs:6687-6701` suppresses `dead_code` on four deserialized `SaveHeaderPeek` fields and can move to `expect` or stay. Keep
  deliberate `too_many_arguments` suppressions mostly as `allow`. Effort: small. Risk: low.

## 8. Features the declared MSRV cannot use

MSRV is 1.98 in both crates while the local toolchain is 1.101.0 and clippy is pinned to 1.100.1, so 1.99/1.100 features compile locally and
fail the 1.98.0 CI job. 1.99: `Vec::into_parts`, `VecDeque::retain_back`, `String::from_utf8_lossy_owned`,
`fs::set_times`/`set_times_nofollow`, C-variadic function definitions. 1.100: `Vec::from_fn`, `Box::map`/`Arc::map`/`Rc::map`, `Box::take`,
`bool::toggle`, `str::trim_prefix`/`trim_suffix`, `mem::DropGuard`, `UnsafeCell::replace`, the never type `!` (a semantic change, including
`Infallible = !`), and custom allocators. No urgent local target: `datagen3.rs:197-199` already uses `std::array::from_fn`, and
`server/src/version.rs:62` uses `strip_prefix`, not `trim_prefix`. `Vec::from_fn` would shorten a few index-driven `map().collect()` sites
and none is hot. None justifies moving the MSRV. Still unstable on 1.101: `gen` blocks, `impl Trait` in type aliases and associated types,
BTree cursors, `HashMap::raw_entry`, `portable_simd`, `hint::likely`/`unlikely`. `File::try_lock` (1.89) is already used in
`server/src/hands.rs:407` and `gpu_turn.rs:174,281,301`.

## Suggested order

1. Add the Windows `cargo check` job with the gpu feature and tests to the release and CI routine, and confirm `sysmem.rs`, `gpu/wddm.rs`,
  the Windows test extern blocks and `gpu_turn.rs` compile. No item currently breaks a supported Linux build, but Windows is unverified.
2. Run `cargo clippy --workspace --all-targets --locked -- -D warnings` on Linux and Windows, also with `--features gpu` where the feature
  exists, then convert the safe `dead_code` example, `SaveHeaderPeek` and `new_without_default` suppressions to `#[expect]`, plus `RunLock`
  with a named field. Leave the feature-conditional `unused_variables` and `unused_mut` sites alone.
3. Take optional small items only alongside a real change: parameterize the leaf-net and first-pass environment overrides; `LazyLock::get`
  for a non-forcing GPU probe if one is added; `split_at_checked` only if tail handling is wanted. Const generics, coroutine walks and the
  Vec/slice API swaps wait for a redesign or a stable feature; a MSRV bump is not warranted for 1.99 or 1.100 APIs.
