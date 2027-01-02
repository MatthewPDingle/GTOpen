//! Preflop Lab solves on an Apple silicon GPU (`solver::metal::preflop`), for
//! builds with the `metal` feature. The solve worker in main.rs tries this
//! first and runs on the CPU what it leaves: games too small to gain, games
//! that do not fit into the memory free at the time, and the rest of a solve
//! whose GPU failed. `SOLVER_GPU=0` keeps every solve on the CPU.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};

use solver::{
    check_plan::{CheckPlan, CopyPace},
    metal::{
        budget,
        preflop::{copy_to_come, most, need_of, policy_bytes, refused, worthwhile, MetalPreflop},
    },
    preflop::{
        rnr::PfTrustReadout, sample_steps::SampleSteps, PreflopConfig, PreflopSolver, TreeEstimate,
        REFRESH_EVERY, REFRESH_EVERY_APART,
    },
};

use crate::{
    lock_unpoisoned, metal::enabled, pf_engine_plan_on, pf_finish_preflop, pf_preview_due,
    pf_publish_gpu_snapshot, pf_restart_for_locks, pf_take_card, pf_yield_to_waiters, PfCard,
    PfEnd, PfEnginePlan, PfSize, PfSolveRequest, PreflopStatus,
};

/// What a game takes here and where it solves, as main.rs has it for the other
/// builds.
impl PfSize {
    pub(crate) fn of(s: &PreflopSolver) -> Self {
        let est = solver::preflop::estimate_tree(&s.cfg).ok();
        let need = est.as_ref().map(|est| tree_mb(&s.cfg, est));
        PfSize {
            arena_mb: s.arena_mb(),
            nodes: s.nodes.len(),
            gpu_tree_mb: need.unwrap_or(f64::INFINITY),
            gpu_policy_mb: policy_mb(s),
            gpu_large_tree_mb: f64::INFINITY, // this engine has no such mode
            gpu_large_policy_mb: 0.0,
            copy_mb: copy_to_come(s) as f64 / 1e6,
            cpu_only: too_small(s.nodes.len(), s.n).or_else(|| refused(est.as_ref()?)),
        }
    }

    /// The same for a game that is not built yet.
    pub(crate) fn before(cfg: &PreflopConfig, est: &TreeEstimate) -> Self {
        PfSize {
            arena_mb: est.arena_len as f64 * 8.0 / 1e6,
            nodes: est.nodes as usize,
            gpu_tree_mb: tree_mb(cfg, est),
            gpu_policy_mb: 0.0,
            gpu_large_tree_mb: f64::INFINITY,
            gpu_large_policy_mb: 0.0,
            copy_mb: est.arena_len as f64 * 8.0 / 1e6,
            cpu_only: too_small(est.nodes as usize, cfg.positions.len()).or_else(|| refused(est)),
        }
    }

    /// Where it will solve, from the memory free right now. The GPU works in
    /// the computer's own memory: what of the CPU's copy of the game is still to
    /// come goes in there too.
    pub(crate) fn plan(&self) -> PfEnginePlan {
        let (card, cpu) = match (budget().zip(most()), self.cpu_only) {
            _ if !enabled() => (PfCard::Off, None),
            (None, _) => (
                PfCard::Missing,
                Some(("none", "no Apple silicon GPU found")),
            ),
            (_, Some(why)) => (PfCard::Missing, Some(("unused", why))),
            (Some((room, most)), None) => {
                let card = PfCard::Ready {
                    budget_mb: room.saturating_sub((self.copy_mb * 1e6) as u64) / 1_000_000,
                    total_mb: most / 1_000_000,
                };
                (card, None)
            }
        };
        let need = self.gpu_tree_mb + self.gpu_policy_mb;
        let large = self.gpu_large_tree_mb + self.gpu_large_policy_mb;
        let mut plan = pf_engine_plan_on(&card, self.arena_mb, self.nodes, need, large);
        plan.shared = true;
        if let Some((card, why)) = cpu {
            plan.card = card;
            plan.reason = why.into();
        }
        if plan.engine == "gpu" {
            // the RAM a card's solve takes for its copies is not needed here,
            // what the GPU works in is
            plan.ram_mb += need - self.arena_mb;
        }
        plan
    }
}

/// Why the CPU solves a game however much memory is free, if it does.
fn too_small(nodes: usize, seats: usize) -> Option<&'static str> {
    (!worthwhile(nodes, seats)).then_some("the GPU is no faster for a game this small")
}

/// What the GPU takes for a game's tree (MB).
fn tree_mb(cfg: &PreflopConfig, est: &TreeEstimate) -> f64 {
    if est.truncated {
        return f64::INFINITY; // nobody has counted all of it
    }
    need_of(cfg, est) as f64 / 1e6
}

/// And for the models, locks and trust dial of it.
pub(crate) fn policy_mb(s: &PreflopSolver) -> f64 {
    policy_bytes(s) as f64 / 1e6
}

