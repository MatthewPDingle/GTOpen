//! Flop reports of three-player spots: the three steps of a flop (set up,
//! solve, read) on the three-player solver. The run itself, the queue, the
//! files and STOP are the two-player reports' (`report_launch`).

use std::time::Instant;

use solver::{multiway::MwSolver, store::Storage};

use super::*;
use crate::multiway_api::{board_spot, MwSpotRequest};

/// `BoardReady` of a three-player flop.
pub(crate) struct Ready<'a> {
    // before `_room`: the memory is free before the claim on it is
    solver: MwSolver,
    /// There is memory here for the card's answer in full numbers.
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    full: bool,
    seconds: f64,
    _room: Option<pipeline::Claim<'a>>,
}

/// `BoardPlayed` of a three-player flop.
pub(crate) struct Played<'a> {
    solver: MwSolver,
    iterations: u32,
    exploit_pct: f64,
    engine: &'static str,
    seconds: f64,
    _room: Option<pipeline::Claim<'a>>,
}

pub(crate) fn set_up<'a>(
    job: &BoardJob<'a>,
    spot: &MwSpotRequest,
    board: &str,
) -> Result<Ready<'a>, BoardErr> {
    if job.stop.load(Ordering::Relaxed) {
        return Err(BoardErr::Stopped);
    }
    let cap_mb = job.cap_mb;
    let built = board_spot(spot, board).map_err(|e| BoardErr::Failed(format!("{board}: {e}")))?;
    let mb = |storage| built.arena_bytes(storage) as f64 / 1e6;
    // 16-bit numbers, as every three-player solve
    let storage = Storage::Compressed;
    let arena_mb = mb(storage);
    if arena_mb > cap_mb {
        return Err(BoardErr::Failed(format!(
            "{board}: tree too large ({arena_mb:.0} MB of solver data, cap {cap_mb:.0} MB); \
             reduce bet sizes or set SOLVER_MEM_MB to override"
        )));
    }
    // the tree, and about as much again for the lists the card walks it by
    let tree_mb = 2.0 * built.tree.bytes() as f64 / 1e6;
    let in_full = mb(Storage::F32) + tree_mb;
    let full = in_full <= cap_mb;
    let room = job.batch.map(|(room, _)| {
        let need = if full { in_full } else { arena_mb + tree_mb };
        room.claim(need, cap_mb)
    });
    let t0 = Instant::now();
    Ok(Ready {
        solver: MwSolver::new(Arc::new(built), storage),
        full,
        seconds: t0.elapsed().as_secs_f64(),
        _room: room,
    })
}

pub(crate) fn play<'a>(job: &BoardJob<'a>, ready: Ready<'a>) -> Result<Played<'a>, BoardErr> {
    let Ready {
        solver,
        full,
        seconds,
        _room,
    } = ready;
    let t0 = Instant::now();
    let (solver, exploit_pct, engine) = solve(job, solver, full)?;
    Ok(Played {
        iterations: solver.iteration,
        solver,
        exploit_pct,
        engine,
        seconds: seconds + t0.elapsed().as_secs_f64(),
        _room,
    })
}

/// On the card when there is one that takes it, else on the processor.
#[cfg_attr(not(feature = "card"), allow(unused_variables))]
fn solve(
    job: &BoardJob,
    mut solver: MwSolver,
    full: bool,
) -> Result<(MwSolver, f64, &'static str), BoardErr> {
    #[cfg(feature = "card")]
    if gpu_enabled() {
        let spot = solver.spot.clone();
        match on_card(job, solver, full) {
            Ok(Some((solver, pct))) => return Ok((solver, pct, "gpu")),
            Ok(None) => return Err(BoardErr::Stopped),
            // said aloud, as for two players: a report on the processor is slow
            Err(e) => println!(
                "report: no GPU solve of {} ({e}); solving on CPU",
                spot.config.board
            ),
        }
        // from the beginning: what the card had is lost
        solver = MwSolver::new(spot, Storage::Compressed);
    }
    #[cfg(all(feature = "metal", target_os = "macos", not(feature = "card")))]
    if crate::metal::tries_three(&solver.spot) {
        match on_metal(job, &mut solver) {
            Ok(Some(pct)) => return Ok((solver, pct, "gpu")),
            Ok(None) => return Err(BoardErr::Stopped),
            Err(e) => println!(
                "report: no GPU solve of {} ({e}); solving on CPU",
                solver.spot.config.board
            ),
        }
    }
    // a round of a big flop takes many seconds: STOP does not wait for its end
    let quit = || job.stop.load(Ordering::Relaxed);
    loop {
        if quit() || !solver.iterate_until(&quit) {
            return Err(BoardErr::Stopped);
        }
        let it = solver.iteration;
        if due(job, it) {
            let Some(seen) = solver.progress_until(0.0, &quit) else {
                return Err(BoardErr::Stopped);
            };
            if ends(job, it, seen.exploit_pct_pot) {
                return Ok((solver, seen.exploit_pct_pot, "cpu"));
            }
        }
    }
}

