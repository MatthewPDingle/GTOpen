//! Minimal CLI: solve a spot from a JSON config file and print progress.
//!
//! Usage: solve-cli <config.json> [max_iterations] [target_exploit_pct] [--save PATH]
//!        solve-cli resume <save.gto> [iteration_delta] [target_exploit_pct] [--save PATH]
//!        solve-cli upi [--compressed|--f32]
//!        solve-cli hip-check   whether solving works on this AMD card (docs/amd-cards.md)
//!
//! `upi` takes commands from stdin and answers on stdout, for scripts: see
//! docs/upi.md. In `gpu` and `rocm` builds it uses the graphics card
//! automatically when the spot is large enough and fits (`SOLVER_GPU=0` forces
//! CPU, `SOLVER_GPU=1` tries the card even on small spots).
//!
//! `--save` writes a GTOpen save after the run (magic `GTOSOLVE2`, or
//! `GTOSOLVE3` for an ICM tree and `GTOSOLVE4` for one with a side game,
//! which older binaries refuse rather than continue as a chip-EV game,
//! `GTOSOLVE6` for one with the seven-deuce prize, and `GTOSOLVE5` for a
//! resumed solve with "trust the read" below 100%). The app writes smaller
//! files (docs/technical_reference.md, "Small saves");
//! `resume` continues both kinds. On resume the
//! iteration positional is a DELTA added to the save's iteration count
//! (default 300, zero rejected). The save header carries the algorithm and the
//! isomorphism switch, which a resume adopts; SOLVER_ALGO/SOLVER_ISO override
//! them only when set explicitly. `--` ends option parsing, for paths that
//! start with `--`.
//!
//! Env vars:
//!   SOLVER_STORAGE=f32|i16   arena storage (default i16 compressed)
//!   SOLVER_ALGO=dcfr|cfr+|pcfr+   algorithm (default dcfr; on resume: the save's)
//!   SOLVER_ISO=0             disable suit isomorphism (on resume: the save's)
//!   SOLVER_THREADS=N         rayon thread count (default: rayon's own)
//!   (storage/threads apply to every mode; algo/iso apply to a fresh solve and
//!    batch/realization/datagen)
//!   SOLVER_GPU=1             solve on the GPU (requires a build with
//!                            `--features gpu` for NVIDIA or `--features rocm`
//!                            for AMD cards; forces f32 storage)
//!   GTOPEN_GPU_TURN=0        let GPU solves of several solve-cli processes overlap
//!                            (default: they take turns on a card, see gpu_turn.rs)
//!   (batch and realization wait while OTHER programs hold the card memory a
//!    spot needs; SOLVER_GPU=0 solves on the CPU instead)
//!   SOLVER_GPU_MAX_CARDS_PER_GROUP=k|auto  opt-in turn-grouped GPU layout for
//!                            trees whose resident layout does not fit: sweep
//!                            the subtrees below the first chance layer in
//!                            groups of at most k cards, or `auto`: the
//!                            upstream resident layout when it fits the
//!                            budget, else the resident layout with terminal
//!                            cfvs in the scratch, else the fewest groups
//!                            that fit. Unset: the resident layout, unchanged.
//!   SOLVER_GPU_BUDGET_MB=N   VRAM budget in MB for every GPU layout (default:
//!                            free VRAM - 1024 MB, capped at 88% of the card; a
//!                            single spot in the resident layout may use the
//!                            whole card).
//!   SOLVER_GPU_HOST_PAGING=auto|all  opt-in solve for trees whose arenas do
//!                            not fit the card even one first-layer card at
//!                            a time: the host keeps no arenas of its own
//!                            (only the final average strategy, compact), and
//!                            the arenas of the turn groups that do not fit
//!                            the budget live in page-locked host memory,
//!                            copied in and out around their sweeps (same
//!                            arithmetic, bit for bit). `auto`: page only
//!                            the groups that do not fit (by default when
//!                            not even single-card groups fit; with
//!                            SOLVER_GPU_MAX_CARDS_PER_GROUP=k when groups of
//!                            k cards do not); `all`: page every turn group
//!                            (to measure the transfer cost). The two
//!                            variables above still apply. Only a fresh
//!                            single-spot solve with SOLVER_GPU=1: resume,
//!                            --save and the batch, realization and datagen
//!                            modes need host arenas and refuse it.
//!   SOLVER_GPU_HOST_BUDGET_MB=N  page-locked host memory host paging may
//!                            allocate, in MB (default: 80% of the available
//!                            RAM when the solve starts; no limit where it
//!                            cannot be read). Checked before allocating;
//!                            a solve that needs more is refused with the
//!                            MB it needs. The strategy-sum half stays
//!                            pinned until the solver exits.
//!                            An invalid or out-of-range value of any of
//!                            these variables, or a refused combination, is
//!                            an error (exit 2).

use std::{
    sync::{atomic::AtomicBool, Arc},
    time::Duration,
};

use solver::{
    upi::{UpiOptions, UpiSession},
    Algorithm, RunOptions, Solver, Spot, SpotConfig, Storage,
};

#[path = "../datagen_cli.rs"]
mod datagen_cli;

/// Settings every mode honors, parsed once before subcommand dispatch.
struct EnvOpts {
    storage: Storage,
    algo: Algorithm,
    /// Whether SOLVER_ALGO was present, not just equal to the default: a
    /// resumed save keeps its recorded algorithm unless the user opts in.
    algo_explicit: bool,
    iso: bool,
    iso_explicit: bool,
}

impl EnvOpts {
    fn from_env() -> Self {
        if let Ok(t) = std::env::var("SOLVER_THREADS") {
            match t.parse::<usize>() {
                Ok(n) if n > 0 => {
                    rayon::ThreadPoolBuilder::new().num_threads(n).build_global().ok();
                }
                _ => eprintln!(
                    "warning: SOLVER_THREADS={t:?} is not a positive integer — using rayon's default"
                ),
            }
        }
        let storage = match std::env::var("SOLVER_STORAGE").as_deref() {
            Ok("f32") => Storage::F32,
            Ok("i16") | Err(_) => Storage::Compressed,
            Ok(other) => {
                eprintln!("warning: SOLVER_STORAGE={other:?} unknown (f32|i16) — using i16");
                Storage::Compressed
            }
        };
        let (algo, algo_explicit) = match std::env::var("SOLVER_ALGO") {
            Ok(s) => (
                Algorithm::parse(&s).unwrap_or_else(|e| {
                    eprintln!("bad SOLVER_ALGO: {e}");
                    std::process::exit(1)
                }),
                true,
            ),
            Err(_) => (Algorithm::Dcfr, false),
        };
        let (iso, iso_explicit) = match std::env::var("SOLVER_ISO") {
            Ok(v) => (v != "0", true),
            Err(_) => (true, false),
        };
        EnvOpts {
            storage,
            algo,
            algo_explicit,
            iso,
            iso_explicit,
        }
    }

    /// The GPU engine needs full-precision arenas; otherwise the env choice.
    fn storage_for(&self, use_gpu: bool) -> Storage {
        if use_gpu {
            Storage::F32
        } else {
            self.storage
        }
    }
}

#[cfg(target_os = "linux")]
fn peak_rss_mb() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    parse_peak_rss_mb(&status)
}

#[cfg(any(target_os = "linux", test))]
fn parse_peak_rss_mb(status: &str) -> Option<f64> {
    let kb = status
        .lines()
        .find(|line| line.starts_with("VmHWM:"))?
        .split_whitespace()
        .nth(1)?
        .parse::<u64>()
        .ok()?;
    Some(kb as f64 / 1024.0)
}

#[cfg(target_os = "macos")]
fn peak_rss_mb() -> Option<f64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: usage points to writable, correctly aligned storage. getrusage
    // initializes it on success; we do not read it when the call fails.
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: the successful getrusage call initialized usage.
    let usage = unsafe { usage.assume_init() };
    macos_peak_rss_mb(usage.ru_maxrss)
}

