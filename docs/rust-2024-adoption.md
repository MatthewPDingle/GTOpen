# Rust 2024 follow-ups: features that need design changes

Date: 2026-12-23. This page accompanies the edition-2024 migration (`edition = "2024"`, `resolver = "3"`, `rust-version = "1.98"` in both crates; the
local toolchain is 1.100.1, CI checks stable and 1.98.0, and clippy is pinned to 1.100.1). The mechanical candidates are already in use where they
were harmless: let-chains, `is_some_and`/`is_none_or`, `div_ceil`, `as_chunks` at fixed-width decoders, and one `LazyLock`
(`server/src/multiway_api.rs:57`). The tree has no `split_at_checked`, `get_disjoint_mut`, `extract_if`, `array_windows` or `next_multiple_of`
callers. This page lists features worth using here only with an API or design change. Paths are relative to `crates/solver/src` unless prefixed with
`server/`; solver examples and tests use `examples/...` and `tests/...`.

## 1. Windows-only migration leftovers

`crates/solver/src/sysmem.rs:41` has the tree's only `extern` block, now `unsafe extern "system"` inside `#[cfg(windows)] mod imp` (`:23`); no Linux
build compiles it. Two Windows-only test files (`tests/postflop_memory_perf.rs:25,29` and `tests/postflop_full_memory_perf.rs:25,29`) also declare
`unsafe extern "system"` under `#![cfg(all(feature = "gpu", target_os = "windows"))]`. Add a Windows `cargo check` to `.github/workflows/check.yml`;
its jobs are `ubuntu-latest` only. It should run `cargo check --workspace --all-targets --locked` and
`cargo check -p solver --features gpu --all-targets --locked` on Windows so `sysmem.rs`, the test extern blocks and the feature-gated server code
compile. `server/src/hands.rs:312` (`claim_in`) and the new turn lock in `gpu_turn.rs:113,220` use `File::try_lock`, so Windows now compiles that lock
path too, though not its runtime behavior.

The remaining `set_var`/`remove_var` sites are `preflop/leafnet_catalog.rs:451,519` (inside `#[cfg(test)]`), `examples/leafnet_preflop.rs:40`, and
`examples/preflop_layouts.rs:140`, wrapped in `unsafe` with SAFETY comments. Both examples set the variable before starting threads; the catalog test
still mutates process-wide state in a test binary that runs other tests in parallel, and the calls are unsound while another thread reads the
environment. Better: pass the work folder (`LEAFNET_WORK`, read at `preflop/leafnet_catalog.rs:112`) and refresh interval (`PREFLOP_LEAF_REFRESH`,
read at `preflop/leaf_model.rs:107`) as parameters or a small config. Effort: minutes for the Windows check, a few hours for env removal. Risk: medium
until both are verified.

## 2. async fn in traits, RPITIT, async closures, impl Trait aliases

No conversion target. The only trait is `Steps` (`preflop/gpu/large_game.rs:913`), synchronous, `&mut self`, returning `Result<(), String>`,
implemented by `OnDevice` (`:1040`) and the test `Model` (`preflop/gpu/large_game/tests.rs:55,151`). `dyn` appears only in callbacks and helpers:
`dyn Fn` in `server/src/why.rs:350-352`, `server/src/hands.rs:968`, `server/src/share.rs:797` and `server/src/main.rs:4917` onward;
`Box<dyn Any + Send>` at `server/src/pipeline.rs:102`; and `Box<dyn Error>` in `examples/research_sampled/research_bounded_output_v1.rs:12`. There are
no boxed futures or async trait objects. Server work is free `async fn` handlers over `tokio::task::spawn_blocking` (for example
`server/src/why.rs:159`, `server/src/report_queue.rs:261`, `server/src/multiway_api.rs:360`, `server/src/practice.rs:77,344`,
`server/src/main.rs:1081`); solver work and cudarc are synchronous. Async closures (1.85) and RPITIT (1.75) have nothing to attach to; `impl Trait` in
type aliases is still unstable on 1.100. If a CPU/GPU backend trait is added later, keep it synchronous with RPITIT; do not introduce `dyn Future`.
Effort: none now. Risk: low.

