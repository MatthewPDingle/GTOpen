//! The three-player part of the check: small spots on the card and on the CPU,
//! and how long the card takes for a round of a middle-sized one.

use std::{sync::Arc, time::Instant};

use super::{super::driver::longest_piece, Checked, Trouble};
use crate::{
    clusters::Clusters,
    datagen3::menu_tree3,
    first_pass::{MwFirstPass, Plan},
    gpu::RiverMode,
    icm::postflop::PostflopIcm,
    multiway::{
        gpu::{MwGpuOptions, MwGpuSolver, SmallNumbers},
        MwSolver, MwSpot, MwSpotConfig, MwTreeConfig, NP,
    },
    tree::parse_sizes,
    Algorithm, LockMode, PathStep, Storage,
};

/// Not the same number of hands, and some held only in part.
const FEW: [&str; NP] = [
    "AA,KK,99,AK,KQ:0.5,QJs,JTs,T8s,76s,A5s",
    "AK,KQ,KJ,QQ:0.25,JJ,TT,A9s,98s,55",
    "QQ-88,AQ,KQs,QTs:0.5,T9s,87s,A4s,33,22",
];
/// For these the showdown kernel's fast layout takes 80 KB of shared memory,
/// which an AMD card does not give a block: they run in the lean one.
const ANY_TWO: &str = "22+,A2+,K2+,Q2+,J2+,T2+,92+,82+,72+,62+,52+,42+,32";
/// Rounds played before the locks are set.
const BEFORE_LOCKS: u32 = 30;

/// One small spot solved on the CPU and on the card.
#[derive(Clone, Copy, Debug)]
pub(super) struct Case {
    pub name: &'static str,
    board: &'static str,
    ranges: [&'static str; NP],
    /// The pot is 100.
    stacks: [f64; NP],
    rake: bool,
    /// Tournament prizes.
    icm: bool,
    /// Money that changes hands with the pot, another amount for each player.
    side_game: bool,
    /// Two decisions are held fixed, one of them on the river.
    locks: bool,
    suits: bool,
    storage: Storage,
    small: SmallNumbers,
    cards_per_group: Option<usize>,
    first_pass: bool,
    /// An even number: the accuracy is measured after half of them too.
    rounds: u32,
}

impl Case {
    const PLAIN: Case = Case {
        name: "river",
        board: "Ks9h5d3c2s",
        ranges: FEW,
        stacks: [200.0; NP],
        rake: false,
        icm: false,
        side_game: false,
        locks: false,
        suits: true,
        storage: Storage::F32,
        small: SmallNumbers::Never,
        cards_per_group: None,
        first_pass: false,
        rounds: 100,
    };
    const SIDE_POTS: Case = Case {
        name: "turn, side pots, rake",
        board: "Kh9d5c2h",
        stacks: [60.0, 400.0, 180.0],
        rake: true,
        rounds: 20,
        ..Case::PLAIN
    };
    /// Diamonds and spades are alike, so one is solved for both: a kernel of
    /// its own.
    const LIKE_SUITS: Case = Case {
        name: "turn with like suits",
        board: "Kh9h5c2h",
        ..Case::SIDE_POTS
    };
    pub const SELF_CHECK: [Case; 2] = [Case::SIDE_POTS, Case::LIKE_SUITS];
    pub const SELF_CHECK_SMALL: Case = Case {
        name: "turn with 8-bit rivers",
        small: SmallNumbers::Always(RiverMode::CompactU8Sqrt),
        ..Case::LIKE_SUITS
    };
    pub const ALL: [Case; 14] = [
        Case::PLAIN,
        Case {
            name: "river, any two cards",
            ranges: [ANY_TWO; NP],
            rounds: 20,
            ..Case::PLAIN
        },
        Case::SIDE_POTS,
        Case::LIKE_SUITS,
        Case {
            name: "turn, tournament prizes (ICM)",
            rake: false,
            icm: true,
            // (after 20 the CPU itself was at 0.59% one time and at 0.88% another)
            rounds: 100,
            ..Case::SIDE_POTS
        },
        Case {
            name: "turn, side pots, rake and a side game",
            side_game: true,
            rounds: 100,
            ..Case::SIDE_POTS
        },
        Case {
            name: "turn, every suit by itself",
            suits: false,
            ..Case::SIDE_POTS
        },
        Case {
            name: "turn in 16 bits",
            storage: Storage::Compressed,
            ..Case::SIDE_POTS
        },
        Case {
            name: "turn, reaches in 16 bits too",
            small: SmallNumbers::Always(RiverMode::Exact16),
            ..Case::SIDE_POTS
        },
        Case::SELF_CHECK_SMALL,
        Case {
            name: "turn with locks",
            locks: true,
            ..Case::SIDE_POTS
        },
        Case {
            name: "turn with locks and 8-bit rivers",
            locks: true,
            ..Case::SELF_CHECK_SMALL
        },
        Case {
            name: "turn, ten river cards at a time",
            cards_per_group: Some(10),
            ..Case::SIDE_POTS
        },
        Case {
            name: "flop after a quick first pass",
            board: "Ks7s2s",
            stacks: [60.0; NP],
            storage: Storage::Compressed,
            first_pass: true,
            rounds: 10,
            ..Case::PLAIN
        },
    ];