/// Run a solve that began at round `start` on the GPU. False when the CPU has
/// to run it, or the rest of it: the solver then holds a finished round to go
/// on from. `weigh_locks`: the first thing it does is a check, as the worker's
/// loop says. `steps`: the sample deals its rounds learn on, as on a card (None:
/// all of them); the CPU goes on with what the checks have made of them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn solve(
    solver: &Mutex<PreflopSolver>,
    status: &Mutex<PreflopStatus>,
    stop: &Arc<AtomicBool>,
    abandon: &AtomicBool,
    req: &PfSolveRequest,
    start: &mut u32,
    plan: &mut CheckPlan,
    weigh_locks: &mut bool,
    steps: Option<&mut SampleSteps>,
) -> bool {
    {
        let s = lock_unpoisoned(solver);
        let mut st = lock_unpoisoned(status);
        st.gpu = false;
        st.gpu_note.clear();
        // nothing to tell: the page has said where such a game solves
        if !enabled() || too_small(s.nodes.len(), s.n).is_some() {
            return false;
        }
    }
    let card = pf_take_card(stop, status);
    let ended = solve_loop(
        solver,
        status,
        stop,
        abandon,
        req,
        start,
        plan,
        weigh_locks,
        steps,
    );
    // both engines go through the tables: they are in memory from now on
    if let Some(size) = &mut lock_unpoisoned(status).size {
        size.copy_mb = 0.0;
    }
    let Err(why) = ended else {
        return true;
    };
    drop(card);
    let round = {
        let mut s = lock_unpoisoned(solver);
        s.leaf_refresh_every(REFRESH_EVERY);
        s.iteration
    };
    println!("preflop: solving on the CPU from round {round} ({why})");
    let mut st = lock_unpoisoned(status);
    st.gpu_note = if st.gpu {
        st.run.new_pace(*start);
        format!("The GPU failed, so the CPU went on from round {round} ({why}).")
    } else {
        // the plan's plain reason when it saw this coming
        let seen = st.size.map(|size| size.plan());
        let seen = seen.filter(|plan| plan.engine == "cpu");
        format!(
            "Solving on the CPU: {}.",
            seen.map_or(why, |plan| plan.reason)
        )
    };
    st.gpu = false;
    (st.iteration, st.published_iteration) = (round, round);
    false
}

