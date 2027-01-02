//! The four-player part of the check: small spots on the card and on the CPU.

use std::{sync::Arc, time::Instant};

use super::{super::driver::longest_piece, Checked, Trouble};
use crate::{
    icm::{bounty::Bounties, postflop::PostflopIcm},
    multiway4::{
        gpu::{Mw4GpuSolver, NOT_MEASURED},
        Mw4Solver, Mw4Spot, Mw4SpotConfig, Mw4TreeConfig, NP,
    },
    tree::parse_sizes,
    Algorithm, LockMode, PathStep, Storage,
};

// How wide the widest range is decides which kernels take the showdowns: up to
// 32 hands, 64, 320 and more, for chips also from 128 on. Nobody has the same
// number of hands, and some are held only in part.
const FEW: [&str; NP] = [
    "AA,KQs,JTs,76s:0.5",
    "QQ,AKs,T9s,65s",
    "JJ,AQs,98s,A5s:0.25,55",
    "TT,KJs,87s,A4s,33",
];
const SOME: [&str; NP] = [
    "AA,QQ,AK,KQs,JTs,87s:0.5",
    "KK,JJ,AQ,T9s,76s,A5s",
    "TT,99,AJ,KQ,98s:0.25",
    "QQ-88,AQs,KJs,QJs,65s,A4s",
];
const MANY: [&str; NP] = [
    "22+,A2s+,KTs+,QTs+,JTs,ATo+,KJo+",
    "22-JJ,A2s+,K9s+,Q9s+,J9s+,T9s,98s,ATo+,KTo+",
    "22-TT,A2s+,K9s+,Q9s+,J9s+,T8s+,97s+,87s,76s,65s,A9o+,KTo+,QJo:0.5",
    "22-99,A2s+,K8s+,Q8s+,J8s+,T8s+,98s,87s,A8o+,KTo+,QTo+",
];
const WIDE: [&str; NP] = [
    "22+,A2+,K2+,Q8+",
    "22+,A2+,K5+,Q7+,J8+,T8+",
    "22+,A2+,K7+,Q8+,J8+,T8+,98",
    "22+,A2+,K8+,Q8+,J8+,T7+,97+,87",
];

/// One small spot solved on the CPU and on the card.
#[derive(Clone, Copy, Debug)]
pub(super) struct Case {
    pub name: &'static str,
    board: &'static str,
    ranges: [&'static str; NP],
    /// The pot is 100.
    stacks: [f64; NP],
    bets: &'static str,
    rake: bool,
    /// Tournament prizes and bounties.
    prizes: bool,
    suits: bool,
    storage: Storage,
    algo: Algorithm,
    /// Two decisions are held fixed, one of them on the river.
    locks: bool,
    rounds: u32,
}

impl Case {
    /// Diamonds and spades are alike, so one is solved for both.
    const TURN: Case = Case {
        name: "turn, side pots, rake",
        board: "Kh9h5c2h",
        ranges: SOME,
        stacks: [60.0, 180.0, 400.0, 400.0],
        bets: "a",
        rake: true,
        prizes: false,
        suits: true,
        storage: Storage::F32,
        algo: Algorithm::Dcfr,
        locks: false,
        rounds: 10,
    };
    const RIVER: Case = Case {
        name: "river, few hands",
        board: "Ks9d4c2h8d",
        ranges: FEW,
        bets: "75",
        rake: false,
        rounds: 20,
        ..Case::TURN
    };
    const PRIZES: Case = Case {
        name: "river, tournament prizes, few hands",
        prizes: true,
        ..Case::RIVER
    };
    /// Between them they need every kernel.
    pub const SELF_CHECK: [Case; 7] = [
        Case::TURN,
        Case::RIVER,
        Case {
            name: "river, many hands",
            ranges: MANY,
            bets: "a",
            rounds: 6,
            ..Case::RIVER
        },
        Case::PRIZES,
        Case {
            name: "river, tournament prizes, more hands",
            ranges: SOME,
            ..Case::PRIZES
        },
        Case {
            name: "river, tournament prizes, many hands",
            ranges: MANY,
            bets: "a",
            rounds: 4,
            ..Case::PRIZES
        },
        Case {
            name: "river, tournament prizes, wide ranges",
            ranges: WIDE,
            stacks: [60.0; NP],
            bets: "a",
            rounds: 2,
            ..Case::PRIZES
        },
    ];
    /// What the report looks at beside those.
    pub const MORE: [Case; 6] = [
        Case {
            name: "turn, every suit by itself",
            suits: false,
            ..Case::TURN
        },
        Case {
            name: "turn in 16 bits",
            storage: Storage::Compressed,
            ..Case::TURN
        },
        Case {
            name: "turn, PCFR+ in 16 bits",
            storage: Storage::Compressed,
            algo: Algorithm::PcfrPlus,
            ..Case::TURN
        },
        Case {
            name: "turn with locks",
            locks: true,
            ..Case::TURN
        },
        Case {
            name: "turn, tournament prizes",
            rake: false,
            prizes: true,
            ..Case::TURN
        },
        Case {
            name: "flop, few hands",
            board: "Kh9h5h",
            ranges: ["AA,JTs", "QQ,87s", "JJ,76s:0.5", "TT,65s"],
            stacks: [60.0; NP],
            rounds: 4,
            ..Case::TURN
        },
    ];