## 3. gen blocks and coroutine-shaped traversals

`gen` blocks are still unstable on 1.100, so nothing can use them at MSRV 1.98. The tree still has recursion repeating one walk order for several
consumers: `report.rs:613 report_lines` and `:675 sweep`; `best_response.rs:366 br_into` and `:520 avg_into`; `preflop/mod.rs:2725 traverse` and
`:4851 CountWalk` (`:4864 visit`, from `estimate_tree` at `:4801`); `multiway/solver.rs:338 cfr` calling `:423 chance_node`, whose shared callback is
at `:430`; `cfr.rs:866 chance_node` with its generic `recurse: F`; and `preflop/icm.rs:190 enumerate`. Newer files add no new walk shape:
`warm.rs:203 pair_nodes` maps nodes in one pass, and `reasons.rs:905` drives the shared traversals in chunks.

A generator would remove the `chance_node` callbacks and let one walk feed value, average and best-response consumers. The blocker is threading:
`preflop/mod.rs:963 PAR_DEPTH` fans out with rayon below that depth (used at `:2741`, `:2798`, and in the checkpoint traversal at `:5330`, `:5376`),
and a generator cannot resume across workers. A rewrite must keep fan-out, accumulation order and the last bits of solver results. Effort: large.
Risk: high. Revisit after `gen` stabilizes, with bit-for-bit fixtures.

## 4. const generics for NUM_CLASSES and seats, and as_chunks remainders

`NUM_CLASSES = 169` (`preflop/equity.rs:23`), `MAX_SEATS = 9` (`preflop/mod.rs:4851`) and `NP = 3` (`multiway/tree.rs:13`) are already `const`, so a
const parameter adds a length proof, not speed. The precedent `rake_to_target_impl<const N: usize>` (`query.rs:99`, dispatched on 2/3/4 at `:92-95`)
unrolls a small loop. It does not extend to solver types: `PreflopSolver` keeps flat arenas with a runtime `arena_len` (`preflop/mod.rs:991`, grown at
`:1517`), `PNode` keeps `Vec<PAction>` and byte offsets (`preflop/mod.rs:585-596`), `MwSpot` uses `[Vec<f32>; NP]` (`multiway/game.rs:59,65`), and
saves, reports and HTTP payloads are `Vec<f32>` and JSON. `[f32; 169]` in these types changes the save format, every GPU buffer length and many impl
blocks. Seat count comes from `positions.len()`, so making it const requires separate heads-up and multiway types.

`as_chunks` is already used where record width is fixed: `preflop/leaf_model.rs:888`, `preflop/leaf3.rs:206`, `preflop/leafnet.rs:165,526`,
`preflop/icm.rs:730`, `multiway/save.rs:122`, `preflop/equity.rs:388` (`as_chunks_mut`), `:515` and `datagen_mix.rs:958,960`. Remaining
`chunks_exact(NUM_CLASSES)` loops are now only `preflop/gpu.rs:5209` and `preflop/convergence_policy_repair.rs:18,71,72`; they can move to
`as_chunks`/`as_chunks_mut` only after each caller proves the trailing remainder is empty or handles the tail. `chunks_exact` silently drops a tail
today, and some GPU buffers are padded, so this is a per-buffer audit; `as_chunks::<0>()` panics (no current site instantiates it). Effort: large.
Risk: high. Keep it out of the migration.

## 5. Vec::extract_if, get_disjoint_mut, split_at_checked

None of the three is used yet and none has a rename-shaped site. `extract_if` pays only where removed items are needed. Current `retain`/`remove`
sites are eviction or lookup: `server/src/main.rs:1361` (history retain after a GPU fallback), `:4730-4731` (retain and remove from `report_cache`
under a mutex), `server/src/why.rs:296,302` (retire stale cache entries and drop the oldest), and `server/src/report_queue.rs:325` (cancel a waiting
report). They drop or count removed items, and `extract_if` borrows the vector for its iterator, so callers would collect before releasing the guard
or using the vector again. None becomes shorter or safer.

