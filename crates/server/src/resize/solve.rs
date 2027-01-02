//! The same stopping rule on either device and for both passes of a
//! model comparison. Accuracy is relative to the pot HERE, which may be
//! much bigger than the starting pot in the spot's config.
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use solver::check_plan::CheckPlan;

use super::{Game, ROUNDS, TARGET};

#[cfg(all(test, feature = "card"))]
mod tests;

pub(super) struct Run<'a> {
    pub pot: f64,
    #[cfg(feature = "card")]
    pub spare_mb: f64,
    #[cfg(any(feature = "card", all(feature = "metal", target_os = "macos")))]
    pub wanted: bool,
    pub going: &'a dyn Fn() -> bool,
    pub stop: &'a Arc<AtomicBool>,
    pub watch: &'a dyn Fn(f64),
}

impl Run<'_> {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || !(self.going)()
    }

    #[cfg(feature = "card")]
    fn should_use_card(&self, game: &Game) -> bool {
        self.wanted
            && crate::gpu_enabled()
            && worthwhile(game)
            && download_mb(game) <= self.spare_mb
    }

    /// None on STOP, otherwise whether this solve finished on the card or a Mac's GPU.
    pub fn menu(&self, game: &mut Game) -> Result<Option<bool>, String> {
        if self.stopped() {
            return Ok(None);
        }
        #[cfg(feature = "card")]
        if self.should_use_card(game) {
            match self.card(game) {
                Ok(done) => return Ok(done.then_some(true)),
                Err(_) if self.stopped() => return Ok(None),
                Err(e) => {
                    eprintln!("other sizes: {e}; solving on the processor");
                }
            }
        }
        #[cfg(all(feature = "metal", target_os = "macos", not(feature = "card")))]
        if let Some(done) = self.macs_gpu(game) {
            return Ok(done.then_some(true));
        }
        let done = self.cpu(game)?;
        Ok(done.then_some(false))
    }

    /// A solve that somebody asked for on the GPU of a Mac: false on STOP. None
    /// when the processor has to do it; the solver is as it was then.
    #[cfg(all(feature = "metal", target_os = "macos", not(feature = "card")))]
    fn macs_gpu(&self, game: &mut Game) -> Option<bool> {
        use solver::metal::three::MwMetalSolver;
        let faster = match game {
            Game::Two(r) => !keeps_to_processor(r) && crate::metal::tries(&r.solver),
            Game::Three(r) => {
                let in_small = r.solver.storage == solver::Storage::Compressed;
                !(in_small && r.preparing_model()) && crate::metal::tries_three(&r.solver.spot)
            }
        };
        if !self.wanted || !faster {
            return None;
        }
        // (a solve that was stopped just now still holds its memory, and the next
        // one waits for this one's in the same way)
        let _card = crate::card::take(self.stop, || {});
        if self.stopped() {
            return Some(false);
        }
        let quit = || self.stop.load(Ordering::Relaxed);
        let done = match game {
            Game::Two(r) => {
                let s = &mut r.solver;
                let mut gpu = crate::metal::unwatched(s)?;
                self.rounds(
                    gpu.iteration,
                    &mut gpu,
                    |g| g.iterate().map(|_| true),
                    |g| g.exploitability(s).map(Some),
                )
                .and_then(|done| {
                    if done {
                        gpu.sync_to_cpu(s)?;
                        s.accept_locks();
                    }
                    Ok(done)
                })
            }
            Game::Three(r) => {
                let s = &mut r.solver;
                MwMetalSolver::for_solve(s).and_then(|mut gpu| {
                    let done = self.rounds(
                        gpu.iteration,
                        &mut gpu,
                        |g| g.iterate_until(&quit),
                        |g| Ok(g.progress_until(0.0, &quit)?.map(|p| p.exploit_chips)),
                    )?;
                    if done {
                        gpu.sync_to_cpu(s)?;
                        s.accept_locks();
                    }
                    Ok(done)
                })
            }
        };
        if let Err(why) = &done {
            if self.stopped() {
                return Some(false);
            }
            println!("other sizes: {why}; solving on the CPU");
        }
        done.ok()
    }

    fn cpu(&self, game: &mut Game) -> Result<bool, String> {
        let stop = self.stop;
        let quit = || stop.load(Ordering::Relaxed);
        match game {
            Game::Two(r) => self.rounds(
                r.solver.iteration,
                &mut r.solver,
                |s| {
                    s.iterate();
                    Ok(true)
                },
                |s| Ok(Some(s.exploitability())),
            ),
            Game::Three(r) => self.rounds(
                r.solver.iteration,
                &mut r.solver,
                |s| Ok(s.iterate_until(&quit)),
                |s| Ok(s.progress_until(0.0, &quit).map(|p| p.exploit_chips)),
            ),
        }
    }

    #[cfg(feature = "card")]
    fn card(&self, game: &mut Game) -> Result<bool, String> {
        let mut downloading = false;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.on_card(game, &mut downloading)
        }))
        .unwrap_or_else(|p| Err(crate::panic_msg(p.as_ref()).to_string()));
        // An upload or a round leaves the CPU warm start intact. A failed
        // download may already have written one player's arenas.
        if downloading && result.is_err() {
            match game {
                Game::Two(r) => r.solver.reset_cold(),
                Game::Three(r) => r.solver.reset_arenas(),
            }
        }
        result
    }

    #[cfg(feature = "card")]
    fn on_card(&self, game: &mut Game, downloading: &mut bool) -> Result<bool, String> {
        use solver::{gpu::GpuSolver, multiway::gpu::MwGpuSolver};

        // Like every solve somebody asks for: the card is shared with a data
        // generator on this machine, whose turns (`gpu_turn`) can take minutes.
        let _card = crate::card::take(self.stop, || {});
        if self.stopped() {
            return Ok(false);
        }
        // (an AMD card that is not used is asked first: nothing is planned for it)
        let refused = match game {
            Game::Two(_) => solver::device::refused(),
            Game::Three(_) => solver::device::refused_three(),
        };
        if let Some(why) = refused {
            return Err(why);
        }
        let (mb, available) = crate::gpu_budget();
        if !available {
            return Err("no graphics card available".into());
        }
        let done = match game {
            Game::Two(r) => {
                let s = &mut r.solver;
                let mut gpu = GpuSolver::new_auto(s, mb.saturating_mul(1_000_000))?;
                let done = self.rounds(
                    gpu.iteration,
                    &mut gpu,
                    |g| g.iterate().map(|_| true),
                    |g| g.exploitability(s).map(Some),
                )?;
                if done && !self.stopped() {
                    *downloading = true;
                    gpu.sync_to_cpu(s)?;
                    s.accept_locks();
                }
                done
            }
            Game::Three(r) => {
                solver::gpu::ensure_cuda()?;
                let budget = crate::gpu_manual_mb().map(|m| m.saturating_mul(1_000_000));
                let opts = three_options(r, budget);
                let s = &mut r.solver;
                let mut gpu = MwGpuSolver::from_solver_with(s, &opts)?;
                let quit = || self.stop.load(Ordering::Relaxed);
                let done = self.rounds(
                    gpu.iteration,
                    &mut gpu,
                    |g| g.iterate_until(&quit),
                    |g| Ok(g.progress_until(0.0, Some(&quit))?.map(|p| p.exploit_chips)),
                )?;
                if done && !self.stopped() {
                    *downloading = true;
                    gpu.sync_to_cpu(s)?;
                    s.accept_locks();
                }
                done
            }
        };
        Ok(done && !self.stopped())
    }

    fn rounds<T>(
        &self,
        base: u32,
        solver: &mut T,
        mut step: impl FnMut(&mut T) -> Result<bool, String>,
        mut measure: impl FnMut(&mut T) -> Result<Option<f64>, String>,
    ) -> Result<bool, String> {
        let mut plan = CheckPlan::postflop(base, TARGET);
        for n in 1..=ROUNDS {
            if self.stopped() || !step(solver)? {
                return Ok(false);
            }
            let it = base + n;
            if plan.due(it) || n == ROUNDS {
                if self.stopped() {
                    return Ok(false);
                }
                let Some(gap) = measure(solver)? else {
                    return Ok(false);
                };
                let pct = gap / self.pot * 100.0;
                if !pct.is_finite() {
                    return Err("Could not measure the accuracy of these sizes.".into());
                }
                plan.measured(it, pct);
                (self.watch)(pct);
                if pct <= TARGET {
                    break;
                }
            }
        }
        Ok(true)
    }
}