#[cfg(any(target_os = "macos", test))]
fn macos_peak_rss_mb(bytes: i64) -> Option<f64> {
    // Darwin reports ru_maxrss in bytes, unlike Linux's KiB. Keep the CLI's
    // existing binary-megabyte conversion and MB label.
    u64::try_from(bytes)
        .ok()
        .map(|bytes| bytes as f64 / (1024.0 * 1024.0))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn peak_rss_mb() -> Option<f64> {
    None
}

fn format_peak_rss(mb: Option<f64>) -> String {
    match mb {
        Some(mb) => format!("peak_rss {mb:.0} MB"),
        None => "peak_rss unavailable".to_string(),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        usage();
        std::process::exit(1);
    }
    // The env-var settings are CLI-wide: read them before dispatching, so
    // batch, realization and flops modes honor them too.
    let env = EnvOpts::from_env();
    let host_paging = match std::env::var("SOLVER_GPU_HOST_PAGING") {
        Ok(v) => Some(parse_host_paging(&v).unwrap_or_else(|err| {
            eprintln!("error: {err}");
            std::process::exit(2);
        })),
        Err(_) => None,
    };
    if host_paging.is_some() && matches!(args[1].as_str(), "datagen" | "realization" | "batch") {
        eprintln!(
            "error: SOLVER_GPU_HOST_PAGING applies to a fresh single-spot solve, not {} (it needs host arenas)",
            args[1]
        );
        std::process::exit(2);
    }
    if args[1] == "flops" {
        run_flops(&args[2..]);
        return;
    }
    if args[1] == "hip-check" {
        std::process::exit(if hip_check() { 0 } else { 1 });
    }
    if args[1] == "datagen" {
        datagen_cli::run(&args[2..], &env);
        return;
    }
    if args[1] == "realization" {
        run_realization(&args[2..], &env);
        return;
    }
    if args[1] == "batch" {
        run_batch(&args[2..], &env);
        return;
    }
    if args[1] == "upi" {
        run_upi(&args[2..], &env);
        return;
    }

    let opts = match parse(&args[1..]) {
        Ok(o) => o,
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(1);
        }
    };

    let use_gpu = std::env::var("SOLVER_GPU")
        .map(|v| v == "1")
        .unwrap_or(false);
    if host_paging.is_some() {
        if let Some(err) = host_paging_refusal(&opts, use_gpu) {
            eprintln!("error: {err}");
            std::process::exit(2);
        }
    }
    let storage = env.storage_for(use_gpu);

    // A save rebuilds its spot from the header config; a JSON config builds
    // one. A fresh solve applies the env switches; resume keeps whatever the
    // save recorded unless the env was set explicitly (see `resume_settings`).
    let mut solver = match &opts.mode {
        Mode::Config(path) => {
            let config = load_spot_config(path);
            let t0 = std::time::Instant::now();
            let spot = Spot::new(config).unwrap_or_else(|err| {
                eprintln!("failed to build spot: {err}");
                std::process::exit(1);
            });
            let mut solver = if host_paging.is_some() {
                // the device holds the arenas; the host gets the strategy at the end
                Solver::without_arenas(Arc::new(spot))
            } else {
                Solver::with_storage(Arc::new(spot), storage)
            };
            solver.algo = env.algo;
            solver.use_isomorphism = env.iso;
            print_stats("tree built", t0.elapsed().as_secs_f64(), &solver, storage);
            solver
        }
        Mode::Resume(path) => {
            let t0 = std::time::Instant::now();
            let mut solver = match Solver::load_with_storage(path, storage) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("cannot load {path}: {err}");
                    std::process::exit(1);
                }
            };
            resume_settings(&mut solver, &env);
            if solver.algo == Algorithm::PcfrPlus && solver.iteration > 0 && !solver.has_preds() {
                eprintln!(
                    "warning: PCFR+ prediction state is not stored in saves; this is a warm start and may differ from an uninterrupted run, including after the first resumed iteration"
                );
            }
            print_stats(
                &format!("loaded {path}"),
                t0.elapsed().as_secs_f64(),
                &solver,
                storage,
            );
            if let Some(r) = solver.rnr_active() {
                println!(
                    "resume: trust the read at {:.0}%, as the save has it",
                    r.trust * 100.0
                );
            }
            resume_locks(&mut solver);
            solver
        }
    };

    // `resume`'s positional is a delta: `Solver::run` stops at an ABSOLUTE
    // iteration, so a base save at 300 with the default 300 would otherwise
    // run zero iterations and report the NaN fallback.
    let stop_iteration = match &opts.mode {
        Mode::Config(_) => opts.iterations,
        Mode::Resume(_) => {
            let saved = solver.iteration;
            let Some(stop) = saved.checked_add(opts.iterations) else {
                eprintln!(
                    "resume: saved iteration {saved} + {} overflows u32",
                    opts.iterations
                );
                std::process::exit(1);
            };
            println!(
                "resume: saved iteration {saved}, running up to {} more (stop iteration {stop}, or earlier on target {}% pot)",
                opts.iterations, opts.target_exploit_pct,
            );
            stop
        }
    };

    let run_opts = RunOptions {
        max_iterations: stop_iteration,
        target_exploit_pct: opts.target_exploit_pct,
        check_every: 10,
    };

    if use_gpu {
        run_gpu(&mut solver, &run_opts, host_paging);
    } else {
        let stop = AtomicBool::new(false);
        let final_progress = solver.run(&run_opts, &stop, |p| {
            println!(
                "iter {:5}  exploitability {:8.4} chips ({:.3}% pot)  [{:.1}s]",
                p.iteration, p.exploit_chips, p.exploit_pct_pot, p.elapsed_secs
            );
        });
        println!(
            "done: iter {} exploitability {:.3}% pot in {:.1}s  {}",
            final_progress.iteration,
            final_progress.exploit_pct_pot,
            final_progress.elapsed_secs,
            format_peak_rss(peak_rss_mb()),
        );
    }

    if let Some(save_path) = &opts.save {
        match solver.save(save_path) {
            Ok(()) => println!(
                "saved {save_path}: iter {}, {:.1} MB on disk",
                solver.iteration,
                std::fs::metadata(save_path)
                    .map(|m| m.len() as f64 / 1e6)
                    .unwrap_or(f64::NAN),
            ),
            Err(err) => {
                eprintln!("save failed: {err}");
                std::process::exit(1);
            }
        }
    }
}

const USAGE: &str = "\
usage: solve-cli <config.json> [max_iterations] [target_exploit_pct] [--save PATH]
       solve-cli resume <save.gto> [iteration_delta] [target_exploit_pct] [--save PATH]
       solve-cli batch <config.json> <boards-file|b1,b2,..> [max_iterations] [target]
       solve-cli realization <config.json> <boards-file|b1,b2,..> [max_iterations] [target] [out.jsonl]
       solve-cli datagen <run|job|inputs|verify|mixes|block> ...   (value-net training data)
       solve-cli flops <n|all>   (canonical flop classes; n = deterministic weighted subset)
       solve-cli upi [--compressed|--f32]   (commands on stdin, answers on stdout: docs/upi.md)

defaults: max_iterations 300 for a fresh solve and batch, 1000 for realization;
resume iteration_delta 300, added to the save's iteration; target_exploit_pct 0.3.
For a fresh solve or resume, the iteration count must be at least 1 and
target_exploit_pct a finite percentage >= 0. --save may appear anywhere before
--; -- ends option parsing (for paths starting with --).";

fn usage() {
    eprintln!("{USAGE}");
}

/// Single-spot invocation, shared by a fresh config solve and `resume`.
#[derive(Debug, PartialEq)]
enum Mode {
    Config(String),
    Resume(String),
}

#[derive(Debug, PartialEq)]
struct Opts {
    mode: Mode,
    /// Fresh: absolute iteration cap. Resume: iterations ADDED to the saved
    /// count, so `run` always has at least one iteration to perform.
    iterations: u32,
    target_exploit_pct: f64,
    save: Option<String>,
}

/// Parse `[--] [resume] <path> [iters] [target] [--save PATH]`. Errors are
/// user-facing messages; `main` prints and exits, tests inspect them.
fn parse(rest: &[String]) -> Result<Opts, String> {
    let mut positional: Vec<&str> = Vec::new();
    let mut save: Option<String> = None;
    // `--` ends option parsing, so a positional path may start with `--`.
    let mut options_done = false;
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_str();
        if options_done {
            positional.push(a);
        } else {
            match a {
                "--" => options_done = true,
                "--save" => {
                    let value = need(rest, i, a)?;
                    set_save(&mut save, value)?;
                    i += 1; // skip the value too
                }
                _ if a.starts_with("--") => return Err(format!("unknown option {a}\n{USAGE}")),
                _ => positional.push(a),
            }
        }
        i += 1;
    }

    let Some(&first) = positional.first() else {
        return Err(format!("missing a spot config or save path\n{USAGE}"));
    };
    let (mode, next) = if first == "resume" {
        let Some(&path) = positional.get(1) else {
            return Err(format!("resume needs a save path\n{USAGE}"));
        };
        (Mode::Resume(path.to_string()), 2)
    } else {
        (Mode::Config(first.to_string()), 1)
    };
    let resuming = matches!(mode, Mode::Resume(_));
    let iters_label = if resuming {
        "iteration delta"
    } else {
        "max_iterations"
    };
    let iterations: u32 = match positional.get(next) {
        None => 300,
        Some(text) => parse_iterations(text, iters_label).map_err(|err| {
            if resuming && err.contains("at least 1") {
                format!("resume: {err}")
            } else {
                err
            }
        })?,
    };
    let target_exploit_pct = match positional.get(next + 1) {
        None => 0.3,
        Some(text) => parse_target(text)?,
    };
    let extra = positional.get(next + 2..).unwrap_or_default();
    if !extra.is_empty() {
        return Err(format!("too many positional arguments: {extra:?}\n{USAGE}"));
    }
    Ok(Opts {
        mode,
        iterations,
        target_exploit_pct,
        save,
    })
}

/// SOLVER_GPU_HOST_PAGING (see the header).
#[derive(Clone, Copy, Debug, PartialEq)]
enum HostPaging {
    /// Page turn groups only when the groups do not fit.
    Auto,
    /// Page every turn group.
    All,
}

fn parse_host_paging(v: &str) -> Result<HostPaging, String> {
    match v {
        "auto" => Ok(HostPaging::Auto),
        "all" => Ok(HostPaging::All),
        _ => Err(format!(
            "SOLVER_GPU_HOST_PAGING={v:?} is not \"auto\" or \"all\""
        )),
    }
}

/// Why a host-paged solve cannot run as asked (None: it can). The host
/// keeps no arenas, so only a fresh GPU solve without `--save` qualifies.
fn host_paging_refusal(opts: &Opts, use_gpu: bool) -> Option<&'static str> {
    if !use_gpu {
        Some("SOLVER_GPU_HOST_PAGING needs SOLVER_GPU=1")
    } else if matches!(opts.mode, Mode::Resume(_)) {
        Some("SOLVER_GPU_HOST_PAGING starts a fresh solve; resume needs host arenas")
    } else if opts.save.is_some() {
        Some("SOLVER_GPU_HOST_PAGING keeps only the average strategy; --save needs host arenas")
    } else {
        None
    }
}

fn need<'a>(rest: &'a [String], i: usize, flag: &str) -> Result<&'a str, String> {
    rest.get(i + 1)
        .map(String::as_str)
        .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))
}