    fn spot(&self) -> Result<Arc<Mw4Spot>, String> {
        let mut tree = Mw4TreeConfig::uniform(100.0, 0.0, &parse_sizes(self.bets)?, &[]);
        tree.stacks = self.stacks;
        if self.rake {
            (tree.rake_pct, tree.rake_cap) = (0.05, 3.0);
        }
        tree.icm = self.prizes.then(|| PostflopIcm {
            payouts: vec![50.0, 30.0, 20.0],
            behind: None,
            others: vec![120.0, 250.0],
            field_groups: vec![],
            bounties: Some(Bounties {
                start: 5.0,
                seats: vec![7.0, 23.0, 12.5, 15.0],
                elsewhere: 22.0,
                paid: 0.5,
            }),
            before_hand: None,
        });
        Mw4Spot::new(Mw4SpotConfig::new(self.board, self.ranges, tree)).map(Arc::new)
    }

    /// The CPU's solver of the spot, with the locks if it has some.
    fn solver(&self, spot: &Arc<Mw4Spot>) -> Result<Mw4Solver, String> {
        let mut solver = Mw4Solver::new(spot.clone(), self.storage);
        solver.algo = self.algo;
        solver.set_use_isomorphism(self.suits)?;
        if self.locks {
            // they start from a strategy
            for _ in 0..3 {
                solver.iterate();
            }
            let bets_a_third = LockMode::Range {
                freqs: vec![2.0, 1.0],
            };
            solver.lock_node(&[], bets_a_third)?;
            let mut river = vec![PathStep::Action { index: 0 }; NP];
            river.push(PathStep::Card { card: "7s".into() });
            solver.lock_node(&river, LockMode::Freeze)?;
        }
        Ok(solver)
    }

