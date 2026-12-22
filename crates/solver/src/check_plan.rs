//! When a solve should measure its accuracy.
//!
//! A check never changes a solve, but it costs as much as some rounds, and a
//! solve only learns that it is done from a check. So it pays to look rarely
//! while the target is far away and closely when it is near. A solve's gap
//! falls roughly as a power of the round count, so a line through the last
//! checks (both on a log scale) says about when the target will be met; the
//! next check goes most of the way there.
//!
//! The plan reads nothing but rounds and gaps, never the clock: the same solve
//! must stop at the same round on every machine and on every run. What a check
//! costs is a fixed number of rounds for each kind of solve, measured once.
//!
//! A solve still ends only on a check that meets its target. The spacings
//! were tried on recorded solves (`tools/research/check_timing.py`).

use std::time::{Duration, Instant};

/// How far of the way to the expected round the next check goes.
const REACH: f64 = 0.85;
/// The slope is read between the last check and one at this share of its round.
const WINDOW: f64 = 0.75;
/// The rounds may grow by this much between two checks.
const STRETCH: f64 = 0.5;
/// How well the expected round is known when it is close, as a share of it.
const DOUBT: f64 = 0.03;

/// Rounds until the next check of a solve that is at its target and still
/// waits for something else (a fit).
const WAIT: f64 = 10.0;
/// The first check of a postflop solve, counted from its first round.
const POSTFLOP_FIRST: u32 = 20;
/// The first check of a solve that starts from an earlier answer, and at
/// least this many rounds after any start.
const POSTFLOP_AGAIN: u32 = 10;
/// Below this gap a preflop solve on the card learns on every sample
/// (`ROTATE_ABOVE_GAP`), so the solve wants to know when it gets there.
pub const SWITCH_GAP: f64 = 0.01;
/// Leafnet's first refresh: a preflop gap means little before it.
const PREFLOP_FIRST: u32 = 50;

/// How a preflop solve runs, as far as its accuracy checks go.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PreflopLooks {
    /// On the processor.
    Processor,
    /// On the card, learning on a rotating share of the samples: the rounds
    /// are short next to a check, which always takes every sample.
    CardOnAShare,
    /// On the card, learning on every sample.
    Card,
    /// On the card with the net on the processor (large-game mode): a check
    /// costs a pass of the net unless one is due at that round anyway.
    NetOnProcessor,
}

impl PreflopLooks {
    /// What a check costs, in rounds.
    pub fn cost(self) -> f64 {
        match self {
            PreflopLooks::Processor => 1.4,
            PreflopLooks::CardOnAShare => 8.0,
            PreflopLooks::Card => 2.0,
            PreflopLooks::NetOnProcessor => 14.0,
        }
    }

    fn grid(self) -> u32 {
        match self {
            PreflopLooks::NetOnProcessor => 50,
            _ => 10,
        }
    }
}

/// When one solve checks its accuracy next.
#[derive(Debug, Clone)]
pub struct CheckPlan {
    /// Gaps the solve wants to notice, falling; the last one is its target.
    marks: Vec<f64>,
    /// What a check costs, in rounds.
    cost: f64,
    /// Rounds from the start to the first check.
    first: u32,
    /// Rounds from a restart to the first check.
    again: u32,
    /// Checks fall on multiples of this many rounds.
    grid: u32,
    /// A caller's own fixed spacing instead of a plan.
    fixed: Option<u32>,
    /// The checks since the start: (round, gap).
    seen: Vec<(u32, f64)>,
    base: u32,
    next: u32,
}

impl CheckPlan {
    /// A plan for a solve that stands at round `base`. `marks`: the target,
    /// and before it any larger gap at which the solve changes its ways.
    pub fn new(base: u32, marks: &[f64], cost: f64, first: u32, grid: u32) -> CheckPlan {
        let mut marks = marks.to_vec();
        marks.sort_by(|a, b| b.total_cmp(a));
        let mut plan = CheckPlan {
            marks,
            cost,
            first,
            again: first,
            grid: grid.max(1),
            fixed: None,
            seen: Vec::new(),
            base,
            next: 0,
        };
        plan.start(first);
        plan
    }

    /// Two players after the flop; `target` in % of the pot.
    pub fn postflop(base: u32, target: f64, card: bool) -> CheckPlan {
        let first = POSTFLOP_FIRST.saturating_sub(base).max(POSTFLOP_AGAIN);
        let mut plan = CheckPlan::new(base, &[target], if card { 0.4 } else { 0.9 }, first, 1);
        plan.again = POSTFLOP_AGAIN;
        plan
    }