/// Record the `--save` destination, rejecting the shapes that would otherwise
/// be silently ignored or misinterpreted.
fn set_save(slot: &mut Option<String>, value: &str) -> Result<(), String> {
    if let Some(prev) = slot {
        return Err(format!(
            "--save given more than once (already {prev:?}, then {value:?})\n{USAGE}"
        ));
    }
    if value.is_empty() {
        return Err(format!("--save needs a non-empty path\n{USAGE}"));
    }
    if value.starts_with("--") {
        return Err(format!(
            "--save value {value:?} looks like an option, not a path; write --save ./{value} for a file with that literal name"
        ));
    }
    *slot = Some(value.to_string());
    Ok(())
}

fn num<T: std::str::FromStr>(text: &str, name: &str) -> Result<T, String> {
    text.parse()
        .map_err(|_| format!("{name} {text:?} is not a valid number"))
}

/// Iteration counts: parse as u64 first so an overflow names the limit
/// instead of the generic "not a valid number" (and negatives still fail).
fn count(text: &str, name: &str) -> Result<u32, String> {
    let n: u64 = text
        .parse()
        .map_err(|_| format!("{name} {text:?} is not a valid number"))?;
    u32::try_from(n).map_err(|_| format!("{name} {text} is too large (max {})", u32::MAX))
}

fn parse_iterations(text: &str, name: &str) -> Result<u32, String> {
    let n = count(text, name)?;
    if n == 0 {
        // `Solver::run`'s loop is `iteration < max_iterations`, so zero would
        // run nothing and report the NaN fallback as if it were a result.
        return Err(format!("{name} must be at least 1"));
    }
    Ok(n)
}

fn parse_target(text: &str) -> Result<f64, String> {
    let target: f64 = num(text, "target_exploit_pct")?;
    // f64 parsing accepts "nan"/"inf"; NaN silently disables the early stop
    // and infinity stops at the first check, so refuse both rather than run
    // something other than what was asked.
    if !target.is_finite() || target < 0.0 {
        return Err(format!(
            "target_exploit_pct {text:?} must be a finite percentage >= 0"
        ));
    }
    Ok(target)
}

fn load_spot_config(path: &str) -> SpotConfig {
    let config_text = std::fs::read_to_string(path).unwrap_or_else(|err| {
        eprintln!("cannot read config {path}: {err}");
        std::process::exit(1);
    });
    serde_json::from_str(&config_text).unwrap_or_else(|err| {
        eprintln!("invalid config JSON {path}: {err}");
        std::process::exit(1);
    })
}

fn load_boards(spec: &str) -> Vec<String> {
    match std::fs::read_to_string(spec) {
        Ok(text) => text
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        Err(_) => spec
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
    }
}

/// Restart averages if a resumed save has lock edits newer than its last
/// solve step, matching the server's post-lock restart behavior.
fn resume_locks(solver: &mut Solver) {
    if !solver.locks_moved() {
        return;
    }
    if solver.iteration > solver::warm::WARM_CLOCK {
        let prev = solver.iteration;
        solver.restart_after_locks(prev);
        if solver.iteration != prev {
            println!(
                "resume: locks changed since last solve; restarted averages from iter {prev} to {}",
                solver.iteration
            );
        }
    } else {
        solver.accept_locks();
    }
}

/// Keep the save header's algorithm/isomorphism unless the user opted in via
/// an explicitly set env var; a defaulted env value must not silently re-price
/// a resumed game.
fn resume_settings(solver: &mut Solver, env: &EnvOpts) {
    if env.algo_explicit && solver.algo != env.algo {
        eprintln!(
            "warning: SOLVER_ALGO={} overrides the save's algorithm {}",
            env.algo.name(),
            solver.algo.name()
        );
        solver.algo = env.algo;
    }
    if env.iso_explicit && solver.use_isomorphism != env.iso {
        eprintln!(
            "warning: SOLVER_ISO={} overrides the save's isomorphism setting {}",
            env.iso as u8, solver.use_isomorphism as u8
        );
        // a small save holds one branch of each group that is alike by suit:
        // the others need its play before they are solved on their own
        solver.ensure_symmetric();
        solver.use_isomorphism = env.iso;
    }
}

fn print_stats(prefix: &str, elapsed: f64, solver: &Solver, storage: Storage) {
    println!(
        "{prefix} in {elapsed:.2}s: iter {}, {} nodes ({} action nodes), hands {}/{}, arenas {:.1} MB, storage {:?}, algo {:?}, isomorphism {}",
        solver.iteration,
        solver.spot.tree.nodes.len(),
        solver.spot.num_action_nodes(),
        solver.spot.hands[0].len(),
        solver.spot.hands[1].len(),
        solver.arena_bytes() as f64 / 1e6,
        storage,
        solver.algo,
        if solver.use_isomorphism { "on" } else { "off" },
    );
}

#[derive(Debug, PartialEq)]
struct BatchArgs {
    config: String,
    boards: String,
    max_iterations: u32,
    target: f64,
}

fn parse_batch_args(rest: &[String]) -> Result<BatchArgs, String> {
    if let Some(flag) = rest.iter().find(|a| a.starts_with("--")) {
        return Err(format!(
            "{flag}: options are not accepted in batch mode; --save applies only to single-spot or resume mode (batch writes batch_results.json; use SOLVER_BATCH_SAVE=1 for per-board saves)"
        ));
    }
    if rest.len() < 2 {
        return Err(
            "usage: solve-cli batch <config.json> <boards-file|b1,b2,..> [max_iterations] [target]"
                .into(),
        );
    }
    if rest.len() > 4 {
        return Err(format!(
            "batch: too many positional arguments: {:?}\nusage: solve-cli batch <config.json> <boards-file|b1,b2,..> [max_iterations] [target]",
            &rest[4..]
        ));
    }
    let max_iterations = match rest.get(2) {
        None => 300,
        Some(s) => parse_iterations(s, "max_iterations")?,
    };
    let target = match rest.get(3) {
        None => 0.3,
        Some(s) => parse_target(s)?,
    };
    Ok(BatchArgs {
        config: rest[0].clone(),
        boards: rest[1].clone(),
        max_iterations,
        target,
    })
}

/// Batch mode: solve the same tree/range config across many boards, printing
/// one row per board and writing batch_results.json. The basis for
/// multi-flop aggregate analysis.
fn run_batch(rest: &[String], env: &EnvOpts) {
    let args = parse_batch_args(rest).unwrap_or_else(|err| {
        eprintln!("{err}");
        std::process::exit(1);
    });
    let use_gpu = cfg!(feature = "card")
        && std::env::var("SOLVER_GPU")
            .map(|v| v == "1")
            .unwrap_or(true);
    let save_each = std::env::var("SOLVER_BATCH_SAVE")
        .map(|v| v == "1")
        .unwrap_or(false);
    let base = load_spot_config(&args.config);
    let boards = load_boards(&args.boards);
    if boards.is_empty() {
        eprintln!("batch: no boards specified");
        std::process::exit(1);
    }
    let (max_iterations, target) = (args.max_iterations, args.target);
    println!(
        "batch: {} boards, target {target}% pot, max {max_iterations} iters, {}",
        boards.len(),
        if use_gpu { "GPU" } else { "CPU" },
    );

    let t_all = std::time::Instant::now();
    let mut rows = Vec::new();
    for board in &boards {
        let t0 = std::time::Instant::now();
        let mut cfg = base.clone();
        cfg.board = board.clone();
        let pot = cfg.tree.starting_pot;
        let spot = match Spot::new(cfg) {
            Ok(s) => s,
            Err(err) => {
                println!("{board:>8}  ERROR: {err}");
                rows.push(serde_json::json!({"board": board, "error": err}));
                continue;
            }
        };
        let mut solver = Solver::with_storage(Arc::new(spot), env.storage_for(use_gpu));
        solver.algo = env.algo;
        solver.use_isomorphism = env.iso;
        let (iters, pct) =
            solve_quiet(&mut solver, max_iterations, target, use_gpu, WhenFull::Wait);
        let secs = t0.elapsed().as_secs_f64();

        // Range-average root EVs over giving up the pot, weighted
        // by reach x valid like the app's own aggregates: per-hand EV is
        // normalized by `valid` (blocker-adjusted opponent mass), so a
        // reach-only average over-weights blocked hands.
        solver.ensure_symmetric();
        let view = solver.node_view(&[]).unwrap_or_else(|err| {
            eprintln!("batch: node_view failed on {board}: {err}");
            std::process::exit(1);
        });
        let avg_ev = |p: usize| -> f64 {
            let (mut n, mut d) = (0f64, 0f64);
            for h in &view.players[p].hands {
                if let Some(ev) = h.ev {
                    let w = h.reach as f64 * h.valid as f64;
                    n += ev as f64 * w;
                    d += w;
                }
            }
            if d > 0.0 {
                n / d
            } else {
                0.0
            }
        };
        let (ev_oop, ev_ip) = (avg_ev(0), avg_ev(1));
        println!(
            "{board:>8}  iter {iters:4}  exploit {pct:6.3}% pot  EV {ev_oop:6.2}/{ev_ip:6.2}  [{secs:.1}s]"
        );
        rows.push(serde_json::json!({
            "board": board, "iterations": iters, "exploit_pct_pot": pct,
            "ev_oop": ev_oop, "ev_ip": ev_ip, "seconds": secs,
            "pot": pot,
        }));
        if save_each {
            std::fs::create_dir_all("saves").ok();
            let name = format!("saves/batch_{board}.gto");
            if let Err(err) = solver.save_small(&name, Some(pct)) {
                println!("          save failed: {err}");
            }
        }
    }
    let json = serde_json::to_string_pretty(&rows).unwrap_or_else(|err| {
        eprintln!("cannot serialize batch_results.json: {err}");
        std::process::exit(1);
    });
    if let Err(err) = std::fs::write("batch_results.json", json) {
        eprintln!("cannot write batch_results.json: {err}");
        std::process::exit(1);
    }
    println!(
        "batch done: {} boards in {:.1}s -> batch_results.json",
        boards.len(),
        t_all.elapsed().as_secs_f64()
    );
}