/// How the card takes a three-player menu. It goes over to 16 bits by itself
/// when full numbers do not fit, and that would round the play a model is about
/// to read (`worthwhile`): it refuses that pass instead, and the processor
/// does it.
#[cfg(feature = "card")]
fn three_options(
    r: &solver::multiway::resize::MwResized,
    budget_bytes: Option<u64>,
) -> solver::multiway::gpu::MwGpuOptions {
    use solver::multiway::gpu::{MwGpuOptions, SmallNumbers};
    let (storage, small) = if r.preparing_model() {
        (Some(solver::Storage::F32), SmallNumbers::Never)
    } else {
        (None, SmallNumbers::ToFit)
    };
    MwGpuOptions {
        storage,
        budget_bytes,
        small,
        ..Default::default()
    }
}

/// Heads-up stages one arena at a time. Three-player sync first downloads
/// a complete solver, possibly in a different storage mode, and the card's
/// solver keeps the locks as well: a model has one at each of its decisions.
#[cfg(feature = "card")]
fn download_mb(game: &Game) -> f64 {
    use solver::Storage;
    let bytes = match game {
        Game::Two(r) => r.solver.spot.tree.data_size.into_iter().max().unwrap() * 4,
        Game::Three(r) => {
            let spot = &r.solver.spot;
            spot.arena_bytes(Storage::F32)
                .max(spot.arena_bytes(Storage::Compressed))
                + r.solver
                    .locks
                    .values()
                    .map(|l| l.len() as u64 * 4)
                    .sum::<u64>()
                    * 2
        }
    };
    bytes as f64 / 1e6
}