    /// Three players after the flop; `target` in % of the pot.
    pub fn three_player(base: u32, target: f64, card: bool) -> CheckPlan {
        let first = POSTFLOP_FIRST.saturating_sub(base).max(POSTFLOP_AGAIN);
        CheckPlan::new(base, &[target], if card { 2.0 } else { 3.5 }, first, 1)
    }

    /// The Preflop Lab; `target` is the summed gap in bb.
    pub fn preflop(base: u32, target: f64, looks: PreflopLooks) -> CheckPlan {
        let marks = [target.max(SWITCH_GAP), target];
        CheckPlan::new(base, &marks, looks.cost(), PREFLOP_FIRST, looks.grid())
    }

    /// Check every `rounds` rounds instead (a caller that asks for its own spacing).
    pub fn every(mut self, rounds: Option<u32>) -> CheckPlan {
        self.fixed = rounds.map(|n| n.max(1));
        self.start(self.first);
        self
    }

    fn start(&mut self, first: u32) {
        self.next = match self.fixed {
            Some(n) => self.base.saturating_add(n),
            None => self.on_grid(self.base, first as f64),
        };
    }

    /// The averages started again at round `base`: earlier checks say nothing now.
    pub fn restart(&mut self, base: u32) {
        self.base = base;
        self.seen.clear();
        self.start(self.again);
    }

    /// From here on a check costs this many rounds.
    pub fn set_cost(&mut self, cost: f64) {
        self.cost = cost;
    }

    /// Whether the solve should check now that `round` is done.
    pub fn due(&self, round: u32) -> bool {
        round >= self.next
    }

    /// A check at `round` found this gap: plan the next one.
    pub fn measured(&mut self, round: u32, gap: f64) {
        self.next = match self.fixed {
            Some(n) => round.saturating_add(n),
            None => self.on_grid(round, self.step(round, gap)),
        };
        self.seen.push((round, gap));
    }

    fn on_grid(&self, from: u32, step: f64) -> u32 {
        let to = from as f64 + step.max(1.0);
        let grid = self.grid as f64;
        // never the same round again
        ((to / grid).round() * grid).max(((from / self.grid) + 1) as f64 * grid) as u32
    }

    /// Rounds from a check at `round` to the next one.
    fn step(&self, round: u32, gap: f64) -> f64 {
        let n = round as f64;
        let near = (2.0 * self.cost * DOUBT * n).sqrt().max(1.0);
        let far = (STRETCH * n).max(self.first as f64);
        let Some(&mark) = self.marks.iter().find(|&&m| gap > m) else {
            return WAIT;
        };
        let Some(expected) = self.expected(round, gap, mark) else {
            // no slope yet, or the gap went up
            return (far / 2.0).max(near);
        };
        (REACH * (expected - n)).clamp(near, far.max(near))
    }

    /// The round at which the gap is expected to reach `mark`.
    fn expected(&self, round: u32, gap: f64, mark: f64) -> Option<f64> {
        let mut from = None;
        for &(n, g) in self.seen.iter().rev() {
            if g > gap {
                from = Some((n, g));
                if (n as f64) <= WINDOW * round as f64 {
                    break;
                }
            }
        }
        let (n, g) = from?;
        let power = (g / gap).ln() / (round as f64 / n as f64).ln();
        Some(round as f64 * (gap / mark).powf(1.0 / power.clamp(1.0, 4.0)))
    }
}

/// Copies of a running solve from the card for the reader to browse. They
/// change nothing in the solve, so unlike the checks they go by the clock:
/// a small share of the time, whatever the size of the solve.
#[derive(Debug)]
pub struct CopyPace {
    last: Instant,
    wait: Duration,
}

impl Default for CopyPace {
    fn default() -> Self {
        CopyPace::new()
    }
}

impl CopyPace {
    /// Never more often than this.
    const LEAST: Duration = Duration::from_secs(1);
    /// Solving time for each second of copying.
    const SOLVING: u32 = 20;

    pub fn new() -> CopyPace {
        CopyPace {
            last: Instant::now(),
            wait: CopyPace::LEAST,
        }
    }

    /// As if the last copy were long ago (tests).
    #[doc(hidden)]
    pub fn waited_since_the_start() -> CopyPace {
        CopyPace {
            last: Instant::now(),
            wait: Duration::ZERO,
        }
    }

    pub fn due(&self) -> bool {
        self.last.elapsed() >= self.wait
    }

    /// Make a copy, timing it. The card must have finished its queued rounds.
    pub fn copied<T>(&mut self, copy: impl FnOnce() -> T) -> T {
        let t = Instant::now();
        let out = copy();
        self.wait = CopyPace::LEAST.max(t.elapsed() * CopyPace::SOLVING);
        self.last = Instant::now();
        out
    }