/// Why an AMD card does not solve three players, where that is so.
pub(crate) fn refused() -> Option<String> {
    #[cfg(feature = "card")]
    if gpu_enabled() {
        return solver::device::refused_three();
    }
    None
}

/// Whether the accuracy is measured after round `it`: every 20 rounds, as in
/// the two-player reports.
fn due(job: &BoardJob, it: u32) -> bool {
    it.is_multiple_of(20) || it >= job.max_iterations
}

/// Whether the solve ends after round `it`, at `pct` of the pot.
fn ends(job: &BoardJob, it: u32, pct: f64) -> bool {
    pct <= job.target || it >= job.max_iterations
}

/// `None`: stopped by the user.
#[cfg(feature = "card")]
fn on_card(
    job: &BoardJob,
    solver: MwSolver,
    full: bool,
) -> Result<Option<(MwSolver, f64)>, String> {
    use solver::multiway::gpu::{MwGpuOptions, MwGpuSolver, SmallNumbers};
    solver::gpu::ensure_cuda()?;
    // (asked first: nothing is planned for a card that is not used)
    solver::device::refused_three().map_or(Ok(()), Err)?;
    let options = MwGpuOptions {
        // the answer comes back in the card's numbers
        storage: (!full).then_some(Storage::Compressed),
        // only a cap set by hand: without one the solver reads the card itself
        budget_bytes: gpu_manual_mb().map(|mb| mb.saturating_mul(1_000_000)),
        // what does not fit otherwise is solved in smaller numbers, as in Browse
        small: SmallNumbers::ToFit,
        ..Default::default()
    };
    let mut gpu = MwGpuSolver::from_solver_with(&solver, &options)?;
    // the answer comes back into a solver of its own, and `set_up` claimed
    // room for one
    drop(solver);
    // STOP is heard between rounds, and within a long round or check
    let quit = || job.stop.load(Ordering::Relaxed);
    loop {
        if quit() || !gpu.iterate_until(&quit)? {
            return Ok(None);
        }
        let it = gpu.iteration;
        if due(job, it) {
            let Some(seen) = gpu.progress_until(0.0, Some(&quit))? else {
                return Ok(None);
            };
            if ends(job, it, seen.exploit_pct_pot) {
                return Ok(Some((gpu.to_cpu()?, seen.exploit_pct_pot)));
            }
        }
    }
}

pub(crate) fn read(job: &BoardJob, board: &str, played: Played) -> Result<BoardSolve, BoardErr> {
    let t0 = Instant::now();
    let mut solver = played.solver;
    solver.ensure_symmetric();
    let lines = solver.report_lines();
    let lines_seconds = t0.elapsed().as_secs_f64();
    if let Some(dir) = job.lines_dir {
        write_lines(dir, board, &lines)?;
    }
    let root = lines.get("");
    Ok(BoardSolve {
        iterations: played.iterations,
        exploit_pct: played.exploit_pct,
        adapt_exploit_pct: None,
        engine: played.engine,
        seconds: played.seconds + t0.elapsed().as_secs_f64(),
        lines_seconds,
        n_lines: lines.len(),
        why_seconds: 0.0,
        players: root.map_or(Vec::new(), |r| {
            let row = |p: &solver::report::PlayerStat| serde_json::json!({"ev": p.ev, "eq": p.eq, "eqr": p.eqr});
            r.players.iter().map(row).collect()
        }),
        root: root.map(|r| {
            serde_json::json!({
                "actor": r.actor, "actions": r.actions, "kinds": r.kinds, "freqs": r.freqs,
            })
        }),
        vs_check: serde_json::Value::Null,
        villain_lock: serde_json::Value::Null,
    })
}

/// `on_card` on a Mac's GPU: the accuracy of what `solver` then holds. After an
/// `Err` it is as it was.
#[cfg(all(feature = "metal", target_os = "macos", not(feature = "card")))]
fn on_metal(job: &BoardJob, solver: &mut MwSolver) -> Result<Option<f64>, String> {
    let quit = || job.stop.load(Ordering::Relaxed);
    let mut gpu = solver::metal::three::MwMetalSolver::for_solve(solver)?;
    while gpu.iterate_until(&quit)? {
        let it = gpu.iteration;
        if due(job, it) {
            let Some(seen) = gpu.progress_until(0.0, &quit)? else {
                return Ok(None);
            };
            if ends(job, it, seen.exploit_pct_pot) {
                gpu.sync_to_cpu(solver)?;
                return Ok(Some(seen.exploit_pct_pot));
            }
        }
    }
    Ok(None)
}
