//! Two-player postflop solves on an Apple silicon GPU (`solver::metal`), for
//! builds with the `metal` feature: Solve Postflop, reports, size comparisons,
//! My Hands and WHY. Preflop, more than two players and SHARE SOLVES stay on
//! the CPU.
//!
//! Whether a solve goes to the GPU is decided here, by the size of its tree
//! and the memory free at the time; `SOLVER_GPU=0` keeps every solve on the
//! CPU. Whatever the GPU does not cover goes on, or starts, on the CPU.

use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};

use solver::{
    check_plan::{CheckPlan, CopyPace},
    metal::{budget, copy_to_come, not_covered, worthwhile, MetalSolver},
    Solver,
};

use crate::{
    end_sweep, finish_level, lock_unpoisoned, measure_at_stop, rate, record_last_measurement,
    restart_for_locks, solve_in_full, AppState, HistoryPoint, SolveRequest,
};

fn enabled() -> bool {
    std::env::var("SOLVER_GPU").as_deref() != Ok("0")
}

/// GPU memory (MB) a solve of this tree may use, when it would run there: what
/// the CPU's copy, in the same memory, leaves of it.
pub(crate) fn plan_mb(solver: &Solver) -> Option<u64> {
    let spot = &solver.spot;
    let there = enabled() && worthwhile(spot) && not_covered(spot).is_none();
    let room = budget().filter(|_| there)?;
    let room = room.saturating_sub(copy_to_come(solver));
    (spot.vram_estimate_bytes() <= room).then_some(room / 1_000_000)
}

/// Run a solve on the GPU. False when the CPU has to run it, or the rest of
/// it: the solver then holds a finished round to go on from.
pub(crate) fn solve(
    solver: &Arc<Mutex<Solver>>,
    stop: &Arc<AtomicBool>,
    lock_gen: &AtomicU64,
    app: &Arc<AppState>,
    req: &SolveRequest,
    base: u32,
) -> bool {
    // small trees are the CPU's, and so is all on a Mac without a GPU for this:
    // nothing to tell the user
    if !enabled() || budget().is_none() || !worthwhile(&lock_unpoisoned(solver).spot) {
        return false;
    }
    match solve_loop(solver, stop, lock_gen, app, req, base) {
        Ok(()) => true,
        Err(why) => {
            let round = lock_unpoisoned(solver).iteration;
            println!("solving on the CPU from round {round}: {why}");
            let mut st = lock_unpoisoned(&app.status);
            st.gpu = false;
            st.gpu_note = format!("Solving on the CPU: {why}");
            st.iteration = round;
            st.history.retain(|h| h.iteration <= round);
            if round == 0 {
                // (a new trust level emptied the averages that Browse reads)
                st.shown_pct = None;
            }
            false
        }
    }
}