    /// The solve was copied for another reason just now.
    pub fn fresh(&mut self) {
        self.last = Instant::now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rounds a plan checks at on a solve whose gap is `gap(round)`.
    fn checks(mut plan: CheckPlan, target: f64, gap: impl Fn(u32) -> f64) -> Vec<u32> {
        let mut out = Vec::new();
        for round in plan.base + 1..=100_000 {
            if plan.due(round) {
                out.push(round);
                if gap(round) <= target {
                    return out;
                }
                plan.measured(round, gap(round));
            }
        }
        panic!("never at {target}: {out:?}");
    }

    #[test]
    fn a_smooth_solve_is_caught_near_its_target_with_few_checks() {
        for power in [1.0, 1.3, 2.0] {
            for met in [57u32, 140, 333, 900, 2500] {
                let target = 0.3;
                let gap = |n: u32| target * (met as f64 / n as f64).powf(power);
                let seen = checks(CheckPlan::postflop(0, target, true), target, gap);
                let end = *seen.last().unwrap();
                assert!(
                    end >= met && end as f64 <= met as f64 * 1.05 + 1.0,
                    "{met}: {seen:?}"
                );
                assert!(seen.len() <= 16, "{met}: {seen:?}");
            }
        }
    }

    #[test]
    fn a_bumpy_solve_still_ends_on_a_check_that_meets_the_target() {
        let gap = |n: u32| 30.0 / n as f64 * (1.0 + 0.2 * (n as f64 / 7.0).sin());
        for target in [1.0, 0.3, 0.05] {
            let end = *checks(CheckPlan::postflop(0, target, false), target, gap)
                .last()
                .unwrap();
            // the bumps are a fifth of the gap either way
            let latest = 1.25 * 30.0 / target;
            assert!(gap(end) <= target && end as f64 <= latest, "{latest} {end}");
        }
    }

    #[test]
    fn no_target_flat_and_odd_gaps_keep_checking() {
        for gap in [0.0, 1e-300, 1.0, f64::INFINITY, f64::NAN] {
            for target in [0.0, 0.005] {
                let mut plan = CheckPlan::preflop(0, target, PreflopLooks::Card);
                let mut last = 0;
                for _ in 0..12 {
                    let round = (last + 1..).find(|&n| plan.due(n)).unwrap();
                    assert!(
                        round <= last + 50.max(last),
                        "{gap} {target}: {last} {round}"
                    );
                    plan.measured(round, gap);
                    last = round;
                }
            }
        }
    }

    #[test]
    fn preflop_looks_for_the_switch_and_then_for_the_target() {
        let gap = |n: u32| 0.01 * (700.0 / n as f64).powi(2);
        let seen = checks(
            CheckPlan::preflop(0, 0.005, PreflopLooks::CardOnAShare),
            0.005,
            gap,
        );
        assert_eq!(seen[0], 50, "{seen:?}");
        let switch = seen.iter().find(|&&n| gap(n) <= SWITCH_GAP).unwrap();
        assert!((700..=750).contains(switch), "{seen:?}");
        assert!((990..=1050).contains(seen.last().unwrap()), "{seen:?}");
        assert!(seen.iter().all(|n| n % 10 == 0), "{seen:?}");
        // the net on the processor: only where it runs anyway
        let seen = checks(
            CheckPlan::preflop(0, 0.005, PreflopLooks::NetOnProcessor),
            0.005,
            gap,
        );
        assert!(seen.iter().all(|n| n % 50 == 0), "{seen:?}");
    }

    #[test]
    fn a_fixed_spacing_is_kept_to_the_round() {
        let mut plan = CheckPlan::postflop(7, 0.0, true).every(Some(10));
        let mut seen = Vec::new();
        for round in 8..60 {
            if plan.due(round) {
                seen.push(round);
                plan.measured(round, 1.0 / round as f64);
            }
            if round == 40 {
                plan.restart(40);
            }
        }
        assert_eq!(seen, [17, 27, 37, 50]);
    }

    #[test]
    fn a_restart_looks_again_soon() {
        let mut plan = CheckPlan::postflop(0, 0.3, true);
        plan.measured(400, 0.4);
        plan.restart(20);
        assert!(!plan.due(29) && plan.due(30));
    }

    #[test]
    fn copies_wait_in_proportion_to_what_they_cost() {
        let mut pace = CopyPace::new();
        assert!(!pace.due());
        pace.copied(|| std::thread::sleep(Duration::from_millis(100)));
        assert!(pace.wait >= Duration::from_secs(2) && !pace.due());
        assert!(CopyPace::waited_since_the_start().due());
    }
}