    /// Solve it on both and compare. In words, how close they were.
    pub fn run(&self) -> Checked<String> {
        let spot = self.spot().map_err(Trouble::Card)?;
        let mut cpu = self.solver(&spot).map_err(Trouble::Card)?;
        let mut gpu = Mw4GpuSolver::from_solver(&cpu).map_err(Trouble::Card)?;
        let start = Instant::now();
        for _ in 0..self.rounds {
            gpu.iterate().map_err(Trouble::Card)?;
        }
        let took = start.elapsed().as_secs_f64();
        let card = gpu.progress().map_err(|why| match why == NOT_MEASURED {
            true => Trouble::Wrong(format!(
                "{}: the card's results are not even numbers",
                self.name
            )),
            false => Trouble::Card(why),
        })?;
        let same = gpu.to_cpu().map_err(Trouble::Card)?.progress();
        // (the pot is 100: chips are percent)
        for p in 0..NP {
            for (what, card, cpu) in [
                ("EV", card.evs[p], same.evs[p]),
                ("possible gain", card.gaps[p], same.gaps[p]),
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
        let of_cards = same.exploit_pct_pot;
        for _ in 0..self.rounds {
            cpu.iterate();
        }
        let of_cpu = cpu.progress().exploit_pct_pot;
        if of_cards.is_nan() || of_cards >= 1.3 * of_cpu + 0.05 {
            return Err(Trouble::Wrong(format!(
                "{}: after {} rounds the card is {of_cards:.3}% of the pot from equilibrium, the \
                 CPU {of_cpu:.3}%",
                self.name, self.rounds
            )));
        }
        Ok(format!(
            "{of_cards:.4}% of the pot (CPU {of_cpu:.4}%) after {} rounds, {:.2} ms each",
            self.rounds,
            took * 1e3 / self.rounds as f64
        ))
    }
}

/// How long a round of a turn with wide ranges takes, and on the processor. When
/// a spot goes on the card by itself (`worth_upload_amd` in the server) comes from
/// such times on an RX 9070 XT.
pub(super) fn speed() -> Checked<String> {
    const ROUNDS: u32 = 5;
    let round_ms = |play: &mut dyn FnMut() -> Result<bool, String>| -> Result<f64, String> {
        play()?;
        longest_piece();
        let start = Instant::now();
        for _ in 0..ROUNDS {
            play()?;
        }
        Ok(start.elapsed().as_secs_f64() * 1e3 / ROUNDS as f64)
    };
    let measured = || -> Result<String, String> {
        let case = Case {
            ranges: MANY,
            bets: "75",
            ..Case::TURN
        };
        let mut cpu = case.solver(&case.spot()?)?;
        let mut gpu = Mw4GpuSolver::from_solver(&cpu)?;
        let card = round_ms(&mut || gpu.iterate())?;
        let stretch = super::at_a_stretch();
        let processor = round_ms(&mut || Ok(cpu.iterate()))?;
        Ok(format!(
            "{card:.1} ms a round, the processor {processor:.1} ms, {stretch}"
        ))
    };
    measured().map_err(Trouble::Card)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multiway4::solver_gpu_bytes;

    #[test]
    fn every_four_player_spot_of_the_check_builds_and_the_cpu_solves_it() {
        for case in Case::SELF_CHECK.iter().chain(&Case::MORE) {
            let start = Instant::now();
            let spot = case.spot().unwrap_or_else(|e| panic!("{}: {e}", case.name));
            let hands = spot.hands().each_ref().map(|h| h.len());
            assert!(hands.iter().any(|&n| n != hands[0]), "{hands:?}");
            let mut solver = case.solver(&spot).unwrap();
            for _ in 0..case.rounds {
                solver.iterate();
            }
            let accuracy = solver.progress().exploit_pct_pot;
            assert!(accuracy.is_finite(), "{}", case.name);
            let took = start.elapsed().as_secs_f64();
            println!("{}: {hands:?}, {accuracy:.3}%, {took:.2} s", case.name);
        }
    }

    /// The report has a turn with and without them.
    #[test]
    fn like_suits_are_solved_once() {
        let bytes = |suits| {
            let case = Case {
                suits,
                ..Case::TURN
            };
            let solver = case.solver(&case.spot().unwrap()).unwrap();
            solver_gpu_bytes(&solver, case.algo)
        };
        assert!(bytes(true) < bytes(false));
        assert!(Case::MORE.iter().any(|case| !case.suits));
    }

    /// The limits are those of `multiway4/gpu.rs`.
    #[test]
    fn the_first_check_needs_every_kernel() {
        let widest = |case: &Case| {
            let spot = case.spot().unwrap();
            spot.hands().iter().map(|h| h.len()).max().unwrap()
        };
        let widths = |prizes| {
            let cases = Case::SELF_CHECK.iter().filter(|c| c.prizes == prizes);
            cases.map(widest).collect::<Vec<_>>()
        };
        for (prizes, ways) in [
            (false, vec![0..=32, 33..=127, 128..=1326]),
            (true, vec![0..=32, 33..=64, 65..=320, 321..=1326]),
        ] {
            let widths = widths(prizes);
            for way in ways {
                assert!(widths.iter().any(|n| way.contains(n)), "{way:?} {widths:?}");
            }
        }
    }
}