`get_disjoint_mut` cannot express the one split here: `preflop/gpu.rs:3586` does `split_at_mut(self.arena_len)` to fill two contiguous halves, while
`get_disjoint_mut` takes indices and returns an array of references. Seats are already separate borrows (`[Vec<f32>; NP]`); only flattening that
storage, the section 4 redesign, would create a use. `split_at_checked` has two candidate sites, `rnr.rs:694` and `preflop/gpu.rs:3586`, both
splitting at a length established immediately above; converting pushes `Option`/`Result` through `mixed() -> Buf` and the GPU upload path for an error
that cannot occur. Effort: small. Value: near zero.

## 6. OnceLock and LazyLock where initialization is fallible or conditional

`LazyLock` is used once in production, `server/src/multiway_api.rs:57` (`MW`). Simple one-time test statics still use `OnceLock`
(`tests/preflop.rs:109`, `tests/contextual_preflop.rs:13`, `server/src/preflop_trust_tests.rs:49`, and many peers); `LazyLock` would suit those whose
initializer is infallible and depends on nothing runtime. It is not equivalent where initialization depends on runtime state, is fallible, or is
refreshed:

- The 16 PTX static declarations are `OnceLock<Result<Ptx, String>>`, including arrays at `preflop/gpu/narrow_offsets.rs:69`,
  `preflop/gpu/cohort_reuse.rs:215` and `preflop/gpu/exact_reuse.rs:111`; the newer `gpu/continuation_storage.rs:278` and `multiway/gpu.rs:1131`
  follow the same shape. Their closures capture the device compute capability (`gpu/mod.rs:2575`, `preflop/gpu.rs:1690`, `gpu/continuation.rs:105`)
  and cache `Err` on purpose so repeated callers see the same NVRTC failure instead of recompiling. A `LazyLock<Ptx>` cannot capture the runtime arch
  and would panic or poison on failure.
- `preflop/mod.rs:1047` `balanced_cache` is per-solver `OnceLock<Arc<BalancedTables>>`, filled at `:1082` by a closure borrowing `self`;
  `reasons.rs:324` `policy` is per-plan `OnceLock<ReplyPolicy>`, filled at `:919` from `self` and the plan. Neither is process-wide one-time state.
- `gpu/mod.rs:2739` `MEM_CTX` caches `Option<Arc<CudaContext>>` around a caught panic (`CudaContext::new(0)` may panic with no driver, `:2744`);
  `report.rs:623` is a per-call `Vec<OnceLock<BoardCats>>` keyed by board slot, and `server/src/rangelab.rs:1164` reloads its cache when the file
  stamp changes. None is a one-time `LazyLock`.
- `preflop/contextual.rs:153,214`, `preflop/leaf_total.rs:335`, `preflop/removal.rs:109,125`, `preflop/multiway.rs:71`,
  `preflop/gpu/pair_control.rs:539`, `server/src/main.rs:2006` and `preflop/three_way.rs:143` are process-wide tables that could become `LazyLock` if
  their bodies are shown infallible; `three_way.rs:143` reads `PREFLOP_EQ3_SAMPLES` and loads a cache, so it is runtime-dependent;
  `preflop/evidence.rs:525` intentionally caches `Option` after parsing static JSON.

`OnceLock::wait` (1.86) and `LazyLock::get` (1.94) are within MSRV 1.98. `get_or_init` already blocks other callers while the first thread
initializes, so `OnceLock::wait` would not change `preflop_equity()` (`server/src/main.rs:2005`) or `ThreeWayTable::shared()`
(`preflop/three_way.rs:142`); it only helps if initialization moves to a separate producer thread. `LazyLock::get` fits a status probe that must not
force a build. Current `vram_info_mb()` (`gpu/mod.rs:2738`) uses `OnceLock`, whose `get()` is already non-forcing if that stays; if `MEM_CTX` becomes
a `LazyLock`, use `get` there. Effort: small for mechanical statics. Risk: low. No `wait` call is recommended today.

## 7. #[expect] in place of #[allow]

