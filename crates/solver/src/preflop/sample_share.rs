//! Which sample deals a pot reads on the processor while a game is solved.
//!
//! A pot of four and more players (of three, where it is not on the exact table)
//! is priced on 1,024 fixed sample deals (multiway.rs), and with six and more
//! seats that is most of the work of a solve. Far from the target a round does
//! not need them all: it reads a run of them, another one for every seat's
//! update, and what one round prices too high the next one prices too low. Every
//! deal is used equally often, so nothing is added on average. The graphics card
//! learns in the same way (gpu/sample_rotation.rs).
//!
//! On the card every pot reads as many. The processor works the pots out a few at
//! a time, so here each one reads what its weight asks for (`run_of`): most pots
//! of a preflop game come up less than once in a million hands. In a solve's
//! accuracy checks the rarest read fewer as well. What somebody reads off a chart
//! is priced on every deal.
//!
//! Which deals a round reads goes by the round and the seat alone: a solve that is
//! stopped and picked up again gives the same digits as one that runs through, on
//! one thread or on many.

use std::sync::Arc;

use super::{
    multiway::{LANES, SAMPLES},
    pots::{self, Pots},
    sample_steps::SampleSteps,
    PNode, PreflopSolver, KIND_POT_SHARE, MAX_SEATS,
};

/// From this weight on a pot reads all the deals that a round may read: how often
/// the others' play leads to it, times what is at stake there in bb (its size, or
/// what winning it is worth where prizes or a side game count).
const FULL: f64 = 0.02;
/// The same for a solve's accuracy checks, which read every deal of such a pot.
const FULL_IN_CHECKS: f64 = 1e-4;
/// The pots that count are few, and it is their noise that holds a solve up. So
/// they read this many times the deals that a card's rounds would.
const MORE: u32 = 4;

/// The deals that the pots of full weight read on the processor at a step of
/// `SampleSteps`.
pub fn deals_on_processor(samples: u32) -> u32 {
    (MORE * samples).min(SAMPLES as u32)
}

/// Blocks of eight deals, which are worked out together.
const BLOCKS: usize = SAMPLES / LANES;

/// A run of the sample deals, in blocks of eight. After the last one it goes on at
/// the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Run {
    blocks: u16,
    first: u16,
}

impl Run {
    pub(super) const ALL: Run = Run {
        blocks: BLOCKS as u16,
        first: 0,
    };

    /// `samples` deals from block `first` on.
    pub(super) fn new(first: usize, samples: usize) -> Run {
        if samples >= SAMPLES {
            return Run::ALL;
        }
        Run {
            blocks: (samples / LANES) as u16,
            first: first as u16,
        }
    }

    pub(super) fn samples(self) -> usize {
        self.blocks as usize * LANES
    }

    /// Its blocks, in two pieces where it goes past the last one.
    pub(super) fn pieces(self) -> [std::ops::Range<usize>; 2] {
        let (first, end) = (self.first as usize, (self.first + self.blocks) as usize);
        [first..end.min(BLOCKS), 0..end.saturating_sub(BLOCKS)]
    }
}

/// How many deals a pot reads when one of full weight reads `samples` and this one
/// has `part` of that weight: 8, 16, 32 and so on up to that.
///
/// The noise of a round is about the sum of each pot's weight over the root of its
/// deals, which for a given number of deals in all is least when they go by the
/// 2/3rd power of the weight. (In steps of two, and without a power, which every
/// library rounds its own way.)
fn run_of(samples: usize, part: f64) -> usize {
    let mut run = LANES;
    while run < samples {
        let of = run as f64 / samples as f64;
        if of * of * of >= part * part {
            break;
        }
        run *= 2;
    }
    run.min(samples)
}

/// What goes through the pots now.
#[derive(Clone, Copy, Default)]
enum Walk {
    /// Numbers for someone to read: every deal.
    #[default]
    Shown,
    /// A learning pass. The block at which its runs begin.
    Learning(usize),
    /// An accuracy check of a solve that learns on a share.
    Check,
}

/// What the pots read.
#[derive(Default)]
pub(super) struct Share {
    /// The deals of a pot of full weight in a learning pass. None: every pot reads
    /// all of them, in rounds and checks.
    samples: Option<usize>,
    walk: Walk,
}