/// A script drives the solver line by line over stdin and stdout.
fn run_upi(rest: &[String], env: &EnvOpts) {
    let mut storage = env.storage;
    for option in rest {
        storage = match option.as_str() {
            "--compressed" => Storage::Compressed,
            "--f32" => Storage::F32,
            _ => {
                eprintln!("upi: unknown option {option}\n{USAGE}");
                std::process::exit(1);
            }
        };
    }
    #[cfg(not(feature = "card"))]
    if std::env::var("SOLVER_GPU").is_ok_and(|v| v == "1") {
        eprintln!(
            "warning: SOLVER_GPU=1 requires a build with --features gpu (NVIDIA) or rocm (AMD); \
             solving on the CPU"
        );
    }
    let mut session = UpiSession::new(UpiOptions {
        storage,
        algo: env.algo,
        use_isomorphism: env.iso,
    });
    if let Err(err) = session.run(std::io::stdin().lock(), std::io::stdout()) {
        eprintln!("upi: {err}");
        std::process::exit(1);
    }
}

/// Canonical flop classes: `flops all` prints "board weight" per class
/// (1755 lines); `flops <n>` prints a deterministic weighted systematic
/// sample of n boards, one per line, ready to pipe into batch/realization.
fn run_flops(rest: &[String]) {
    let all = solver::cards::canonical_flops();
    match rest.first().map(|s| s.as_str()) {
        None | Some("all") => {
            for (b, w) in &all {
                println!("{b} {w}");
            }
            eprintln!("{} strategically distinct flops", all.len());
        }
        Some(n) => {
            let n: usize = n.parse().unwrap_or_else(|_| {
                eprintln!("flops: {n:?} must be a non-negative integer or 'all'");
                std::process::exit(1);
            });
            for (b, _) in solver::cards::canonical_flops_subset(n) {
                println!("{b}");
            }
        }
    }
}

#[derive(Debug, PartialEq)]
struct RealizationArgs {
    config: String,
    boards: String,
    max_iterations: u32,
    target: f64,
    out_path: String,
}

fn parse_realization_args(rest: &[String]) -> Result<RealizationArgs, String> {
    if let Some(flag) = rest.iter().find(|a| a.starts_with("--")) {
        return Err(format!(
            "{flag}: options are not accepted in realization mode; --save applies only to single-spot or resume mode (realization writes observations to realization_obs.jsonl)"
        ));
    }
    if rest.len() < 2 {
        return Err(
            "usage: solve-cli realization <config.json> <boards-file|b1,b2,..> [max_iterations] [target] [out.jsonl]"
                .into(),
        );
    }
    if rest.len() > 5 {
        return Err(format!(
            "realization: too many positional arguments: {:?}\nusage: solve-cli realization <config.json> <boards-file|b1,b2,..> [max_iterations] [target] [out.jsonl]",
            &rest[5..]
        ));
    }
    let max_iterations = match rest.get(2) {
        None => 1000,
        Some(s) => parse_iterations(s, "max_iterations")?,
    };
    let target = match rest.get(3) {
        None => 0.3,
        Some(s) => parse_target(s)?,
    };
    let out_path = rest
        .get(4)
        .cloned()
        .unwrap_or_else(|| "realization_obs.jsonl".to_string());
    Ok(RealizationArgs {
        config: rest[0].clone(),
        boards: rest[1].clone(),
        max_iterations,
        target,
        out_path,
    })
}

/// M5 Phase A: solve each board and append per-class realization
/// observations (JSONL) — a header line, then per board one meta line and
/// its class rows. R is conditional on the bet-size menu, so the header
/// carries the full config.
fn run_realization(rest: &[String], env: &EnvOpts) {
    let args = parse_realization_args(rest).unwrap_or_else(|err| {
        eprintln!("{err}");
        std::process::exit(1);
    });
    use std::io::Write;
    let use_gpu = cfg!(feature = "card")
        && std::env::var("SOLVER_GPU")
            .map(|v| v == "1")
            .unwrap_or(true);
    let base = load_spot_config(&args.config);
    if !base.tree.chip_ev() {
        eprintln!("realization: equity realization requires chip EV");
        std::process::exit(1);
    }
    let boards = load_boards(&args.boards);
    if boards.is_empty() {
        eprintln!("realization: no boards specified");
        std::process::exit(1);
    }
    let (max_iterations, target, out_path) = (args.max_iterations, args.target, args.out_path);
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&out_path)
        .unwrap_or_else(|err| {
            eprintln!("cannot open output {out_path}: {err}");
            std::process::exit(1);
        });
    if let Err(err) = writeln!(
        out,
        "{}",
        serde_json::json!({
            "type": "header", "spot_config": &base, "n_boards": boards.len(),
            "max_iterations": max_iterations, "target_pct": target,
        })
    ) {
        eprintln!("cannot write {out_path}: {err}");
        std::process::exit(1);
    }
    println!(
        "realization: {} boards, target {target}% pot, max {max_iterations} iters, {} -> {out_path}",
        boards.len(),
        if use_gpu { "GPU" } else { "CPU" },
    );
    let t_all = std::time::Instant::now();
    let mut wrote = 0usize;
    for board in &boards {
        let t0 = std::time::Instant::now();
        let mut cfg = base.clone();
        cfg.board = board.clone();
        let spot = match Spot::new(cfg) {
            Ok(s) => s,
            Err(err) => {
                println!("{board:>8}  ERROR: {err}");
                continue;
            }
        };
        let mut solver = Solver::with_storage(Arc::new(spot), env.storage_for(use_gpu));
        solver.algo = env.algo;
        solver.use_isomorphism = env.iso;
        let (iters, pct) =
            solve_quiet(&mut solver, max_iterations, target, use_gpu, WhenFull::Wait);
        let secs = t0.elapsed().as_secs_f64();
        solver.ensure_symmetric();
        let obs = match solver.realization_observations() {
            Ok(obs) => obs,
            Err(err) => {
                eprintln!("realization: observation extraction failed on {board}: {err}");
                std::process::exit(1);
            }
        };
        if let Err(err) = writeln!(
            out,
            "{}",
            serde_json::json!({
                "type": "board", "board": board, "iterations": iters,
                "exploit_pct_pot": pct, "seconds": secs, "n_obs": obs.len(),
            })
        ) {
            eprintln!("cannot write {out_path}: {err}");
            std::process::exit(1);
        }
        for o in &obs {
            let mut v = serde_json::to_value(o).unwrap_or_else(|err| {
                eprintln!("realization: cannot serialize observation: {err}");
                std::process::exit(1);
            });
            v["type"] = serde_json::json!("obs");
            if let Err(err) = writeln!(out, "{v}") {
                eprintln!("cannot write {out_path}: {err}");
                std::process::exit(1);
            }
        }
        wrote += obs.len();
        println!(
            "{board:>8}  iter {iters:4}  exploit {pct:6.3}% pot  {:3} classes  [{secs:.1}s]",
            obs.len()
        );
    }
    println!(
        "realization done: {} boards, {wrote} observations in {:.1}s -> {out_path}",
        boards.len(),
        t_all.elapsed().as_secs_f64()
    );
}

/// What a quiet GPU solve does when other programs hold the card's memory.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WhenFull {
    /// Wait for it, if the spot fits the card once it is free.
    Wait,
    /// Solve on the CPU.
    UseCpu,
}

/// Solve to target/max without per-check prints; returns (iterations, exploit%).
/// A `target` below 0 asks for all `max_iterations` rounds: the accuracy is
/// then worked out once, at the end.
fn solve_quiet(
    solver: &mut Solver,
    max_iterations: u32,
    target: f64,
    use_gpu: bool,
    when_full: WhenFull,
) -> (u32, f64) {
    #[cfg(feature = "card")]
    let pot = solver.spot.tree.config.starting_pot;
    #[cfg(feature = "card")]
    if use_gpu {
        // spots too big for the card fall back to the CPU engine, like the server
        // `_turn` comes first so that `gpu` is dropped before the turn ends.
        let (_turn, mut gpu) = loop {
            // One solve-cli at a time on a card (a generator and a validator
            // share one): the free memory read below is only true while no
            // other solve is about to allocate. Held until `gpu` is dropped.
            let turn = solver::gpu_turn::take();
            let budget = gpu_budget_or_exit();
            let grouped = grouped_gpu_options_or_exit(budget);
            let built = match &grouped {
                Some(o) => build_grouped(solver, o),
                None => solver::gpu::GpuSolver::new_with_budget(solver, budget),
            };
            let err = match built {
                Ok(gpu) => break (turn, gpu),
                Err(err) => err,
            };
            // no turn while waiting: a smaller solve may fit what is free
            drop(turn);
            if when_full == WhenFull::Wait && waited_for_card(solver, grouped.as_ref(), budget) {
                continue;
            }
            eprintln!("  gpu unavailable ({err}) — solving on CPU");
            return solve_quiet(solver, max_iterations, target, false, when_full);
        };
        loop {
            gpu_ok(gpu.iterate(), "gpu iterate failed");
            let check =
                (target >= 0.0 && gpu.iteration % 20 == 0) || gpu.iteration >= max_iterations;
            if check {
                let e = gpu_ok(gpu.exploitability(solver), "gpu exploitability failed");
                let pct = e / pot * 100.0;
                if pct <= target || gpu.iteration >= max_iterations {
                    gpu_ok(gpu.sync_to_cpu(solver), "gpu sync failed");
                    return (gpu.iteration, pct);
                }
            }
        }
    }
    let _ = (use_gpu, when_full);
    let opts = RunOptions {
        max_iterations,
        target_exploit_pct: target,
        check_every: if target >= 0.0 { 20 } else { max_iterations },
    };
    let stop = AtomicBool::new(false);
    let p = solver.run(&opts, &stop, |_| {});
    (p.iteration, p.exploit_pct_pot)
}

