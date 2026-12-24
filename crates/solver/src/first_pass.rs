//! The quick first pass of a solve on the graphics card.
//!
//! Most of a flop solve goes into the river, and most rivers teach the solver
//! much the same. So before the real game is solved, a much smaller one is:
//! similar turn cards and similar river cards are solved as one
//! (`clusters.rs`). What it learned is handed to every card, and the real
//! game goes on from there the way every warm start does (`warm.rs`): with
//! the regrets only, an empty average and its clock at `WARM_CLOCK`. The
//! regrets keep the clock they had (`Discounts::regrets_ahead`): that matters.
//!
//! Nothing of the smaller game is in the result: it is an ordinary solve of
//! every card, measured on the real game, that did not have to begin with
//! nothing. The smaller game's own accuracy says little about the real one
//! (on two test flops it called itself 0.3% where the truth was 2.2 and 2.9%),
//! so it is never shown.
//!
//! The idea and the method are Thomas-MMJ's (pull request #291).

use std::thread::JoinHandle;

use crate::{
    cfr::{Algorithm, Solver},
    clusters::{walked_entries, Clusters},
    gpu::{GpuReady, GpuSolver},
    multiway::{
        gpu::{MwGpuOptions, MwGpuReady, MwGpuSolver},
        MwSolver,
    },
    warm::WARM_CLOCK,
};

/// How small the first game is and how long it is played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub clusters: Clusters,
    pub rounds: u32,
}

/// Strategy entries a round must have (`walked_entries`) for a pass to save
/// more time than it takes. On an RTX 5090 it costs 0.5 to 0.8 s with two
/// players (2 s and more with many bet sizes), and a solve of a smaller game
/// to 0.3% is over in about one.
const WORTH_TWO_PLAYERS: f64 = 140e6;
/// With three players the pass is a larger part of the solve. On an RTX 5090
/// 420 million (the smallest timed) took 7 and 8% less time, 630 million 15%,
/// 1,030 and 1,720 million 29 and 22% (before the kernel of 1.72.1).
const WORTH_THREE_PLAYERS: f64 = 400e6;

impl Plan {
    /// The first pass a two-player solve to `target` (% of the pot) should
    /// have: none unless it starts from nothing and is long enough for one.
    pub fn of(solver: &Solver, target: f64) -> Option<Plan> {
        let plain = GpuReady::is_new(solver)
            && solver.algo == Algorithm::Dcfr
            && solver.rnr_active().is_none();
        let tree = &solver.spot.tree;
        let big = || walked_entries(solver, tree.data_size.iter().sum()) >= WORTH_TWO_PLAYERS;
        let worth = plain && tree.root_street == 0 && target <= 0.5 && wanted(big);
        worth.then_some(Plan {
            clusters: Clusters {
                turns: 20,
                rivers: 16,
            },
            rounds: 100,
        })
    }

    /// The same for three players.
    pub fn of_three(solver: &MwSolver, target: f64) -> Option<Plan> {
        let plain =
            solver.iteration == 0 && solver.algo == Algorithm::Dcfr && solver.locks.is_empty();
        let tree = &solver.spot.tree;
        let big = || walked_entries(solver, tree.data_size.iter().sum()) >= WORTH_THREE_PLAYERS;
        let worth = plain && tree.root_street == 0 && target <= 1.0 && wanted(big);
        worth.then_some(Plan {
            clusters: Clusters {
                turns: 16,
                rivers: 16,
            },
            rounds: 100,
        })
    }

    /// What the solve count shows after `rounds` rounds of the pass: all of it
    /// counts as the `WARM_CLOCK` rounds the real game then goes on from.
    pub fn counts_as(&self, rounds: u32) -> u32 {
        rounds * WARM_CLOCK / self.rounds.max(1)
    }
}

/// For tests and comparisons: `SOLVER_FIRST_PASS=0` leaves the pass out, `1`
/// gives one to every flop, however small.
fn wanted(big_enough: impl Fn() -> bool) -> bool {
    match std::env::var("SOLVER_FIRST_PASS").as_deref() {
        Ok("0") => false,
        Ok("1") => true,
        _ => big_enough(),
    }
}