/// `gpu_solve_inner` of the CUDA build for this engine. A change of the locks
/// builds the GPU's solver anew from the CPU's.
fn solve_loop(
    solver: &Arc<Mutex<Solver>>,
    stop: &Arc<AtomicBool>,
    lock_gen: &AtomicU64,
    app: &Arc<AppState>,
    req: &SolveRequest,
    mut base: u32,
) -> Result<(), String> {
    let _card = crate::card::take(stop, || {});
    let start = Instant::now();
    let mut seen_gen = lock_gen.load(Ordering::Relaxed);
    let (mut gpu, mut epoch, pot) = {
        let mut s = lock_unpoisoned(solver);
        let pot = s.spot.tree.config.starting_pot;
        let mut gpu = MetalSolver::for_solve(&s)?;
        if s.iteration > solver::warm::WARM_CLOCK && s.locks_moved() {
            let pct = gpu.exploitability(&s)? / pot * 100.0;
            if restart_for_locks(&mut s, pct, req.target_exploit_pct) {
                base = s.iteration;
                drop(gpu);
                gpu = MetalSolver::for_solve(&s)?;
            }
        } else if !stop.load(Ordering::Relaxed) {
            // (too young for a restart)
            s.accept_locks();
        }
        // (before the first copy comes back)
        solve_in_full(&mut s, app);
        (gpu, s.average_epoch, pot)
    };
    lock_unpoisoned(&app.status).gpu = true;
    println!(
        "solving on the GPU (Metal), {:.1} GB",
        gpu.bytes() as f64 / 1e9
    );

    let mut level_start = Instant::now();
    let mut plan = CheckPlan::postflop(base, req.target_exploit_pct).every(base, req.check_every);
    let mut copies = CopyPace::new();
    loop {
        // locks that changed come before STOP: the accuracy on show for a
        // stopped solve is that of the spot with them
        let stopping = stop.load(Ordering::Relaxed);
        let mut restarted = false;
        let gen = lock_gen.load(Ordering::Relaxed);
        if gen != seen_gen {
            seen_gen = gen;
            let mut s = lock_unpoisoned(solver);
            let emptied = s.average_epoch != epoch;
            gpu.sync_to_cpu(&mut s)?;
            if emptied {
                // a new trust level had emptied the CPU's averages: those that
                // came back are from before it
                s.restart_averages_again();
            }
            if let Some(why) = MetalSolver::unsupported(&s) {
                return Err(why.into());
            }
            // (a solve that stops here keeps what it has learned: the next
            // SOLVE restarts it, as on the processor)
            if s.locks_moved() && !stopping {
                let rounds = s.iteration;
                s.restart_after_locks(rounds);
            }
            drop(gpu);
            gpu = MetalSolver::for_solve(&s)?;
            if s.average_epoch != epoch || gpu.iteration < base {
                epoch = s.average_epoch;
                base = gpu.iteration;
                plan.restart(base);
                copies = CopyPace::new();
                level_start = Instant::now();
                let mut st = lock_unpoisoned(&app.status);
                st.history.clear();
                st.shown_pct = None;
                restarted = true;
            } else if stopping {
                // an accuracy measured in this very round is without the locks
                let mut st = lock_unpoisoned(&app.status);
                st.history.pop_if(|h| h.iteration == gpu.iteration);
            }
        }
        // a warm start has no strategy to show before its first round, nor has
        // a solve whose averages were just restarted
        let bare = restarted || (base == solver::warm::WARM_CLOCK && gpu.iteration == base);
        if stopping && !bare {
            let mut s = lock_unpoisoned(solver);
            // the number shown for a stopped solve belongs to what it leaves
            let last = if measure_at_stop(app, gpu.iteration) {
                Some((gpu.iteration, gpu.exploitability(&s)?))
            } else {
                None
            };
            gpu.sync_to_cpu(&mut s)?;
            s.ensure_symmetric();
            drop(s);
            end_sweep(app);
            let mut st = lock_unpoisoned(&app.status);
            if let Some((it, e)) = last {
                record_last_measurement(&mut st, it, e, pot, start.elapsed().as_secs_f64());
            }
            st.state = "stopped".to_string();
            return Ok(());
        }
        gpu.iterate()?;
        let it = gpu.iteration;
        let run_it = it.saturating_sub(base);
        if plan.due(it) || run_it >= req.max_iterations {
            let mut s = lock_unpoisoned(solver);
            // locks or a trust level that changed meanwhile come first
            if lock_gen.load(Ordering::Relaxed) != seen_gen
                || s.locks_moved()
                || s.average_epoch != epoch
            {
                continue;
            }
            let e = gpu.exploitability(&s)?;
            let pct = e / pot * 100.0;
            plan.measured(it, pct);
            copies.measured(pct);
            let finished = pct <= req.target_exploit_pct || run_it >= req.max_iterations;
            if finished {
                gpu.sync_to_cpu(&mut s)?;
                let readout = s.trust_readout().ok();
                let seconds = level_start.elapsed().as_secs_f64();
                if finish_level(&mut s, app, readout, run_it, seconds) {
                    let why = MetalSolver::unsupported(&s);
                    return Err(why.unwrap_or("the next trust level").into());
                }
                s.ensure_symmetric();
            }
            // (the solver is held until the end is on show: the next lock
            // finds a solve that is over)
            let mut st = lock_unpoisoned(&app.status);
            st.iteration = it;
            st.exploit_chips = e;
            st.exploit_pct = pct;
            st.elapsed_secs = start.elapsed().as_secs_f64();
            st.iters_per_sec = rate(run_it, level_start);
            st.history.push(HistoryPoint::now(it, pct));
            if finished {
                st.shown_pct = Some(pct);
                st.state = "done".to_string();
                return Ok(());
            }
        } else {
            let mut copied = false;
            if copies.due_to_read() {
                gpu.synchronize()?;
                let mut s = lock_unpoisoned(solver);
                // (as above)
                if lock_gen.load(Ordering::Relaxed) == seen_gen && s.average_epoch == epoch {
                    copies.copied(|| gpu.sync_to_cpu(&mut s))?;
                    copied = true;
                }
            }
            let mut st = lock_unpoisoned(&app.status);
            if copied {
                st.shown_pct = st.history.last().map(|h| h.exploit_pct);
            }
            st.iteration = it;
            st.elapsed_secs = start.elapsed().as_secs_f64();
            st.iters_per_sec = rate(run_it, level_start);
        }
    }
}

/// `report_solve_inner` on the GPU: (rounds, accuracy in % of the pot or -1
/// when stopped, engine). None when the CPU has to solve it; the solver is as
/// it was then.
pub(crate) fn report_solve(
    solver: &mut Solver,
    max_iterations: u32,
    target: f64,
    stop: &AtomicBool,
    seen: &dyn Fn(u32, f64),
) -> Option<(u32, f64, &'static str)> {
    if !enabled()
        || budget().is_none()
        || !worthwhile(&solver.spot)
        || MetalSolver::unsupported(solver).is_some()
    {
        return None;
    }
    let mut run = || -> Result<(u32, f64), String> {
        let mut gpu = MetalSolver::for_solve(solver)?;
        let pot = solver.spot.tree.config.starting_pot;
        let base = gpu.iteration;
        let pct = loop {
            if stop.load(Ordering::Relaxed) {
                break -1.0;
            }
            gpu.iterate()?;
            let it = gpu.iteration - base;
            if it.is_multiple_of(20) || it >= max_iterations {
                let pct = gpu.exploitability(solver)? / pot * 100.0;
                seen(it, pct);
                if pct <= target || it >= max_iterations {
                    break pct;
                }
            }
        };
        gpu.sync_to_cpu(solver)?;
        solver.accept_locks();
        Ok((gpu.iteration, pct))
    };
    match run() {
        Ok((rounds, pct)) => Some((rounds, pct, "gpu")),
        Err(why) => {
            println!(
                "report: no GPU solve of {} ({why}); solving on CPU",
                solver.spot.config.board
            );
            None
        }
    }
}