impl Share {
    /// The learning pass of `seat` in round `round` begins.
    pub(super) fn open(&mut self, round: u32, seat: usize) {
        if self.samples.is_some() {
            self.walk = Walk::Learning(drawn(round, seat));
        }
    }

    /// It is over: whatever else is asked for reads every deal.
    pub(super) fn close(&mut self) {
        self.walk = Walk::Shown;
    }

    /// The deals that the pot of `weight` at `node` reads now.
    pub(super) fn run(&self, node: usize, weight: f64) -> Run {
        let (first, samples) = match (self.walk, self.samples) {
            (Walk::Learning(first), Some(most)) => (first, run_of(most, weight / FULL)),
            // (other ones in every part of the tree, so that what one part gets too
            // high another gets too low)
            (Walk::Check, _) => (
                drawn((node / PART) as u32, NO_SEAT),
                run_of(SAMPLES, weight / FULL_IN_CHECKS),
            ),
            _ => return Run::ALL,
        };
        Run::new(first, samples)
    }
}

/// Nodes side by side whose pots read the same deals in a check: they are worked out
/// together (pots.rs).
const PART: usize = 512;
/// For what is drawn for a part of the tree and not for a seat's update.
const NO_SEAT: usize = 0xff;

/// The block at which a run begins, any of them equally often (SplitMix64 of the
/// round and the seat).
fn drawn(round: u32, seat: usize) -> usize {
    const SEED: u64 = 90211;
    let step = (round as u64) << 8 | seat as u64;
    let mut z = SEED.wrapping_add(step.wrapping_add(1).wrapping_mul(0x9e3779b97f4a7c15));
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    ((z ^ (z >> 31)) % BLOCKS as u64) as usize
}

impl PreflopSolver {
    /// Whether some pots of this game are priced on the sample deals. Without them
    /// `learn_on` changes nothing.
    pub fn has_sampled_pots(&self) -> bool {
        let fewest = if self.three_way.is_some() { 4 } else { 3 };
        let on_deals = |nd: &PNode| nd.kind == KIND_POT_SHARE && nd.live.count_ones() >= fewest;
        self.multiway.is_some() && self.nodes.iter().any(on_deals)
    }

    /// Rounds on the processor learn on the share of the sample deals that `steps`
    /// asks for from now on. None: on all of them, as a solver does that is new.
    pub fn learn_on(&mut self, steps: Option<&SampleSteps>) {
        let steps = steps.filter(|steps| !steps.takes_all());
        self.share.samples = steps.map(|steps| deals_on_processor(steps.samples()) as usize);
    }

    /// `terminal_value` for a walk that did not look ahead (`look_ahead`), as the one
    /// with the trust dial: the pots read the deals that are theirs now.
    pub(super) fn lone_terminal_value(
        &self,
        node: usize,
        p: usize,
        reaches: &[Vec<f32>],
        out: &mut [f32],
    ) {
        let nd = &self.nodes[node];
        let deck = (self.multiway.as_ref()).filter(|_| !matches!(self.share.walk, Walk::Shown));
        let pots = deck.filter(|_| nd.kind == KIND_POT_SHARE).map(|deck| {
            let (mut pots, mut names) = (Pots::default(), [0; MAX_SEATS]);
            for (name, reach) in names.iter_mut().zip(reaches) {
                *name = pots.meet(reach);
            }
            self.ask_at(node, p, reaches, &names, &mut pots);
            pots.work_out(deck, false);
            Arc::new(pots)
        });
        pots::with(pots.as_ref(), node, || {
            self.terminal_value(node, p, reaches, out)
        });
    }