    fn spot(&self) -> Result<Arc<MwSpot>, String> {
        let (bets, raises) = (parse_sizes("75")?, parse_sizes("a")?);
        let mut tree = MwTreeConfig::uniform(100.0, self.stacks[0], &bets, &raises);
        tree.stacks = self.stacks;
        if self.rake {
            (tree.rake_pct, tree.rake_cap) = (0.05, 3.0);
        }
        tree.icm = self.icm.then(|| PostflopIcm {
            payouts: vec![50.0, 30.0, 20.0],
            behind: None,
            others: vec![120.0, 250.0],
            field_groups: vec![],
            bounties: None,
        });
        tree.side_gains = self.side_game.then(|| {
            vec![
                vec![60.0, -40.0, -20.0],
                vec![-10.0, 10.0, 0.0],
                vec![-50.0, -50.0, 100.0],
            ]
        });
        let spot = MwSpot::new(MwSpotConfig {
            board: self.board.into(),
            ranges: self.ranges.map(String::from),
            tree,
            seats: None,
        })?;
        Ok(Arc::new(spot))
    }

    /// The CPU's solver when the spot has locks: they start from a strategy.
    fn locked(&self, spot: &Arc<MwSpot>, storage: Storage) -> Result<MwSolver, String> {
        let mut solver = MwSolver::new(spot.clone(), storage);
        solver.use_isomorphism = self.suits;
        (0..BEFORE_LOCKS).for_each(|_| solver.iterate());
        let [passive, bet] = [0, 1].map(|index| PathStep::Action { index });
        let calls = LockMode::Range {
            freqs: vec![0.0, 1.0, 0.0],
        };
        solver.lock_node(&[bet], calls, "calls".into())?;
        let card = PathStep::Card { card: "7s".into() };
        let river = [passive.clone(), passive.clone(), passive, card];
        solver.lock_node(&river, LockMode::Freeze, "as it was".into())?;
        Ok(solver)
    }

    fn on_the_card(&self, spot: &Arc<MwSpot>) -> Result<MwGpuSolver, String> {
        let options = MwGpuOptions {
            storage: Some(self.storage),
            small: self.small,
            max_cards_per_group: self.cards_per_group,
            no_isomorphism: !self.suits,
            ..Default::default()
        };
        if self.locks {
            // (small numbers go on from 16-bit ones)
            let storage = match self.small {
                SmallNumbers::Always(_) => Storage::Compressed,
                _ => self.storage,
            };
            let from = self.locked(spot, storage)?;
            let mut gpu = MwGpuSolver::from_solver_with(&from, &options)?;
            gpu.restart_after_locks(BEFORE_LOCKS)?;
            return Ok(gpu);
        }
        if !self.first_pass {
            return MwGpuSolver::with_options(spot.clone(), Algorithm::Dcfr, &options);
        }
        let plan = Plan {
            clusters: Clusters {
                turns: 16,
                rivers: 16,
            },
            rounds: 20,
        };
        let mut pass = MwFirstPass::new(&MwSolver::new(spot.clone(), self.storage), plan, None)?;
        while pass.round()? {}
        let (warm, ready) = pass.hand_over()?;
        MwGpuSolver::from_solver_ready(&warm, &options, Some(ready))
    }