#[cfg(feature = "rocm")]
fn hip_check() -> bool {
    use std::io::Write;
    solver::hip::check::report(true, &mut |line| {
        println!("{line}");
        // to a file line by line: a driver that takes the program down leaves
        // what was found until then
        std::io::stdout().flush().ok();
    })
}

#[cfg(not(feature = "rocm"))]
fn hip_check() -> bool {
    eprintln!("hip-check needs a build with `--features rocm`");
    false
}

#[cfg(not(any(feature = "card", all(feature = "metal", target_os = "macos"))))]
fn run_gpu(_solver: &mut Solver, _opts: &RunOptions, _host_paging: Option<HostPaging>) {
    eprintln!(
        "SOLVER_GPU=1 requires a build with `--features gpu` (NVIDIA), `--features rocm` (AMD) or, on a Mac, `--features metal`"
    );
    std::process::exit(1);
}

/// SOLVER_GPU=1 on an Apple silicon GPU, whatever the size of the tree.
#[cfg(all(feature = "metal", target_os = "macos", not(feature = "card")))]
fn run_gpu(solver: &mut Solver, opts: &RunOptions, host_paging: Option<HostPaging>) {
    if host_paging.is_some() {
        eprintln!("Host paging needs an NVIDIA card");
        std::process::exit(2);
    }
    let result = (|| -> Result<(), String> {
        let pot = solver.spot.tree.config.starting_pot;
        let mut gpu = solver::metal::MetalSolver::for_solve(solver)?;
        println!("gpu: Metal, {:.1} MB", gpu.bytes() as f64 / 1e6);
        let first = gpu.iteration;
        let start = std::time::Instant::now();
        loop {
            gpu.iterate()?;
            let it = gpu.iteration;
            let last = it >= opts.max_iterations;
            if !last && !it.is_multiple_of(opts.check_every.max(1)) {
                continue;
            }
            let e = gpu.exploitability(solver)?;
            let (pct, secs) = (e / pot * 100.0, start.elapsed().as_secs_f64());
            println!("iter {it:5}  exploitability {e:8.4} chips ({pct:.3}% pot)  [{secs:.1}s]");
            if last || pct <= opts.target_exploit_pct {
                gpu.sync_to_cpu(solver)?;
                println!(
                    "done: iter {it} exploitability {pct:.3}% pot in {secs:.1}s ({:.1} ms/iter)  {}",
                    secs * 1000.0 / (it - first).max(1) as f64,
                    format_peak_rss(peak_rss_mb()),
                );
                return Ok(());
            }
        }
    })();
    if let Err(err) = result {
        eprintln!("the GPU solver stopped: {err}");
        std::process::exit(1);
    }
}

/// Budget from the card's real free memory (Windows reports free VRAM
/// loosely, so also cap at 88% of the card): an oversized plan would
/// otherwise spill into shared system memory and crawl.
#[cfg(feature = "card")]
fn gpu_budget_bytes() -> u64 {
    match solver::gpu::vram_info_mb() {
        Some((free, total)) => budget_bytes(free, total),
        None => u64::MAX,
    }
}

/// The budget on a card with `free` of its `total` MB free.
#[cfg_attr(not(feature = "card"), allow(dead_code))]
fn budget_bytes(free: u64, total: u64) -> u64 {
    free.saturating_sub(1024).min(total * 88 / 100) * 1_000_000
}

/// Card memory (MB) that a desktop and this process's own CUDA context take. It
/// does not come free, so a spot that needs it is not worth waiting for.
#[cfg_attr(not(feature = "card"), allow(dead_code))]
const DESKTOP_MB: u64 = 1536;

/// After a GPU solve was refused under `budget`: wait until the card has room
/// for it. True when it has (try again); false when waiting would not help,
/// because the spot is too big for the card or something else went wrong.
///
/// This goes by what other programs really hold, on Windows too
/// (`gpu/wddm.rs`; on an AMD card by what its driver says). A program that only
/// sits on its memory is waited for as well; the line this prints says what to
/// do then.
#[cfg(feature = "card")]
fn waited_for_card(
    solver: &Solver,
    grouped: Option<&solver::gpu::HuGpuOptions>,
    budget: u64,
) -> bool {
    // the card never runs pcfr+
    if solver.algo == Algorithm::PcfrPlus {
        return false;
    }
    // a budget set by hand stays what it is, whatever comes free
    if std::env::var("SOLVER_GPU_BUDGET_MB").is_ok() {
        return false;
    }
    let (spot, iso) = (&solver.spot, solver.use_isomorphism);
    let resident = || solver::gpu::estimate_resident_bytes(spot, iso);
    let need = match grouped {
        None => resident(),
        Some(o) => {
            // no budget admits it, so this is the smallest layout `o` allows
            let o = solver::gpu::HuGpuOptions {
                budget_bytes: Some(0),
                terminal_scratch: Some(true),
                ..o.clone()
            };
            let least = solver::gpu::estimate_hu_layout(spot, iso, &o).bytes.total();
            match o.max_cards_per_group {
                None => least.min(resident()),
                Some(_) => least,
            }
        }
    };
    wait_for_room(
        need,
        budget,
        solver::gpu::vram_info_mb,
        std::thread::sleep,
        |line| eprintln!("  {line}"),
    )
}

/// [`waited_for_card`] for a solve of `need` bytes, with the card's (free,
/// total) MB, the pause and the output passed in.
#[cfg_attr(not(feature = "card"), allow(dead_code))]
fn wait_for_room(
    need: u64,
    refused_budget: u64,
    card: impl Fn() -> Option<(u64, u64)>,
    mut pause: impl FnMut(Duration),
    mut say: impl FnMut(&str),
) -> bool {
    const LOOK_EVERY: Duration = Duration::from_secs(5);
    const SAY_EVERY: Duration = Duration::from_secs(600);
    // The budget may have admitted the solve and another program taken the
    // memory just before it was allocated: then the card is full now.
    let mut full = need > refused_budget;
    let mut since_said = SAY_EVERY;
    loop {
        let Some((free, total)) = card() else {
            return false;
        };
        if need > budget_bytes(total.saturating_sub(DESKTOP_MB), total) {
            return false;
        }
        if need <= budget_bytes(free, total) {
            return full;
        }
        full = true;
        if since_said >= SAY_EVERY {
            since_said = Duration::ZERO;
            say(&format!(
                "waiting for the graphics card: other programs are using its memory \
                 (this spot needs {:.1} GB free, {:.1} GB is). SOLVER_GPU=0 solves on the CPU instead",
                need as f64 / 1e9 + 1.024,
                free as f64 / 1e3,
            ));
        }
        pause(LOOK_EVERY);
        since_said += LOOK_EVERY;
    }
}

/// SOLVER_GPU_MAX_CARDS_PER_GROUP: `auto` (None) or a positive card count.
#[cfg_attr(not(feature = "card"), allow(dead_code))]
fn parse_max_cards(v: &str) -> Result<Option<usize>, String> {
    if v == "auto" {
        return Ok(None);
    }
    match v.parse::<usize>() {
        Ok(k) if k > 0 => Ok(Some(k)),
        _ => Err(format!(
            "SOLVER_GPU_MAX_CARDS_PER_GROUP={v:?} is not a positive integer or \"auto\""
        )),
    }
}

/// SOLVER_GPU_BUDGET_MB in bytes (MB = 1e6 bytes): a positive integer whose
/// byte count fits in a u64.
#[cfg_attr(not(feature = "card"), allow(dead_code))]
fn parse_budget_mb(v: &str) -> Result<u64, String> {
    parse_mb("SOLVER_GPU_BUDGET_MB", v)
}

/// A positive whole number of MB in variable `var`, in bytes.
#[cfg_attr(not(feature = "card"), allow(dead_code))]
fn parse_mb(var: &str, v: &str) -> Result<u64, String> {
    let mb = match v.parse::<u64>() {
        Ok(mb) if mb > 0 => mb,
        _ => {
            return Err(format!(
                "{var}={v:?} is not a positive integer number of MB"
            ))
        }
    };
    mb.checked_mul(1_000_000).ok_or_else(|| {
        format!(
            "{var}={v:?} is out of range (at most {} MB)",
            u64::MAX / 1_000_000
        )
    })
}

/// VRAM budget in bytes: `SOLVER_GPU_BUDGET_MB` when set (exiting 2 on an
/// invalid or out-of-range value), else the card's free memory rule.
#[cfg(feature = "card")]
fn gpu_budget_or_exit() -> u64 {
    match std::env::var("SOLVER_GPU_BUDGET_MB") {
        Ok(b) => parse_budget_mb(&b).unwrap_or_else(|err| {
            eprintln!("error: {err}");
            std::process::exit(2);
        }),
        Err(_) => gpu_budget_bytes(),
    }
}

#[cfg(feature = "card")]
fn gpu_ok<T>(res: Result<T, String>, what: &str) -> T {
    res.unwrap_or_else(|err| {
        eprintln!("{what}: {err}");
        std::process::exit(1);
    })
}