    /// `gaps_and_evs` for the solve that goes on: one that learns on a share leaves
    /// out deals of pots that hardly ever come up here too.
    pub fn check_accuracy(&mut self) -> (Vec<f64>, Vec<f64>) {
        if self.share.samples.is_some() {
            self.share.walk = Walk::Check;
        }
        let found = self.gaps_and_evs();
        self.share.close();
        found
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            archetypes, equity::NUM_CLASSES, multiway::CoupledDeck, pots::tests as pots, three_way,
        },
        *,
    };
    use serde_json::json;

    /// Ranges of `n` opponents that have little in common.
    fn ranges(n: usize) -> Vec<Vec<f32>> {
        let range = |q: usize| {
            let weight = |h: usize| ((h * (7 + 4 * q) + 13 * q) % 23) as f32 + 0.1;
            let all: f32 = (0..NUM_CLASSES).map(weight).sum();
            (0..NUM_CLASSES).map(|h| weight(h) / all).collect()
        };
        (0..n).map(range).collect()
    }

    fn farthest(a: &[f64], b: &[f64]) -> f64 {
        let apart = a.iter().zip(b).map(|(a, b)| (a - b).abs());
        apart.fold(0.0, f64::max)
    }

    /// No deal counts more than another, however long the runs are: a pot's mean
    /// over all of them is what it is worth on every deal.
    #[test]
    fn all_runs_together_are_every_deal() {
        let deck = CoupledDeck::shared();
        for (opponents, samples) in [(2, 8), (3, 16), (4, 64), (5, 96), (6, 8), (8, 512)] {
            let ranges = ranges(opponents);
            let every = deck.equities(&ranges);
            let (mut mean, mut moved) = ([0.0; NUM_CLASSES], 0f64);
            for first in 0..BLOCKS {
                let some = deck.equities_on(Run::new(first, samples), &ranges);
                moved = moved.max(farthest(&some, &every));
                for (mean, some) in mean.iter_mut().zip(some) {
                    *mean += some / BLOCKS as f64;
                }
            }
            assert!(moved > 1e-3, "{opponents}: a run changed nothing");
            let off = farthest(&mean, &every);
            assert!(off < 1e-9, "{opponents} on {samples}: {off}");
        }
        let ranges = ranges(3);
        let whole = deck.equities_on(Run::new(7, SAMPLES), &ranges);
        assert_eq!(whole, deck.equities(&ranges));
    }

    #[test]
    fn runs_begin_at_every_block() {
        let mut seen = [0u32; BLOCKS];
        for (round, seat) in (0..2000).flat_map(|round| (0..6).map(move |seat| (round, seat))) {
            seen[drawn(round, seat)] += 1;
        }
        assert!(seen.iter().all(|&n| n > 50 && n < 150), "{seen:?}");
        // no seat keeps to a few of them, and no round to one
        for seat in 0..6 {
            let mut own = [false; BLOCKS];
            (0..2000).for_each(|round| own[drawn(round, seat)] = true);
            assert!(own.iter().all(|&x| x));
        }
        assert!((0..6).any(|seat| drawn(9, seat) != drawn(9, 0)));
    }

    #[test]
    fn a_rare_pot_reads_few_deals() {
        for samples in [32, 128, 1024] {
            for part in [1.0, 2.0, 1e9, f64::INFINITY, f64::NAN] {
                assert_eq!(run_of(samples, part), samples, "{part}");
            }
            // the lighter the fewer, down to eight
            let runs: Vec<usize> = (0..400).map(|i| run_of(samples, 0.95f64.powi(i))).collect();
            assert!(runs.is_sorted_by(|a, b| a >= b), "{runs:?}");
            assert!(runs.iter().all(|&n| n >= LANES && n.is_power_of_two()));
            assert_eq!((runs[399], run_of(samples, 0.0)), (LANES, LANES));
        }
        // an eighth of them for 8^1.5 = 22.6 times less weight
        assert_eq!(run_of(64, 1.0 / 22.0), 16);
        assert_eq!(run_of(64, 1.0 / 23.0), 8);
        assert_eq!(run_of(1024, 1.0 / 23.0), 128);
    }

    /// What is asked for outside a solve reads every deal, and so does a solve
    /// that got no nearer on the share.
    #[test]
    fn nothing_but_a_solve_leaves_deals_out() {
        let mut s = pots::game(json!({}));
        let mut steps = SampleSteps::new(false);
        let weights = [0.0, FULL, 1e9];
        let all = [SAMPLES; 3];
        let read = |s: &PreflopSolver| weights.map(|weight| s.share.run(600, weight).samples());
        assert_eq!(read(&s), all, "a game that is new");
        s.learn_on(Some(&steps));
        assert_eq!(read(&s), all, "what is shown");
        s.share.open(7, 1);
        let most = MORE as usize * steps.samples() as usize;
        assert_eq!(read(&s), [LANES, most, most]);
        s.share.walk = Walk::Check;
        assert_eq!(read(&s), [LANES, SAMPLES, SAMPLES], "a check");
        s.share.close();
        // it stands still until it reads all of them, and then still does
        for check in 1..80 {
            steps.measured(50 * check, 0.02);
        }
        s.learn_on(Some(&steps));
        s.share.open(7, 1);
        assert_eq!(read(&s), all, "a solve that gets no nearer");
        s.learn_on(None);
        s.share.open(7, 1);
        assert_eq!(read(&s), all, "no share asked for");
    }

    /// A solver of 4 seats and up for every kind of pot the deals price.
    fn kinds() -> Vec<(&'static str, PreflopSolver)> {
        let short = json!([6.0, 12.0, 7.0, 9.0]);
        let prizes = json!({"stacks": short, "add_allin": true, "rake_pct": 0.0, "rake_cap": 0.0,
            "icm": {"payouts": [50.0, 30.0, 20.0]}});
        let mut bounties = prizes.clone();
        bounties["icm"]["bounties"] =
            json!({"start": 5.0, "seats": [5.0, 20.0, 5.0, 10.0], "elsewhere": 0.0, "paid": 0.5});
        let stand_up = json!({"kind": "stand_up", "amount": 4.0,
            "standing": [true, false, true, true]});
        let five = json!({"positions": ["HJ", "CO", "BTN", "SB", "BB"],
            "posts": [0.0, 0.0, 0.0, 0.5, 1.0]});
        let mut kinds: Vec<_> = [
            ("plain", json!({})),
            ("side pots", json!({"stacks": short, "add_allin": true})),
            ("payouts", prizes),
            ("bounties", bounties),
            (
                "a side game",
                json!({"stacks": short, "add_allin": true, "side_game": stand_up}),
            ),
            ("five seats", five),
        ]
        .into_iter()
        .map(|(name, more)| (name, pots::game(more)))
        .collect();
        // (with pots of three on the exact table, as the app builds a game now)
        let (_, five) = kinds.last_mut().unwrap();
        five.set_multiway_equity_model(three_way::MODEL).unwrap();
        // a hero who trusts a read by half
        let mut read = pots::game(json!({}));
        (0..60).for_each(|_| read.iterate());
        let maniac = archetypes().into_iter().find(|(name, _)| *name == "Maniac");
        let profile = read.generate_profile(3, &maniac.unwrap().1, "Maniac");
        let profiles = vec![None, None, None, Some(profile.unwrap().0)];
        read.set_table(vec![false; 4], profiles).unwrap();
        (0..60).for_each(|_| read.iterate());
        read.set_hero(Some(1)).unwrap();
        read.set_trust(Some(0.5)).unwrap();
        kinds.push(("a read", read));
        kinds
    }

    /// The gap falls as it does on every deal, whatever the pots pay.
    #[test]
    fn a_share_gets_a_game_as_close() {
        for ((name, mut some), (_, mut every)) in kinds().into_iter().zip(kinds()) {
            assert!(some.has_sampled_pots(), "{name}");
            some.learn_on(Some(&SampleSteps::new(false)));
            let mut after = |rounds: usize| {
                [&mut some, &mut every].map(|s| {
                    (0..rounds).for_each(|_| s.iterate());
                    s.gaps_and_evs().0.iter().sum::<f64>()
                })
            };
            let ([before, _], [some, every]) = (after(60), after(120));
            println!("{name}: {some:.5} on a share, {every:.5} on every deal");
            // (who trusts a read does not play what is best against the real one)
            assert!(
                some < before || name == "a read",
                "{name}: {some} after {before}"
            );
            assert!(some < 1.3 * every + 0.01, "{name}: {some} and {every}");
        }
        // three players have such pots only in a game from before the exact table
        let few = json!({"positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0]});
        let mut few = pots::game(few);
        assert!(few.has_sampled_pots());
        few.set_multiway_equity_model(three_way::MODEL).unwrap();
        assert!(!few.has_sampled_pots());
    }

    /// A check of such a solve finds what one on every deal does, and what is read
    /// after it is on every deal again.
    #[test]
    fn a_check_finds_the_same_gap() {
        for (name, mut s) in kinds() {
            s.learn_on(Some(&SampleSteps::new(false)));
            (0..150).for_each(|_| s.iterate());
            let every = s.gaps_and_evs();
            let some = s.check_accuracy();
            assert_eq!(s.gaps_and_evs(), every, "{name}");
            let off = farthest(&some.0, &every.0).max(farthest(&some.1, &every.1));
            println!("{name}: {off:.1e} bb off");
            assert!(off > 0.0 && off < 1e-5, "{name}: {off}");
            s.learn_on(None);
            assert_eq!(s.check_accuracy(), every, "{name}");
        }
    }

    /// Stopped and picked up from its save a solve ends on the digits of one that
    /// ran through. They are not those of rounds on every deal.
    #[test]
    fn a_solve_is_the_same_in_one_go_or_in_parts() {
        let steps = SampleSteps::new(false);
        let on = |s: &mut PreflopSolver, steps: Option<&SampleSteps>, rounds: u32| {
            s.learn_on(steps);
            (0..rounds).for_each(|_| s.iterate());
        };
        let [mut through, mut parts, mut every] = [(); 3].map(|_| pots::game(json!({})));
        on(&mut through, Some(&steps), 9);
        on(&mut parts, Some(&steps), 4);
        let file = std::env::temp_dir().join(format!("gtopen-share-{}.gtop", std::process::id()));
        parts.save_game(file.to_str().unwrap()).unwrap();
        let mut parts = PreflopSolver::load_game(file.to_str().unwrap(), parts.eq.clone()).unwrap();
        std::fs::remove_file(&file).unwrap();
        on(&mut parts, Some(&steps), 5);
        assert!(parts.arena_snapshot() == through.arena_snapshot());
        on(&mut every, None, 9);
        assert!(every.arena_snapshot() != through.arena_snapshot());
        // and from here on every deal, whatever it learned on before
        on(&mut through, None, 3);
        on(&mut parts, None, 3);
        assert!(parts.arena_snapshot() == through.arena_snapshot());
    }

    /// Which deals a pot reads does not go by the threads that work on it.
    #[test]
    fn a_solve_is_the_same_on_any_number_of_threads() {
        let on = |threads: usize| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
            pool.build().unwrap().install(|| {
                let five = json!({"positions": ["HJ", "CO", "BTN", "SB", "BB"],
                    "posts": [0.0, 0.0, 0.0, 0.5, 1.0]});
                let mut s = pots::game(five);
                s.learn_on(Some(&SampleSteps::new(false)));
                (0..10).for_each(|_| s.iterate());
                (s.check_accuracy(), s.arena_snapshot())
            })
        };
        assert!(on(1) == on(4));
    }

    /// A pot counts for what hangs on it: one of few chips reads as many deals as
    /// any when a prize goes with it.
    #[test]
    fn a_pot_counts_for_what_is_at_stake() {
        let prize = |amount: f64| {
            pots::game(json!({"side_game": {"kind": "seat_prize", "amount": amount, "seat": 2}}))
        };
        let (plain, small, big) = (pots::game(json!({})), prize(1.0), prize(400.0));
        let pots = (0..plain.nodes.len()).filter(|&node| {
            let nd = &plain.nodes[node];
            nd.kind == KIND_POT_SHARE && nd.live.count_ones() == 4
        });
        let stake = |s: &PreflopSolver, node: usize| s.icm.as_ref().unwrap().at_stake(node, 2);
        let mut seen = 0;
        for node in pots {
            let pot = plain.nodes[node].pot;
            assert!(plain.icm.is_none());
            let (small, big) = (stake(&small, node), stake(&big, node));
            assert!(small > pot && big > 300.0, "{pot} {small} {big}");
            seen += 1;
        }
        assert!(seen > 3, "{seen} pots");
    }
}