    /// Solve it on both and compare. In words, how close they were.
    pub fn run(&self) -> Checked<String> {
        let spot = self.spot().map_err(Trouble::Card)?;
        let mut gpu = self.on_the_card(&spot).map_err(Trouble::Card)?;
        let mut half = || -> Result<(f64, _), String> {
            let start = Instant::now();
            for _ in 0..self.rounds / 2 {
                gpu.iterate()?;
            }
            gpu.synchronize()?;
            Ok((start.elapsed().as_secs_f64(), gpu.exploitability()?))
        };
        half().map_err(Trouble::Card)?;
        let (took, (evs, gaps)) = half().map_err(Trouble::Card)?;
        let (cpu_evs, cpu_gaps) = gpu.to_cpu().map_err(Trouble::Card)?.exploitability();
        // (the pot is 100: chips are percent)
        for p in 0..NP {
            for (what, card, cpu) in [
                ("EV", evs[p], cpu_evs[p]),
                ("possible gain", gaps[p], cpu_gaps[p]),
            ] {
                let apart = (card - cpu).abs();
                if apart.is_nan() || apart >= 0.02 {
                    return Err(Trouble::Wrong(format!(
                        "{}: the card measures player {}'s {what} in its own solve at {card:.4}% \
                         of the pot, the CPU measures the same solve at {cpu:.4}%",
                        self.name,
                        p + 1
                    )));
                }
            }
        }
        let of_cards = cpu_gaps.iter().sum::<f64>() / NP as f64;
        let mut cpu = if self.locks {
            let mut cpu = self.locked(&spot, Storage::F32).map_err(Trouble::Card)?;
            cpu.restart_after_locks(BEFORE_LOCKS);
            cpu
        } else {
            MwSolver::new(spot, Storage::F32)
        };
        (0..self.rounds).for_each(|_| cpu.iterate());
        let of_cpu = cpu.progress(0.0).exploit_pct_pot;
        // (a quick first pass is there to be well ahead of the CPU's plain solve)
        let most = if self.first_pass {
            of_cpu / 2.0
        } else {
            1.3 * of_cpu + 0.05
        };
        if of_cards.is_nan() || of_cards >= most {
            return Err(Trouble::Wrong(format!(
                "{}: after {} rounds the card is {of_cards:.3}% of the pot from equilibrium, the \
                 CPU {of_cpu:.3}%",
                self.name, self.rounds
            )));
        }
        Ok(format!(
            "{of_cards:.4}% of the pot (CPU {of_cpu:.4}%) after {} rounds, {:.2} ms each",
            self.rounds,
            took * 1e3 / (self.rounds / 2) as f64
        ))
    }
}

/// How long a round of a middle-sized spot takes. It is the one-suit flop of
/// tests/multiway_gpu_bench.rs, so an NVIDIA card can be timed on the same.
pub(super) fn speed() -> Checked<String> {
    const ROUNDS: u32 = 20;
    let measured = || -> Result<String, String> {
        let spot = MwSpot::new(MwSpotConfig {
            board: "Ks9s4s".into(),
            ranges: [
                "22+,A2s+,K9s+,Q9s+,J9s+,T8s+,97s+,87s,76s,65s,ATo+,KTo+,QJo",
                "22-JJ,A2s-AJs,KTs+,QTs+,JTs,T9s,98s,87s,76s,ATo-AQo,KJo+",
                "22-TT,A2s-ATs,K8s+,Q8s+,J8s+,T8s+,97s+,86s+,75s+,64s+,54s,A8o-AJo,KTo+,QTo+,JTo",
            ]
            .map(String::from),
            tree: menu_tree3(9.0, 97.0, 0.05, 3.0),
            seats: None,
        })?;
        let mut gpu = MwGpuSolver::new(Arc::new(spot), Algorithm::Dcfr)?;
        let mut play = |rounds| -> Result<f64, String> {
            let start = Instant::now();
            for _ in 0..rounds {
                gpu.iterate()?;
                gpu.synchronize()?;
            }
            Ok(start.elapsed().as_secs_f64())
        };
        play(2)?; // (the kernels are loaded, and their launches noted down)
        longest_piece();
        let took = play(ROUNDS)?;
        Ok(format!(
            "{:.1} ms a round, {} ({})",
            took * 1e3 / ROUNDS as f64,
            super::at_a_stretch(),
            gpu.describe()
        ))
    };
    measured().map_err(Trouble::Card)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_three_player_spot_of_the_check_builds_and_the_cpu_solves_it() {
        for case in Case::ALL {
            assert_eq!(case.rounds % 2, 0, "{}", case.name);
            let spot = case.spot().unwrap_or_else(|e| panic!("{}: {e}", case.name));
            let hands = spot.hands.each_ref().map(|h| h.len());
            assert!(hands[0] > 32 && (hands[0] != hands[1] || case.ranges[0] == ANY_TWO));
            let mut solver = if case.locks {
                case.locked(&spot, Storage::F32).unwrap()
            } else {
                MwSolver::new(spot, Storage::F32)
            };
            assert_eq!(solver.locks.len(), 2 * case.locks as usize);
            solver.iterate();
            let accuracy = solver.progress(0.0).exploit_pct_pot;
            assert!(accuracy.is_finite(), "{}", case.name);
        }
    }
}