/// The worker's loop in main.rs for this engine. The solver keeps the last
/// strategies copied into it, for whoever browses, and to go on from should
/// the GPU fail: they are never much older than a second.
#[allow(clippy::too_many_arguments)]
fn solve_loop(
    solver: &Mutex<PreflopSolver>,
    status: &Mutex<PreflopStatus>,
    stop: &AtomicBool,
    abandon: &AtomicBool,
    req: &PfSolveRequest,
    start: &mut u32,
    plan: &mut CheckPlan,
    weigh_locks: &mut bool,
    steps: Option<&mut SampleSteps>,
) -> Result<(), String> {
    let (mut gpu, mut round) = {
        let mut s = lock_unpoisoned(solver);
        #[cfg(test)]
        if crate::metal_preflop_tests::full(status) {
            MetalPreflop::with_budget(&s, 1_000_000)?;
        }
        let gpu = MetalPreflop::for_solve(&s)?;
        if !gpu.runs_the_nets(&s) {
            s.leaf_refresh_every(REFRESH_EVERY_APART);
        }
        (gpu, s.iteration)
    };
    lock_unpoisoned(status).gpu = true;
    println!(
        "preflop: solving on the GPU (Metal), {:.2} GB",
        gpu.bytes() as f64 / 1e9
    );
    // rounds learn on a share of the sample deals and checks read all of them
    let mut steps = steps.filter(|_| gpu.reads_samples());
    if let Some(steps) = &steps {
        gpu.learn_on(steps.samples())?;
    }
    let max = req.iterations.max(1);
    let mut copies = CopyPace::new();
    // whether the solver has the strategies the GPU is at
    let mut copied = true;
    loop {
        pf_yield_to_waiters();
        #[cfg(test)]
        if crate::metal_preflop_tests::breaks(status, round) {
            gpu.fail("a test");
        }
        let stopping = stop.load(Ordering::Relaxed);
        // no last check when the session goes away or nothing is solved yet
        if stopping && (abandon.load(Ordering::Relaxed) || round == 0) {
            let mut s = lock_unpoisoned(solver);
            if !copied {
                pf_publish_gpu_snapshot(&mut s, status, round, |s| gpu.sync_to_cpu(s))?;
            }
            gpu.leaf_settle(&mut s);
            pf_finish_preflop(&mut s, status, "stopped", PfEnd::Interrupted, None);
            return Ok(());
        }
        if !stopping && !*weigh_locks {
            copied = false;
            let whole = gpu.try_iterate(&mut round, Some(stop))?;
            if whole {
                let mut s = lock_unpoisoned(solver);
                s.accept_locks();
                if gpu.refresh_leaves(&mut s, round)? {
                    lock_unpoisoned(status).published_iteration = round;
                    copied = true;
                }
            }
            if stop.load(Ordering::Relaxed) {
                if !whole {
                    // the strategies have moved and the count has not
                    lock_unpoisoned(solver).leaf_mark_moved();
                }
                continue;
            }
            let done = round - *start;
            if !plan.due(round) && done < max {
                if copied {
                    copies.fresh();
                } else if copies.due() || pf_preview_due(done, req.early_preview, &copies) {
                    gpu.synchronize()?;
                    let mut s = lock_unpoisoned(solver);
                    copies.copied(|| {
                        pf_publish_gpu_snapshot(&mut s, status, round, |s| gpu.sync_to_cpu(s))
                    })?;
                    copied = true;
                }
                let mut st = lock_unpoisoned(status);
                st.iteration = round;
                st.round_at = Some(Instant::now());
                st.phase = "iterating".into();
                if copied {
                    st.preview_note.clear();
                }
                continue;
            }
        }
        {
            let mut st = lock_unpoisoned(status);
            st.iteration = round;
            st.round_at = Some(Instant::now());
            st.phase = if stopping { "final_check" } else { "measuring" }.into();
        }
        if !copied {
            let mut s = lock_unpoisoned(solver);
            pf_publish_gpu_snapshot(&mut s, status, round, |s| gpu.sync_to_cpu(s))?;
            copied = true;
        }
        copies.fresh();
        let Some((gaps, evs, trust_readout)) = check(&mut gpu, solver, abandon)? else {
            stop.store(true, Ordering::Relaxed);
            continue;
        };
        // a STOP that came during the check: this was the last one
        let stopping = stopping || stop.load(Ordering::Relaxed);
        let mut s = lock_unpoisoned(solver);
        // only the seats that learn count (see the loop in main.rs)
        let live = s.live_seats();
        let counted = gaps.iter().zip(&live).filter(|(_, live)| **live);
        let total: f64 = counted.map(|(gap, _)| gap).sum();
        if let Some(steps) = &mut steps {
            let want = steps.measured(round, total);
            if want != gpu.learning_samples() {
                gpu.learn_on(want)?;
                println!("preflop: learning on {want} of 1024 samples a pass from round {round} (gap {total:.5})");
            }
        }
        // (a STOP here leaves the question to the next solve)
        if *weigh_locks && !stopping {
            *weigh_locks = false;
            if pf_restart_for_locks(&mut s, total, req.target_gap).is_some() {
                round = s.iteration;
                *start = round;
                plan.restart(round);
                lock_unpoisoned(status).invalidate_accuracy(round);
                // (the old one's memory first)
                drop(gpu);
                gpu = MetalPreflop::for_solve(&s)?;
                if let Some(steps) = &mut steps {
                    steps.restart();
                    gpu.learn_on(steps.samples())?;
                }
            }
            continue;
        }
        plan.measured(round, total);
        let done = round - *start;
        let moved = {
            let mut st = lock_unpoisoned(status);
            st.phase = "iterating".into();
            st.accuracy_iteration = Some(round);
            if let Some(steps) = steps.as_deref() {
                st.run.learns_on(steps, true);
                st.sample_steps = Some(steps.clone());
            }
            st.checks.push((round, total, Instant::now()));
            st.preview_note.clear();
            st.gaps = gaps;
            st.gap_total = total;
            st.evs = evs;
            st.trust_readout = trust_readout;
            st.locks.locks_moved
        };
        let (reason, end) = if stopping && done == 0 && moved {
            s.defer_lock_check();
            ("stopped", PfEnd::Stopped)
        } else if total < req.target_gap {
            ("target_reached", PfEnd::Done)
        } else if done >= max {
            ("iteration_limit", PfEnd::Done)
        } else if stopping {
            ("stopped", PfEnd::Stopped)
        } else {
            continue;
        };
        // priced as it was just measured, and as a reload will price it
        gpu.leaf_settle(&mut s);
        pf_finish_preflop(&mut s, status, reason, end, None);
        return Ok(());
    }
}

type Checked = (Vec<f64>, Vec<f64>, Option<PfTrustReadout>);

/// Gaps, values and the trust dial's readout of the strategies both engines
/// have, as `pf_measured_gaps`: against the leaf nets' output for them, not the
/// blend the solve goes by. None when the session went away meanwhile.
fn check(
    gpu: &mut MetalPreflop,
    solver: &Mutex<PreflopSolver>,
    abandon: &AtomicBool,
) -> Result<Option<Checked>, String> {
    let ready = gpu.leaf_measure_begin(&mut lock_unpoisoned(solver));
    // (the solver can be browsed while the GPU measures)
    let measured = ready.and_then(|_| gpu.check(Some(abandon)));
    {
        let mut s = lock_unpoisoned(solver);
        s.leaf_measure_end();
        gpu.upload_leaf_corr(&s)?;
    }
    let Some((gaps, evs)) = measured? else {
        return Ok(None);
    };
    let readout = gpu.trust_readout().transpose()?;
    Ok(Some((gaps, evs, readout)))
}