/// The opt-in turn-grouped layout (SOLVER_GPU_MAX_CARDS_PER_GROUP, see the
/// header). Ok(None) when unset: callers then use the resident constructors
/// exactly as before. An invalid value is an error, never a silent fallback.
#[cfg(feature = "card")]
fn grouped_gpu_options(budget_bytes: u64) -> Result<Option<solver::gpu::HuGpuOptions>, String> {
    let Ok(v) = std::env::var("SOLVER_GPU_MAX_CARDS_PER_GROUP") else {
        return Ok(None);
    };
    let max_cards_per_group = parse_max_cards(&v)?;
    Ok(Some(solver::gpu::HuGpuOptions {
        budget_bytes: Some(budget_bytes),
        terminal_scratch: None,
        full_arenas: None,
        max_cards_per_group,
        ..Default::default()
    }))
}

/// The layout options of a host-paged solve (SOLVER_GPU_HOST_PAGING):
/// SOLVER_GPU_MAX_CARDS_PER_GROUP (default `auto`) and SOLVER_GPU_BUDGET_MB
/// as for the grouped layout.
#[cfg(feature = "card")]
fn host_paged_gpu_options(
    mode: HostPaging,
    budget_bytes: u64,
) -> Result<solver::gpu::HuGpuOptions, String> {
    let max_cards_per_group = match std::env::var("SOLVER_GPU_MAX_CARDS_PER_GROUP") {
        Ok(v) => parse_max_cards(&v)?,
        Err(_) => None,
    };
    Ok(solver::gpu::HuGpuOptions {
        budget_bytes: Some(budget_bytes),
        terminal_scratch: Some(true),
        full_arenas: None,
        max_cards_per_group,
        host_paging: match mode {
            HostPaging::Auto => None,
            HostPaging::All => Some(true),
        },
        host_budget_bytes: match std::env::var("SOLVER_GPU_HOST_BUDGET_MB") {
            Ok(b) => Some(parse_mb("SOLVER_GPU_HOST_BUDGET_MB", &b)?),
            Err(_) => default_host_budget_bytes(),
        },
        ..Default::default()
    })
}

/// 80% of the available RAM (the server's arena cap uses the same share);
/// None where it cannot be read.
#[cfg(feature = "card")]
fn default_host_budget_bytes() -> Option<u64> {
    solver::sysmem::avail_mem_mb().map(|mb| (mb * 0.8 * 1e6) as u64)
}

/// Construction for a solver without host arenas (SOLVER_GPU_HOST_PAGING).
#[cfg(feature = "card")]
fn build_host_paged(
    solver: &Solver,
    mode: HostPaging,
    budget: u64,
) -> Result<solver::gpu::GpuSolver, String> {
    let o = host_paged_gpu_options(mode, budget).unwrap_or_else(|err| {
        eprintln!("error: {err}");
        std::process::exit(2);
    });
    let mb = |b: u64| b as f64 / 1e6;
    let est = solver::gpu::estimate_compact_host_layout(&solver.spot, solver.use_isomorphism, &o);
    let paged = est.paging.as_ref().map_or(0, |p| p.paged_groups);
    println!(
        "gpu layout: budget {:.0} MB, planned {:.1} MB in {} (arenas {:.1} | reach {:.1} | cfv {:.1} | tables {:.1} MB), {paged} host-paged",
        mb(o.budget_bytes.unwrap_or(u64::MAX)),
        mb(est.bytes.total()),
        if est.groups.is_empty() {
            "the resident layout".to_string()
        } else {
            format!("{} turn groups of {:?} cards", est.groups.len(), est.groups.iter().map(Vec::len).collect::<Vec<_>>())
        },
        mb(est.bytes.arenas),
        mb(est.bytes.reach),
        mb(est.bytes.cfv),
        mb(est.bytes.tables),
    );
    if let Some(p) = &est.paging {
        println!(
            "host paging: {:.0} MB page-locked ({:.0} MB stays pinned for the strategy after the solve), host budget {}",
            mb(p.host_pinned_bytes),
            mb(p.host_pinned_after_solve_bytes),
            o.host_budget_bytes
                .map_or("unlimited".to_string(), |b| format!("{:.0} MB", mb(b))),
        );
    }
    let gpu = solver::gpu::GpuSolver::with_options(solver, &o)?;
    println!("gpu: {}", gpu.describe());
    Ok(gpu)
}

/// Hand the solve back to the host solver: its arenas, or the compact
/// average strategy of a solver without host arenas.
#[cfg(feature = "card")]
fn finish_gpu(mut gpu: solver::gpu::GpuSolver, solver: &mut Solver) {
    if gpu.compact_host() {
        gpu_ok(gpu.finish_compact(solver), "gpu finish failed");
    } else {
        gpu_ok(gpu.sync_to_cpu(solver), "gpu sync failed");
    }
}

/// [`grouped_gpu_options`], exiting with the diagnostic on an invalid value.
#[cfg(feature = "card")]
fn grouped_gpu_options_or_exit(default_budget: u64) -> Option<solver::gpu::HuGpuOptions> {
    grouped_gpu_options(default_budget).unwrap_or_else(|err| {
        eprintln!("error: {err}");
        std::process::exit(2);
    })
}

/// Grouped construction. `auto` first tries the upstream resident layout and
/// budget rule (`new_with_budget`), so a spot that fits is built exactly as
/// without the variable; otherwise `with_options` picks the resident layout
/// with terminal cfvs in the scratch or the fewest groups that fit.
#[cfg(feature = "card")]
fn build_grouped(
    solver: &Solver,
    o: &solver::gpu::HuGpuOptions,
) -> Result<solver::gpu::GpuSolver, String> {
    let budget = o.budget_bytes.unwrap_or(u64::MAX);
    let mb = |b: u64| b as f64 / 1e6;
    if o.max_cards_per_group.is_none() {
        if let Ok(gpu) = solver::gpu::GpuSolver::new_with_budget(solver, budget) {
            println!(
                "gpu layout: budget {:.0} MB: the upstream resident layout fits",
                mb(budget)
            );
            return Ok(gpu);
        }
    }
    let o = solver::gpu::HuGpuOptions {
        terminal_scratch: Some(true),
        ..o.clone()
    };
    let est = solver::gpu::estimate_hu_layout(&solver.spot, solver.use_isomorphism, &o);
    println!(
        "gpu layout: budget {:.0} MB, planned {:.1} MB in {} (arenas {:.1} | reach {:.1} | cfv {:.1} | tables {:.1} MB)",
        mb(budget),
        mb(est.bytes.total()),
        if est.groups.is_empty() {
            "the resident layout, terminal cfvs in the scratch".to_string()
        } else {
            format!("{} turn groups of {:?} cards", est.groups.len(), est.groups.iter().map(Vec::len).collect::<Vec<_>>())
        },
        mb(est.bytes.arenas),
        mb(est.bytes.reach),
        mb(est.bytes.cfv),
        mb(est.bytes.tables),
    );
    let gpu = solver::gpu::GpuSolver::with_options(solver, &o)?;
    println!("gpu: {}", gpu.describe());
    Ok(gpu)
}