/// If RAM or SOLVER_COMPRESS requires 16-bit storage, learn the read on the
/// processor on every build. The answer can still go to the card with those
/// exact lock distributions.
#[cfg(any(feature = "card", all(feature = "metal", target_os = "macos")))]
fn keeps_to_processor(r: &solver::resize::Resized) -> bool {
    r.solver.storage == solver::Storage::Compressed && r.preparing_model()
}

/// A river, and short turns where setup costs more than the rounds,
/// stay on the processor. The two engines have different setup costs.
#[cfg(feature = "card")]
fn worthwhile(game: &Game) -> bool {
    use solver::cfr::Algorithm;
    let (algo, street, entries, min) = match game {
        Game::Two(r) => {
            if keeps_to_processor(r) {
                return false;
            }
            let t = &r.solver.spot.tree;
            (
                r.solver.algo,
                t.root_street,
                t.data_size.iter().sum::<u64>(),
                2_000_000,
            )
        }
        Game::Three(r) => {
            // (the same for the play that one or two models are to read)
            if r.solver.storage == solver::Storage::Compressed && r.preparing_model() {
                return false;
            }
            let t = &r.solver.spot.tree;
            (
                r.solver.algo,
                t.root_street,
                t.data_size.iter().sum::<u64>(),
                4_000_000,
            )
        }
    };
    algo != Algorithm::PcfrPlus && street < 2 && entries >= min
}