fn joined<T>(work: JoinHandle<T>) -> T {
    work.join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// The first pass of a two-player solve, running on the card.
pub struct FirstPass {
    gpu: GpuSolver,
    /// The real game's start on the card, prepared while the pass runs.
    next: JoinHandle<GpuReady>,
    left: u32,
}

impl FirstPass {
    /// Set it up beside `solver`, which stays as it is until `hand_over`.
    pub fn new(solver: &Solver, plan: Plan, budget_bytes: u64) -> Result<FirstPass, String> {
        crate::gpu::ensure_cuda()?;
        let (spot, iso) = (solver.spot.clone(), solver.use_isomorphism);
        let next = std::thread::spawn(move || GpuReady::of_spot(&spot, iso));
        Ok(FirstPass {
            gpu: GpuSolver::of_clusters(solver, plan.clusters, budget_bytes)?,
            next,
            left: plan.rounds,
        })
    }

    /// Play one round; false when there is none left.
    pub fn round(&mut self) -> Result<bool, String> {
        if self.left == 0 {
            return Ok(false);
        }
        self.left -= 1;
        self.gpu.iterate()?;
        if self.left.is_multiple_of(5) {
            // few rounds wait on the card, so STOP is answered at once
            self.gpu.synchronize()?;
        }
        Ok(true)
    }

    /// Let `solver` start from what was learned; what comes back is for
    /// `GpuSolver::new_auto_from`.
    pub fn hand_over(mut self, solver: &mut Solver) -> Result<GpuReady, String> {
        self.gpu.sync_regrets(solver)?;
        solver.regrets_ahead = self.gpu.iteration.saturating_sub(WARM_CLOCK);
        solver.iteration = WARM_CLOCK;
        drop(self.gpu); // its memory, before the real game asks for some
        Ok(joined(self.next).without_sums())
    }
}

/// The first pass of a three-player solve, running on the card.
pub struct MwFirstPass {
    gpu: MwGpuSolver,
    next: JoinHandle<Result<MwGpuReady, String>>,
    left: u32,
}

impl MwFirstPass {
    pub fn new(
        solver: &MwSolver,
        plan: Plan,
        budget_bytes: Option<u64>,
    ) -> Result<MwFirstPass, String> {
        crate::gpu::ensure_cuda()?;
        let options = MwGpuOptions {
            // the real game goes on from a copy of this one, in the numbers
            // the user's solver keeps
            storage: Some(solver.storage),
            budget_bytes,
            clusters: Some(plan.clusters),
            ..Default::default()
        };
        let (spot, iso) = (solver.spot.clone(), solver.use_isomorphism);
        let next = std::thread::spawn(move || MwGpuReady::of(&spot, iso));
        Ok(MwFirstPass {
            gpu: MwGpuSolver::from_solver_with(solver, &options)?,
            next,
            left: plan.rounds,
        })
    }

    pub fn round(&mut self) -> Result<bool, String> {
        if self.left == 0 {
            return Ok(false);
        }
        self.left -= 1;
        self.gpu.iterate()?;
        self.gpu.synchronize()?;
        Ok(true)
    }

    /// A solver of the real game that starts from what was learned, and its
    /// start on the card for `MwGpuSolver::from_solver_ready`.
    pub fn hand_over(self) -> Result<(MwSolver, MwGpuReady), String> {
        let mut solver = self.gpu.to_cpu_regrets()?;
        solver.regrets_ahead = self.gpu.iteration.saturating_sub(WARM_CLOCK);
        solver.iteration = WARM_CLOCK;
        Ok((solver, joined(self.next)?.without_sums()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{store::Storage, tree::parse_sizes, LockMode, Spot, SpotConfig};
    use std::sync::Arc;

    fn solver(board: &str, stack: f64) -> Solver {
        let mut config: SpotConfig =
            serde_json::from_str(include_str!("../../../bench_spot.json")).unwrap();
        config.board = board.into();
        config.tree.effective_stack = stack;
        for street in config.tree.oop.iter_mut().chain(&mut config.tree.ip) {
            street.bet = parse_sizes("75").unwrap();
            street.raise = parse_sizes("60").unwrap();
            street.donk = vec![];
        }
        // (compressed: the untouched arenas cost nothing)
        Solver::with_storage(Arc::new(Spot::new(config).unwrap()), Storage::Compressed)
    }

    #[test]
    fn only_long_flop_solves_from_nothing_get_a_first_pass() {
        let mut s = solver("Ks7h2d", 970.0);
        assert!(Plan::of(&s, 0.3).is_some());
        assert_eq!(Plan::of(&s, 1.0), None, "soon there without one");
        s.iteration = 20;
        assert_eq!(Plan::of(&s, 0.3), None, "goes on from an answer");
        s.iteration = 0;
        s.lock_node(
            &[],
            LockMode::Range {
                freqs: vec![1.0, 0.0],
            },
            "x".into(),
        )
        .unwrap();
        assert_eq!(Plan::of(&s, 0.3), None, "a locked decision");

        assert_eq!(Plan::of(&solver("Ks7h2d", 100.0), 0.3), None, "small");
        assert_eq!(Plan::of(&solver("Ks7h2d5c", 970.0), 0.3), None, "a turn");
        let bare = Solver::without_arenas(solver("Ks7h2d", 970.0).spot);
        assert_eq!(Plan::of(&bare, 0.3), None, "no host arenas to hand over to");
    }

    #[test]
    fn suit_twins_do_not_count_as_work() {
        let work = |board| {
            let s = solver(board, 100.0);
            let all = s.spot.tree.data_size.iter().sum();
            walked_entries(&s, all) / all as f64
        };
        assert_eq!(work("Ks7h2d"), 1.0);
        let (two_tone, monotone) = (work("9h8h6d"), work("Jh7h2h"));
        assert!((0.55..0.65).contains(&two_tone), "{two_tone}");
        assert!((0.25..0.32).contains(&monotone), "{monotone}");
    }
}