The tree has 76 `#[allow]` attributes across 43 files and no `#[expect]`. By lint occurrence: 42 `clippy::too_many_arguments` (41 alone plus one
paired with `clippy::needless_range_loop` at `preflop/gpu/leafnet.rs:451`), 24 `dead_code`, 3 `clippy::type_complexity`, 3 `clippy::mut_from_ref`, and
one each of `unused_variables`, `unused_mut`, `unreachable_code` and `clippy::new_without_default` (`gpu/mod.rs:2613`). By location: 45 in `src/`
(including GPU-gated code), 30 in `examples/`, and 1 in `tests/reasons.rs:883`.

`#[expect]` checks only compiled items, but it warns when the lint stops firing in a configuration that builds the item, which is what makes
conversion worth doing. Feature and target gating matters:

- GPU module sites (`gpu/mod.rs:247,2613`, `gpu/arena.rs:47`, `preflop/gpu.rs:3638`, `preflop/gpu/leafnet.rs:451`, `server/src/main.rs:1744`) only
  compile with `--features gpu`, and clippy in CI does not pass the feature. Verify with all features on Windows before converting them.
- `datagen_cli.rs:242` (`unused_variables`) and `datagen3_cli.rs:383` (`unused_mut`) are conditional on `cfg(feature = "gpu")`: each lint fires only
  when the feature is off. Keep them as `allow` (or use `cfg_attr`) so neither configuration warns.
- The example sites are auto-discovered: they are not among the 55 examples with `required-features` in `crates/solver/Cargo.toml`, so
  `cargo check --all-targets` compiles them under default features. The 18 `dead_code` example suppressions and `examples/leafnet_icm_check.rs:52`
  (`unreachable_code`) can convert after that check.
- `server/src/hands.rs:302` guards the lock-holding `File`; a named `_file` field would remove the need. `server/src/main.rs:6433-6447` suppresses
  `dead_code` on four deserialized `SaveHeaderPeek` fields and can move to `expect` or stay as written. Keep the deliberate `too_many_arguments`
  suppressions mostly as `allow`. Effort: small. Risk: low.

## 8. Features the declared MSRV cannot use

MSRV is 1.98 in both crates while the toolchain is 1.100.1, so 1.99/1.100 features compile locally and fail the 1.98.0 CI job. 1.99:
`Vec::into_parts`, `VecDeque::retain_back`, `String::from_utf8_lossy_owned`, `fs::set_times`/`set_times_nofollow`, C-variadic function definitions.
1.100: `Vec::from_fn`, `Box::map`/`Arc::map`/`Rc::map`, `Box::take`, `bool::toggle`, `str::trim_prefix`/`trim_suffix`, `mem::DropGuard`,
`UnsafeCell::replace`, the never type `!` (a semantic change, including `Infallible = !`), and custom allocators. There is no urgent local target:
`datagen3.rs:197-199` already uses `std::array::from_fn`, and `server/src/version.rs:62` uses `strip_prefix`, not `trim_prefix`. `Vec::from_fn` would
shorten a few index-driven `map().collect()` sites and none is hot. None justifies moving the MSRV. Still unstable on 1.100: `gen` blocks,
`impl Trait` in type aliases and associated types, BTree cursors, `HashMap::raw_entry`, `portable_simd`, and `hint::likely`/`unlikely`.
`File::try_lock` (1.89) is already used in `server/src/hands.rs:312` and `gpu_turn.rs:113`.

## Suggested order

1. Add the Windows `cargo check` job with the gpu feature and tests to the release and CI routine, and confirm `sysmem.rs`, the Windows test extern
   blocks and `gpu_turn.rs` compile. No item currently breaks a supported Linux build, but Windows is unverified.
2. Run `cargo clippy --workspace --all-targets --locked -- -D warnings` on Linux and Windows, also with `--features gpu` where the feature exists,
   then convert the safe `dead_code` example, `SaveHeaderPeek` and `new_without_default` suppressions to `#[expect]`. Leave the feature-conditional
   `unused_variables` and `unused_mut` sites alone.
3. Take optional small items only alongside a real change: `LazyLock` for pure one-time tables, `LazyLock::get` for a non-forcing GPU probe if one is
   added, and parameterizing the leaf-net environment overrides. Const generics, coroutine walks and the Vec/slice API swaps wait for a redesign or a
   stable feature; a MSRV bump is not warranted for 1.99 or 1.100 APIs.