#[cfg(feature = "card")]
fn run_gpu(solver: &mut Solver, opts: &RunOptions, host_paging: Option<HostPaging>) {
    let pot = solver.spot.tree.config.starting_pot;
    // `_turn` comes first so that `gpu` is dropped before the turn ends.
    let _turn = solver::gpu_turn::take();
    let budget = gpu_budget_or_exit();
    let by_hand = std::env::var_os("SOLVER_GPU_BUDGET_MB").is_some();
    // A save can record an algorithm the GPU engine cannot run (pcfr+) or a
    // tree the device cannot hold; report that instead of panicking through
    // `expect`.
    let built = match host_paging {
        Some(mode) => build_host_paged(solver, mode, budget),
        None => match grouped_gpu_options_or_exit(budget) {
            Some(o) => build_grouped(solver, &o),
            None if by_hand => solver::gpu::GpuSolver::new_with_budget(solver, budget),
            // One spot has no other way to be solved when it is refused, so it
            // may use the whole card.
            None => solver::gpu::GpuSolver::new(solver),
        },
    };
    let mut gpu = match built {
        Ok(gpu) => gpu,
        Err(err) => {
            eprintln!("cannot start the GPU solver: {err}");
            std::process::exit(1);
        }
    };
    let start_iteration = gpu.iteration;

    if std::env::var("SOLVER_GPU_PROFILE")
        .map(|v| v == "1")
        .unwrap_or(false)
    {
        // warm up (JIT + caches), then profile a few iterations
        for _ in 0..3 {
            gpu_ok(gpu.iterate(), "gpu iterate failed");
        }
        gpu_ok(gpu.synchronize(), "gpu sync failed");
        let mut total = solver::gpu::Profile::default();
        for _ in 0..5 {
            let p = gpu_ok(gpu.iterate_profiled(), "gpu profile failed");
            for k in 0..7 {
                total.ms[k] += p.ms[k];
                total.launches[k] += p.launches[k];
            }
        }
        let sum: f64 = total.ms.iter().sum();
        println!("--- kernel profile (5 iterations, sync-per-launch) ---");
        for (k, name) in solver::gpu::KERNEL_NAMES.iter().enumerate() {
            let pct = if sum > 0.0 {
                total.ms[k] / sum * 100.0
            } else {
                0.0
            };
            println!(
                "{:>12}: {:8.1} ms ({:4.1}%)  {:5} launches",
                name, total.ms[k], pct, total.launches[k]
            );
        }
        println!("{:>12}: {:8.1} ms", "TOTAL", sum);
        // The caller still expects a usable host solver (and may pass
        // `--save`): without this the save would write the iteration-0
        // arenas that are still on the host while the device holds the
        // profiled ones.
        finish_gpu(gpu, solver);
        return;
    }
    let start = std::time::Instant::now();
    let mut gpu_secs = 0f64;
    loop {
        let t = std::time::Instant::now();
        gpu_ok(gpu.iterate(), "gpu iterate failed");
        gpu_ok(gpu.synchronize(), "gpu sync failed");
        gpu_secs += t.elapsed().as_secs_f64();
        let check =
            gpu.iteration % opts.check_every.max(1) == 0 || gpu.iteration >= opts.max_iterations;
        if check {
            // best response runs on the GPU too — no arena download needed
            let tchk = std::time::Instant::now();
            let e = gpu_ok(gpu.exploitability(solver), "gpu exploitability failed");
            let chk_ms = tchk.elapsed().as_secs_f64() * 1e3;
            if std::env::var("SOLVER_GPU_TIMECHK").is_ok() {
                println!("   check took {chk_ms:.0} ms");
            }
            let pct = e / pot * 100.0;
            println!(
                "iter {:5}  exploitability {:8.4} chips ({:.3}% pot)  [{:.1}s, gpu {:.1}s]",
                gpu.iteration,
                e,
                pct,
                start.elapsed().as_secs_f64(),
                gpu_secs,
            );
            if pct <= opts.target_exploit_pct || gpu.iteration >= opts.max_iterations {
                let iteration = gpu.iteration;
                finish_gpu(gpu, solver);
                // A resumed solve starts at the saved iteration, so divide by
                // the iterations THIS invocation ran, not the cumulative count.
                let ran = iteration.saturating_sub(start_iteration).max(1);
                println!(
                    "done: iter {} exploitability {:.3}% pot in {:.1}s (gpu kernels {:.2}s = {:.0} ms/iter)  {}",
                    iteration,
                    pct,
                    start.elapsed().as_secs_f64(),
                    gpu_secs,
                    gpu_secs * 1000.0 / ran as f64,
                    format_peak_rss(peak_rss_mb()),
                );
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_mb_parses_and_rejects_out_of_range() {
        assert_eq!(parse_budget_mb("1"), Ok(1_000_000));
        assert_eq!(parse_budget_mb("4000"), Ok(4_000_000_000));
        let max = u64::MAX / 1_000_000;
        assert_eq!(parse_budget_mb(&max.to_string()), Ok(max * 1_000_000));
        for over in [(max + 1).to_string(), u64::MAX.to_string()] {
            let err = parse_budget_mb(&over).unwrap_err();
            assert!(err.contains("out of range"), "{over}: {err}");
        }
        // beyond u64 itself, zero, negative, fractional, empty, padded, text
        for bad in [
            "18446744073709551616",
            "0",
            "-1",
            "4.5",
            "",
            " 4000",
            "4000 ",
            "abc",
        ] {
            let err = parse_budget_mb(bad).unwrap_err();
            assert!(err.contains("not a positive integer"), "{bad:?}: {err}");
        }
    }

    /// A 24 GB card that reports `free` (MB) one reading after the other,
    /// the last one for good. Returns the answer, the seconds waited and the
    /// lines said.
    fn wait_on(need_mb: u64, refused_mb: u64, free: &[u64]) -> (bool, u64, Vec<String>) {
        let looks = std::cell::Cell::new(0);
        let (mut slept, mut said) = (Duration::ZERO, Vec::new());
        let went = wait_for_room(
            need_mb * 1_000_000,
            refused_mb * 1_000_000,
            || {
                let i = looks.replace(looks.get() + 1);
                assert!(i < 10_000, "waits forever");
                Some((free[i.min(free.len() - 1)], 25_000))
            },
            |d| slept += d,
            |line| said.push(line.to_string()),
        );
        (went, slept.as_secs(), said)
    }

    #[test]
    fn a_full_card_is_waited_for() {
        // the memory comes free at the fourth look
        let (went, slept, said) = wait_on(2_914, 2_474, &[3_498, 3_498, 3_000, 24_000]);
        assert!(went);
        assert_eq!(slept, 15);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("needs 3.9 GB free, 3.5 GB is"), "{said:?}");

        // came free between the refusal and the first look
        assert_eq!(wait_on(2_914, 2_474, &[24_000]), (true, 0, vec![]));

        // admitted, but another program took the memory before the solve did
        let (went, slept, _) = wait_on(2_914, 20_000, &[1_000, 24_000]);
        assert!(went);
        assert_eq!(slept, 5);

        // a long wait says so again, not at every look
        let mut free = vec![1_000; 250];
        free.push(24_000);
        let (went, slept, said) = wait_on(2_914, 0, &free);
        assert!(went);
        assert_eq!((slept, said.len()), (1_250, 3));
    }

    #[test]
    fn waiting_stops_where_it_would_not_help() {
        // more than the card can give, now or empty: 88% of 25,000 MB
        assert_eq!(wait_on(22_001, 2_000, &[3_000]), (false, 0, vec![]));
        // room enough: the refusal had another cause (no compiler library, ...)
        assert_eq!(wait_on(2_914, 20_000, &[24_000]), (false, 0, vec![]));
        // no card to ask
        assert!(!wait_for_room(1, 0, || None, |_| (), |_| ()));
        // a small card: what the desktop holds never comes free
        let small = |need_mb: u64| {
            let looks = std::cell::Cell::new(0);
            let card = || Some((if looks.replace(1) == 0 { 2_000 } else { 7_100 }, 8_000));
            wait_for_room(need_mb * 1_000_000, 976_000_000, card, |_| (), |_| ())
        };
        assert!(small(5_400));
        assert!(!small(5_500));
    }

    #[test]
    fn host_budget_parses_mb_and_names_its_variable() {
        assert_eq!(
            parse_mb("SOLVER_GPU_HOST_BUDGET_MB", "24000"),
            Ok(24_000_000_000)
        );
        for bad in ["", "0", "-1", "1.5", "lots"] {
            let err = parse_mb("SOLVER_GPU_HOST_BUDGET_MB", bad).unwrap_err();
            assert!(err.starts_with("SOLVER_GPU_HOST_BUDGET_MB="), "{err}");
        }
    }

    #[test]
    fn host_paging_parses_auto_and_all() {
        assert_eq!(parse_host_paging("auto"), Ok(HostPaging::Auto));
        assert_eq!(parse_host_paging("all"), Ok(HostPaging::All));
        for bad in ["", "1", "0", "on", "Auto", "ALL", " auto"] {
            assert!(parse_host_paging(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn host_paging_refuses_what_needs_host_arenas() {
        let fresh = parse_args(&["spot.json"]).unwrap();
        assert_eq!(host_paging_refusal(&fresh, true), None);
        assert!(host_paging_refusal(&fresh, false)
            .unwrap()
            .contains("SOLVER_GPU=1"));
        let resume = parse_args(&["resume", "a.gto"]).unwrap();
        assert!(host_paging_refusal(&resume, true)
            .unwrap()
            .contains("resume"));
        let save = parse_args(&["spot.json", "--save", "out.gto"]).unwrap();
        assert!(host_paging_refusal(&save, true).unwrap().contains("--save"));
    }

    #[test]
    fn max_cards_parses_auto_and_positive_counts() {
        assert_eq!(parse_max_cards("auto"), Ok(None));
        assert_eq!(parse_max_cards("1"), Ok(Some(1)));
        assert_eq!(parse_max_cards("52"), Ok(Some(52)));
        for bad in ["0", "-3", "", "Auto", "x"] {
            assert!(parse_max_cards(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn peak_rss_macos_converts_bytes_to_mb() {
        assert_eq!(macos_peak_rss_mb(1_048_576), Some(1.0));
        assert_eq!(macos_peak_rss_mb(1_572_864), Some(1.5));
        assert_eq!(macos_peak_rss_mb(0), Some(0.0));
        assert_eq!(macos_peak_rss_mb(-1), None);
    }

    #[test]
    fn peak_rss_linux_parses_high_water_mark_in_kib() {
        let status = "Name:\tsolve-cli\nVmHWM:\t1536 kB\nVmRSS:\t1024 kB\n";
        assert_eq!(parse_peak_rss_mb(status), Some(1.5));
        for status in [
            "",
            "VmRSS: 1024 kB",
            "VmHWM:",
            "VmHWM: invalid kB",
            "VmHWM: -1 kB",
        ] {
            assert_eq!(parse_peak_rss_mb(status), None);
        }
    }

    #[test]
    fn peak_rss_formats_measurement_or_explicit_unavailable() {
        assert_eq!(format_peak_rss(Some(12.0)), "peak_rss 12 MB");
        assert_eq!(format_peak_rss(None), "peak_rss unavailable");
        assert_eq!(
            format_peak_rss(parse_peak_rss_mb("")),
            "peak_rss unavailable"
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn peak_rss_current_process_is_available() {
        let mb = peak_rss_mb().expect("current process peak RSS should be available");
        assert!(mb.is_finite() && mb > 0.0, "unexpected peak RSS: {mb}");
    }

    fn parse_args(args: &[&str]) -> Result<Opts, String> {
        parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn config_mode_defaults() {
        let o = parse_args(&["spot.json"]).unwrap();
        assert_eq!(o.mode, Mode::Config("spot.json".into()));
        assert_eq!(o.iterations, 300);
        assert_eq!(o.target_exploit_pct, 0.3);
        assert_eq!(o.save, None);
    }

    #[test]
    fn config_mode_explicit_iters_target_and_save() {
        let o = parse_args(&["spot.json", "500", "0.2", "--save", "out.gto"]).unwrap();
        assert_eq!(o.mode, Mode::Config("spot.json".into()));
        assert_eq!(o.iterations, 500);
        assert_eq!(o.target_exploit_pct, 0.2);
        assert_eq!(o.save.as_deref(), Some("out.gto"));
    }

    #[test]
    fn resume_mode_delta_and_save() {
        let o = parse_args(&["resume", "base.gto", "25", "0.1", "--save", "next.gto"]).unwrap();
        assert_eq!(o.mode, Mode::Resume("base.gto".into()));
        assert_eq!(o.iterations, 25);
        assert_eq!(o.target_exploit_pct, 0.1);
        assert_eq!(o.save.as_deref(), Some("next.gto"));
    }

    #[test]
    fn resume_mode_defaults_to_300_more() {
        let o = parse_args(&["resume", "base.gto"]).unwrap();
        assert_eq!(o.mode, Mode::Resume("base.gto".into()));
        assert_eq!(o.iterations, 300);
        assert_eq!(o.target_exploit_pct, 0.3);
    }

    #[test]
    fn save_needs_a_value() {
        let err = parse_args(&["spot.json", "--save"]).unwrap_err();
        assert!(err.contains("--save needs a value"), "{err}");
    }

    #[test]
    fn resume_rejects_zero_delta() {
        let err = parse_args(&["resume", "base.gto", "0"]).unwrap_err();
        assert!(err.contains("iteration delta must be at least 1"), "{err}");
    }

    #[test]
    fn fresh_rejects_zero_iterations() {
        // `Solver::run` would perform no iteration and return its NaN
        // progress fallback, printing it as the result.
        let err = parse_args(&["spot.json", "0"]).unwrap_err();
        assert!(err.contains("max_iterations must be at least 1"), "{err}");
    }

    #[test]
    fn duplicate_save_is_rejected() {
        let err = parse_args(&["spot.json", "--save", "a.gto", "--save", "b.gto"]).unwrap_err();
        assert!(err.contains("--save given more than once"), "{err}");
        assert!(err.contains("a.gto"), "should name the first value: {err}");
        // Repeating the same path is just as likely a scripting bug.
        let err = parse_args(&["spot.json", "--save", "a.gto", "--save", "a.gto"]).unwrap_err();
        assert!(err.contains("--save given more than once"), "{err}");
    }

    #[test]
    fn save_value_that_looks_like_an_option_is_rejected() {
        let err = parse_args(&["spot.json", "--save", "--oops"]).unwrap_err();
        assert!(err.contains("looks like an option"), "{err}");
        assert!(
            err.contains("./--oops"),
            "should suggest the literal form: {err}"
        );
        let err = parse_args(&["spot.json", "--save", ""]).unwrap_err();
        assert!(err.contains("non-empty path"), "{err}");
    }

    #[test]
    fn double_dash_ends_option_parsing() {
        let o = parse_args(&["--", "--weird.json", "10", "0.2"]).unwrap();
        assert_eq!(o.mode, Mode::Config("--weird.json".into()));
        assert_eq!(o.iterations, 10);
        // A literal `--save` after `--` is a positional: here it lands in the
        // iterations slot and fails as a number, proving it was not a flag.
        let err = parse_args(&["--", "spot.json", "--save", "x.gto"]).unwrap_err();
        assert!(err.contains("max_iterations"), "{err}");
        let err = parse_args(&["--", "spot.json", "10", "0.2", "--save", "x.gto"]).unwrap_err();
        assert!(err.contains("too many positional arguments"), "{err}");
        // A single-dash path was already positional and stays that way.
        let o = parse_args(&["-spot.json"]).unwrap();
        assert_eq!(o.mode, Mode::Config("-spot.json".into()));
    }

    #[test]
    fn target_must_be_finite_and_non_negative() {
        for bad in ["nan", "NaN", "inf", "-inf", "-0.1", "-1"] {
            let err = parse_args(&["spot.json", "10", bad]).unwrap_err();
            assert!(err.contains("target_exploit_pct"), "{bad}: {err}");
            assert!(err.contains("finite"), "{bad}: {err}");
        }
        // 0 is the established "never stop early" value.
        assert_eq!(
            parse_args(&["spot.json", "10", "0"])
                .unwrap()
                .target_exploit_pct,
            0.0
        );
        assert_eq!(
            parse_args(&["spot.json", "10", "1e6"])
                .unwrap()
                .target_exploit_pct,
            1e6
        );
    }

    #[test]
    fn iteration_overflow_names_the_limit() {
        let err = parse_args(&["spot.json", "4294967296"]).unwrap_err();
        assert!(err.contains("too large"), "{err}");
        assert!(err.contains(&u32::MAX.to_string()), "{err}");
        let err = parse_args(&["resume", "base.gto", "4294967296"]).unwrap_err();
        assert!(err.contains("iteration delta"), "{err}");
    }

    #[test]
    fn too_many_positionals_are_rejected() {
        let err = parse_args(&["spot.json", "10", "0.3", "extra"]).unwrap_err();
        assert!(err.contains("too many positional arguments"), "{err}");
        let err = parse_args(&["resume", "base.gto", "10", "0.3", "extra"]).unwrap_err();
        assert!(err.contains("too many positional arguments"), "{err}");
    }

    #[test]
    fn unknown_option_is_rejected() {
        let err = parse_args(&["spot.json", "--foo"]).unwrap_err();
        assert!(err.contains("unknown option --foo"), "{err}");
        // A bare `--load` is an unknown option, not a path to solve.
        let err = parse_args(&["--load", "base.gto"]).unwrap_err();
        assert!(err.contains("unknown option --load"), "{err}");
    }

    #[test]
    fn missing_paths_are_rejected() {
        let err = parse_args(&["--save", "out.gto"]).unwrap_err();
        assert!(err.contains("missing a spot config or save path"), "{err}");
        let err = parse_args(&["resume"]).unwrap_err();
        assert!(err.contains("resume needs a save path"), "{err}");
    }

    #[test]
    fn bad_numbers_name_the_positional() {
        let err = parse_args(&["spot.json", "many"]).unwrap_err();
        assert!(err.contains("max_iterations"), "{err}");
        let err = parse_args(&["spot.json", "10", "soon"]).unwrap_err();
        assert!(err.contains("target_exploit_pct"), "{err}");
        let err = parse_args(&["resume", "base.gto", "many"]).unwrap_err();
        assert!(err.contains("iteration delta"), "{err}");
    }

    fn strs(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn batch_args_validate_iterations_and_target() {
        let ok = parse_batch_args(&strs(&["spot.json", "Th9h2c"])).unwrap();
        assert_eq!((ok.max_iterations, ok.target), (300, 0.3));
        let ok = parse_batch_args(&strs(&["spot.json", "Th9h2c", "50", "0"])).unwrap();
        assert_eq!((ok.max_iterations, ok.target), (50, 0.0));
        assert!(parse_batch_args(&strs(&["spot.json", "Th9h2c", "0"]))
            .unwrap_err()
            .contains("max_iterations must be at least 1"));
        assert!(parse_batch_args(&strs(&["spot.json", "Th9h2c", "bad"]))
            .unwrap_err()
            .contains("max_iterations"));
        for bad in ["nan", "inf", "-0.5", "soon"] {
            assert!(
                parse_batch_args(&strs(&["spot.json", "Th9h2c", "10", bad]))
                    .unwrap_err()
                    .contains("target_exploit_pct"),
                "{bad}"
            );
        }
        assert!(
            parse_batch_args(&strs(&["spot.json", "Th9h2c", "10", "0.3", "extra"]))
                .unwrap_err()
                .contains("too many positional arguments")
        );
    }

    #[test]
    fn realization_args_validate_iterations_and_target() {
        let ok = parse_realization_args(&strs(&["spot.json", "Th9h2c"])).unwrap();
        assert_eq!(
            (ok.max_iterations, ok.target, ok.out_path.as_str()),
            (1000, 0.3, "realization_obs.jsonl")
        );
        let ok = parse_realization_args(&strs(&["spot.json", "Th9h2c", "200", "0.5", "o.jsonl"]))
            .unwrap();
        assert_eq!(
            (ok.max_iterations, ok.target, ok.out_path.as_str()),
            (200, 0.5, "o.jsonl")
        );
        assert!(parse_realization_args(&strs(&["spot.json", "Th9h2c", "0"]))
            .unwrap_err()
            .contains("max_iterations must be at least 1"));
        assert!(
            parse_realization_args(&strs(&["spot.json", "Th9h2c", "10", "nan"]))
                .unwrap_err()
                .contains("target_exploit_pct")
        );
        assert!(parse_realization_args(&strs(&[
            "spot.json",
            "Th9h2c",
            "10",
            "0.3",
            "o.jsonl",
            "extra"
        ]))
        .unwrap_err()
        .contains("too many positional arguments"));
    }

    #[test]
    fn resume_locks_restarts_past_warm_clock_and_accepts_earlier() {
        let cfg: SpotConfig = serde_json::from_str(
            r#"{
              "board": "QcJc9c3d2d",
              "range_oop": "AcKc,8h7h",
              "range_ip": "QdQh",
              "tree": {
                "starting_pot": 100.0,
                "effective_stack": 100.0,
                "oop": [{}, {}, {"bet": [{"PotPct": 100}], "raise": [], "donk": []}],
                "ip": [{}, {}, {"bet": [], "raise": [], "donk": []}]
              }
            }"#,
        )
        .unwrap();
        let spot = Arc::new(Spot::new(cfg).unwrap());
        let mut solver = Solver::new(spot);
        for _ in 0..5 {
            solver.iterate();
        }
        solver
            .lock_node(&[], solver::LockMode::Freeze, "root".into())
            .unwrap();
        assert!(solver.locks_moved());
        resume_locks(&mut solver);
        assert!(!solver.locks_moved());
        assert_eq!(solver.iteration, 5);

        while solver.iteration <= solver::warm::WARM_CLOCK + 5 {
            solver.iterate();
        }
        solver.unlock_node(&[]).unwrap();
        assert!(solver.locks_moved());
        resume_locks(&mut solver);
        assert!(!solver.locks_moved());
        assert_eq!(solver.iteration, solver::warm::WARM_CLOCK);
    }
}
