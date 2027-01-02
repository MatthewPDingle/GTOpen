//! About how long a running solve still takes, for the pages that show it.
//!
//! A solve ends on the accuracy check that meets its target, or after its last
//! round. Its own checks say best when that will be, so this needs nothing from
//! the solve loops but the list of checks they keep for the page anyway, and is
//! worked out when a page asks for the status.
//!
//! It reads the clock, so nothing in a solve may go by it: the same solve must
//! stop at the same round on every machine (`check_plan.rs`).

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Instant,
};

use solver::preflop::{
    sample_share::deals_on_processor,
    sample_steps::{SampleSteps, STEPS},
};

/// The gap falls with the round count to about the first power until `TURN`
/// steps of the checks' grid (round 100 after the flop, 500 in the Preflop Lab)
/// and to the second one from there, whatever is solved. That says more than
/// the solve's own slope, which goes up and down from check to check (measured:
/// docs/agents/solving.md)...
const POSTFLOP: [f64; 2] = [2.0, 1.6];
/// (a two-player flop that is solved from nothing falls like a game there)
const PREFLOP: [f64; 2] = [2.2, 1.8];
const TURN: f64 = 10.0;
/// ...but once a solve should be on its later way, one whose gap fell by less
/// than 1/2.5 of that lately goes by what it shows itself. One that gets no
/// nearer takes all the rounds it may.
const SLOW: f64 = 2.5;
/// A game with many seats is no nearer after its first hundred rounds. They do
/// not count: those up to the last check that still found this share of the
/// largest gap.
const STILL: f64 = 0.7;
/// "Lately" is from a check at this share of the last one's round on.
const WINDOW: f64 = 0.5;
/// The checks of the first rounds say little. In a new game of the Preflop Lab
/// those are three steps of the grid: until its third check, at round 250.
const EARLY: u32 = 20;
const EARLY_STEPS: u32 = 3;
/// A game in the Preflop Lab learns on a share of the sample deals, and on more of
/// them the closer it gets (`SampleSteps`). A round takes about as long as this many
/// deals more than it reads, checks included: on a graphics card, and on the
/// processor...
const BESIDES: f64 = 128.0;
const BESIDES_ON_PROCESSOR: f64 = 2500.0;
/// ...and under this gap (bb) their noise holds the game up: after `TURN` the
/// gap falls to this power of the round count only (docs/agents/solving.md).
const NOISY: f64 = 0.015;
const HELD_UP: f64 = 1.25;
/// What the rounds before the last step say about it counts for this many of
/// the new ones.
const GUESSED_ROUNDS: f64 = 5.0;

/// An accuracy check: the round, the gap it found, and when it was over.
pub(crate) type Check = (u32, f64, Instant);

/// How a game in the Preflop Lab learns on the sample deals.
#[derive(Clone, Debug)]
struct Samples {
    steps: SampleSteps,
    on_card: bool,
    /// The deals a round read before the last step.
    before: u32,
    /// When that step was.
    since: Instant,
}

impl Samples {
    /// What a round takes at a step of so many deals, next to one at others.
    fn effort(&self, samples: u32) -> f64 {
        if self.on_card {
            samples as f64 + BESIDES
        } else {
            deals_on_processor(samples) as f64 + BESIDES_ON_PROCESSOR
        }
    }
}

/// What ends a solve.
#[derive(Clone, Debug, Default)]
pub(crate) struct Run {
    /// The gap it is to get down to, in the unit of its checks.
    target: f64,
    /// The rounds it may take.
    rounds: u32,
    /// Near its end it checks every so many rounds.
    every: u32,
    /// A game in the Preflop Lab.
    preflop: bool,
    /// A flop of two players.
    flop: bool,
    /// Checks from before say nothing about the rounds to come...
    since: Option<Instant>,
    /// ...but the rounds it may take still count from this one.
    start: Option<u32>,
    /// (only where a game can learn on a share of the samples)
    samples: Option<Samples>,
    /// Set as soon as somebody presses STOP.
    stop: Arc<AtomicBool>,
}

impl Run {
    pub(crate) fn new(target: f64, rounds: u32, every: u32, stop: &Arc<AtomicBool>) -> Run {
        Run {
            target,
            rounds,
            every: every.max(1),
            preflop: false,
            flop: false,
            since: None,
            start: None,
            samples: None,
            stop: stop.clone(),
        }
    }

    /// The same for a game in the Preflop Lab.
    pub(crate) fn preflop(self) -> Run {
        Run {
            preflop: true,
            ..self
        }
    }

    /// The same for a flop of two players.
    pub(crate) fn flop(self, flop: bool) -> Run {
        Run { flop, ..self }
    }

    /// Its rounds take another time from now on: the graphics card gave up and
    /// the processor goes on, or a check of the solve before it is still on
    /// show. The rounds it may take count from round `start`.
    pub(crate) fn new_pace(&mut self, start: u32) {
        self.since = Some(Instant::now());
        self.start = Some(start);
        self.samples = None;
    }

    /// From the check that is just over on, a game in the Preflop Lab learns on
    /// these sample deals, on a graphics card or on the processor.
    pub(crate) fn learns_on(&mut self, steps: &SampleSteps, on_card: bool) {
        let now = steps.samples();
        let (before, since) = match &self.samples {
            Some(s) if s.steps.samples() == now => (s.before, s.since),
            Some(s) => (s.steps.samples(), Instant::now()),
            None => (now, Instant::now()),
        };
        self.samples = Some(Samples {
            steps: steps.clone(),
            on_card,
            before,
            since,
        });
    }

    /// Seconds until it ends, now that it has played `round` rounds, or None
    /// while nobody can say. `checks` are those since it began, or since its
    /// averages last began again. `at`: when that round was over, if the caller
    /// knows it.
    pub(crate) fn left(
        &self,
        round: u32,
        at: Option<Instant>,
        checks: impl Iterator<Item = Check>,
    ) -> Option<f64> {
        let checks: Vec<Check> = checks.filter(|c| Some(c.2) >= self.since).collect();
        let (&(first, ..), &(last, gap, checked)) = (checks.first()?, checks.last()?);
        // the first check comes one step after the start, in a new game of the
        // Preflop Lab two
        let fresh = first <= 2 * self.every;
        let early = if self.preflop && fresh {
            EARLY_STEPS * self.every
        } else {
            EARLY
        };
        // (at its target and still running: it waits for something else)
        let done = gap.is_nan() || gap <= self.target;
        if last < first + early || done || self.stop.load(Ordering::Relaxed) {
            return None;
        }
        // (with a quick first pass or from an earlier answer a flop is not fresh)
        let [usual, usual_later] = if self.preflop || (self.flop && fresh) {
            PREFLOP
        } else {
            POSTFLOP
        };
        // the check at round `to` or the last one before it
        let check_at = |to: f64| *(checks.iter().rfind(|c| c.0 as f64 <= to)).unwrap_or(&checks[0]);
        let (from, was, _) = check_at(WINDOW * last as f64);
        let start = match self.start {
            // (a lock can take the round count back behind it)
            Some(start) if start < first => start,
            _ if fresh => 0,
            _ => first - self.every,
        };
        let high = STILL * checks.iter().map(|c| c.1).fold(0.0, f64::max);
        let still = (checks.iter())
            .rfind(|c| fresh && c.1 >= high)
            .map_or(0, |c| c.0 - first);
        let [last, from, still, every] = [last, from, still, self.every].map(f64::from);
        let (counts, turn) = (last - still, TURN * every);
        let at_most = |usual: f64| {
            if counts < turn {
                return usual;
            }
            let lately = (was / gap).ln() / (last / from).ln();
            (SLOW * lately).clamp(0.01, usual)
        };
        // The rounds that count once it got from one gap to another: on a log
        // scale, how far the gap has to fall, and the rounds for it.
        let fallen = |counts: f64, from: f64, to: f64, later: f64| {
            let fall = (from / to).ln();
            let before = (fall / usual).min((turn / counts).ln().max(0.0));
            counts * (before + (fall - before * usual) / later).exp()
        };
        // the round it gets down to a gap at: as usual to where the noise of
        // the sample deals tells, and slower from there...
        let noisy = self.samples.as_ref().map_or(0.0, |_| NOISY.min(gap));
        let met = |goal: f64| {
            let mut counts = fallen(counts, gap, goal.max(noisy), at_most(usual_later));
            if goal < noisy {
                counts = fallen(counts, noisy, goal, at_most(HELD_UP));
            }
            still + counts
        };
        // ...where only a check can find it, or its last one
        let on_grid = |met: f64| {
            let steps = ((met - last) / every).ceil().max(1.0);
            (last + steps * every).min(start as f64 + self.rounds as f64)
        };
        // What a round takes: the second half of the rounds so far. In the
        // Preflop Lab rounds get quicker as fewer lines are still played, and
        // the next check can be 200 of them away: the last stretch, up to now.
        let round = round as f64;
        let (to, at) = match at {
            Some(at) if round > last => (round, at),
            _ => (last, checked),
        };
        let stretch = if self.preflop {
            to - every
        } else {
            WINDOW * last
        };
        // Only rounds like those it plays now: on as many sample deals.
        let alike = (self.samples.as_ref())
            .map_or(0, |s| checks.partition_point(|&(.., over)| over < s.since));
        let (other, alike) = checks.split_at(alike);
        let &(from, _, since) = (alike.iter().rfind(|c| c.0 as f64 <= stretch)).or(alike.first())?;
        let (played, took) = (to - from as f64, (at - since).as_secs_f64());
        let pace = match (other.last(), alike[0]) {
            // While there are few of them, the last ones before say something
            // about it, too.
            (Some(&(from, _, since)), (to, _, at)) if played < every => {
                let theirs = (at - since).as_secs_f64() / (to as f64 - from as f64).max(1.0);
                let guess = (self.samples.as_ref()).map_or(theirs, |s| {
                    theirs * s.effort(s.steps.samples()) / s.effort(s.before)
                });
                (GUESSED_ROUNDS * guess + took) / (GUESSED_ROUNDS + played)
            }
            _ => took / played,
        };
        let Some(samples) = &self.samples else {
            return Some((on_grid(met(self.target)) - round).max(1.0) * pace);
        };
        // Every stretch down to the next step takes what its deals take.
        let steps = &samples.steps;
        let (mut at, mut left) = (round, 0.0);
        for goal in (STEPS.iter().map(|s| s.0))
            .filter(|&step| step < gap && step > self.target)
            .chain([self.target])
        {
            let to = on_grid(met(goal)).max(at);
            left += (to - at) * samples.effort(steps.at(goal)) / samples.effort(steps.samples());
            at = to;
        }
        Some(left.max(1.0) * pace)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn run(target: f64, rounds: u32) -> Run {
        Run::new(target, rounds, 10, &Arc::default())
    }

    fn lab_run(target: f64) -> Run {
        Run::new(target, 3000, 50, &Arc::default()).preflop()
    }

    /// Checks at these rounds of a solve whose gap is `gap(round)` and whose
    /// rounds take two seconds.
    fn checks(rounds: &[u32], gap: impl Fn(u32) -> f64) -> Vec<Check> {
        let began = Instant::now();
        let at = |n: u32| began + Duration::from_secs(2 * n as u64);
        rounds.iter().map(|&n| (n, gap(n), at(n))).collect()
    }

    /// The rounds it says are left right after the last check.
    fn rounds_left(run: &Run, checks: &[Check]) -> Option<f64> {
        run.left(checks.last()?.0, None, checks.iter().copied())
            .map(|secs| secs / 2.0)
    }

    #[test]
    fn a_solve_that_goes_as_usual_ends_when_it_says() {
        for met in [57u32, 143, 333, 904] {
            // (to the power of 2 until round 100, of 1.6 from there)
            let fallen = |n: u32| (n.min(100) as f64).powi(2) * (n.max(100) as f64).powf(1.6);
            let gap = |n: u32| 0.3 * fallen(met) / fallen(n);
            let end = met.div_ceil(10) as f64 * 10.0;
            let rounds = [10, 20, 30, 45, 70, 110, 150, 190, 230, 270, 310];
            for n in 3..=rounds.len() {
                let last = rounds[n - 1];
                if last as f64 >= end {
                    break;
                }
                let left = rounds_left(&run(0.3, 1000), &checks(&rounds[..n], gap)).unwrap();
                // (a check stands on the grid here, but for the one at 45)
                assert!(
                    (last as f64 + left - end).abs() < 10.0,
                    "{met} {last} {left}"
                );
            }
        }
    }

    /// A solve that goes on from round 400 falls little from check to check.
    #[test]
    fn a_solve_that_goes_on_does_not_stand_still() {
        let gap = |n: u32| 0.3 * (853.0 / n as f64).powf(1.6);
        for rounds in [&[410, 420, 430][..], &[410, 420, 430, 470, 510]] {
            let last = rounds[rounds.len() - 1] as f64;
            let left = rounds_left(&run(0.3, 1000), &checks(rounds, gap)).unwrap();
            assert_eq!(last + left, 860.0);
        }
    }

    /// Solves as they went: the gap each check found, the target, and the round
    /// it was met at.
    #[test]
    fn it_is_right_to_about_a_third_for_real_solves() {
        type Seen = &'static [(u32, f64)];
        let turn: Seen = &[
            (10, 14.0),
            (20, 6.46),
            (30, 2.24),
            (50, 0.749),
            (80, 0.241),
            (110, 0.121),
        ];
        let three: Seen = &[
            (10, 17.0),
            (20, 7.36),
            (30, 3.47),
            (50, 1.13),
            (80, 0.374),
            (120, 0.178),
        ];
        let four: Seen = &[
            (10, 5.32),
            (20, 2.72),
            (30, 2.08),
            (50, 1.12),
            (80, 0.399),
            (120, 0.161),
        ];
        // solved again after a lock
        let lock: Seen = &[
            (30, 22.3),
            (40, 11.0),
            (60, 3.78),
            (90, 1.09),
            (130, 0.514),
            (170, 0.335),
        ];
        // the Preflop Lab: four players with 100bb, six with 40bb, and six with
        // 20bb and with 15bb who may limp
        let lab: Seen = &[
            (100, 0.369),
            (150, 0.176),
            (250, 0.056),
            (400, 0.0222),
            (550, 0.0127),
        ];
        let six: Seen = &[(100, 0.397), (150, 0.133), (250, 0.027), (400, 0.0073)];
        let limps: Seen = &[
            (100, 0.273),
            (150, 0.237),
            (250, 0.0597),
            (400, 0.0171),
            (500, 0.00933),
        ];
        let short: Seen = &[
            (100, 0.254),
            (150, 0.149),
            (250, 0.0454),
            (400, 0.0127),
            (450, 0.0092),
        ];
        for (name, seen, target, met) in [
            ("turn", turn, 0.1, 130),
            ("three", three, 0.1, 170),
            ("four", four, 0.1, 160),
            ("lock", lock, 0.2, 260),
            ("lab", lab, 0.005, 1000),
            ("six", six, 0.005, 500),
            ("limps", limps, 0.005, 650),
            ("short", short, 0.005, 600),
        ] {
            let (run, early) = if target < 0.01 {
                (lab_run(target), 150)
            } else {
                (run(target, 3000), 20)
            };
            let rounds: Vec<u32> = seen.iter().map(|c| c.0).collect();
            let all = checks(&rounds, |n| seen.iter().find(|c| c.0 == n).unwrap().1);
            for n in 2..=all.len() {
                let last = rounds[n - 1];
                let left = rounds_left(&run, &all[..n]);
                assert_eq!(left.is_some(), last >= rounds[0] + early, "{name} {last}");
                if let Some(left) = left {
                    let off = left / (met - last) as f64;
                    assert!((0.7..1.45).contains(&off), "{name} at {last}: {off}");
                }
            }
        }
    }

    /// Flops of two players that were solved from nothing, as they went: each
    /// check, and the round the solve ended at. With the powers of a turn the
    /// guess is a third too long on average, and up to twice.
    #[test]
    fn a_flop_from_nothing_falls_faster() {
        let ks7h2d: &[(u32, f64)] = &[(10, 60.9), (20, 15.6), (30, 9.51), (50, 3.02), (80, 0.725)];
        let jh9h4c: &[(u32, f64)] = &[(10, 42.1), (20, 12.7), (30, 5.64), (50, 1.73), (80, 0.549)];
        let six_high: &[(u32, f64)] = &[(10, 57.9), (20, 29.0), (30, 12.8), (50, 4.09), (80, 1.12)];
        for (seen, met) in [(ks7h2d, 120), (jh9h4c, 110), (six_high, 140)] {
            let rounds: Vec<u32> = seen.iter().map(|c| c.0).collect();
            let all = checks(&rounds, |n| seen.iter().find(|c| c.0 == n).unwrap().1);
            for n in 3..=all.len() {
                let off =
                    |run: &Run| rounds_left(run, &all[..n]).unwrap() / (met - rounds[n - 1]) as f64;
                let (flop, turn) = (off(&run(0.3, 1000).flop(true)), off(&run(0.3, 1000)));
                assert!((0.8..1.6).contains(&flop), "{met} {n}: {flop}");
                assert!(flop < turn, "{met} {n}: {flop} {turn}");
            }
        }
        // one that goes on from an earlier answer is no different from a turn
        let on = checks(&[30, 40, 60], |n| 3000.0 / (n * n) as f64);
        let left = |flop| rounds_left(&run(0.3, 1000).flop(flop), &on);
        assert_eq!(left(true), left(false));
    }

    /// Checks of the Preflop Lab can be 200 rounds apart, and its rounds get
    /// quicker meanwhile.
    #[test]
    fn in_the_lab_a_round_takes_what_it_takes_now() {
        let seen = checks(&[100, 150, 250], |n| 1000.0 / (n * n) as f64);
        let (run, checked) = (lab_run(0.005), seen[2].2);
        let left = |round, at| run.left(round, at, seen.iter().copied()).unwrap();
        // (two seconds a round so far, one from there on)
        let at = |round: u32| Some(checked + Duration::from_secs(round as u64 - 250));
        let ends = 250.0 + left(250, None) / 2.0;
        assert_eq!(left(300, at(300)), ends - 300.0);
        assert_eq!(left(300, None), 2.0 * (ends - 300.0));
        // soon after the check most of the last stretch was before it
        let pace = (2.0 * 100.0 + 10.0) / 110.0;
        assert!((left(260, at(260)) - pace * (ends - 260.0)).abs() < 1e-6);
    }

    #[test]
    fn a_lab_game_that_goes_on_says_it_at_its_second_check() {
        let gap = |n: u32| 0.005 * (900.0 / n as f64).powf(1.8);
        assert_eq!(rounds_left(&lab_run(0.005), &checks(&[550], gap)), None);
        let left = rounds_left(&lab_run(0.005), &checks(&[550, 600], gap)).unwrap();
        assert!((left - 300.0).abs() <= 50.0, "{left}");
    }

    /// A game of the Preflop Lab on a card, as it stands after these checks:
    /// (round, gap, seconds).
    fn on_a_card(prizes: bool, target: f64, seen: &[(u32, f64, f64)]) -> (Run, Vec<Check>) {
        let began = Instant::now();
        let mut run = lab_run(target);
        let mut steps = SampleSteps::new(prizes);
        let (mut before, mut since) = (steps.samples(), began);
        let mut all = vec![];
        for &(round, gap, secs) in seen {
            let at = began + Duration::from_secs_f64(secs);
            let was = steps.samples();
            if steps.measured(round, gap) != was {
                (before, since) = (was, at);
            }
            all.push((round, gap, at));
        }
        run.samples = Some(Samples {
            steps,
            on_card: true,
            before,
            since,
        });
        (run, all)
    }

    /// Games as they went on a T4: each check, with the second it was over at.
    /// The last one met the target.
    #[test]
    fn on_a_card_it_counts_the_slower_rounds_to_come() {
        let six: &[(u32, f64, f64)] = &[
            (100, 0.455, 11.4),
            (150, 0.235, 12.1),
            (250, 0.123, 13.4),
            (400, 0.0457, 15.3),
            (600, 0.02, 17.6),
            (800, 0.0134, 19.9),
            (900, 0.0113, 21.5),
            (950, 0.0105, 22.5),
            (1000, 0.00968, 23.4),
            (1200, 0.00787, 26.5),
            (1400, 0.00631, 29.5),
            (1600, 0.00545, 32.6),
            (1700, 0.00489, 35.1),
        ];
        let limps: &[(u32, f64, f64)] = &[
            (100, 1.34, 6.1),
            (150, 0.571, 9.2),
            (250, 0.196, 14.3),
            (400, 0.096, 21.5),
            (600, 0.0374, 30.4),
            (800, 0.0196, 39.1),
            (1000, 0.0139, 47.8),
            (1150, 0.0107, 56.1),
            (1200, 0.00971, 59.5),
            (1400, 0.00705, 69.9),
            (1600, 0.00573, 80.4),
            (1700, 0.00573, 87.9),
            (1850, 0.00519, 98.9),
            (1900, 0.00525, 103.3),
            (1950, 0.00518, 107.7),
            (2000, 0.0049, 112.1),
        ];
        let short: &[(u32, f64, f64)] = &[
            (100, 0.154, 1.4),
            (150, 0.0581, 2.0),
            (250, 0.015, 3.0),
            (300, 0.00953, 3.6),
            (350, 0.00636, 4.3),
            (400, 0.00454, 4.9),
        ];
        let bounties: &[(u32, f64, f64)] = &[
            (100, 0.201, 1.6),
            (150, 0.0903, 2.3),
            (250, 0.0325, 3.5),
            (400, 0.0144, 5.3),
            (450, 0.0122, 6.0),
            (500, 0.0107, 6.7),
            (550, 0.00939, 7.4),
            (750, 0.00693, 9.8),
            (900, 0.00578, 11.6),
            (1000, 0.00479, 13.4),
        ];
        for (name, prizes, seen) in [
            ("six", false, six),
            ("limps", false, limps),
            ("short", false, short),
            ("bounties", true, bounties),
        ] {
            let ends = seen[seen.len() - 1].2;
            let mut off = vec![];
            for n in 2..seen.len() {
                let (run, all) = on_a_card(prizes, 0.005, &seen[..n]);
                let (last, _, secs) = seen[n - 1];
                let left = run.left(last, None, all.into_iter());
                assert_eq!(left.is_some(), last >= 250, "{name} {last}");
                off.extend(left.map(|left| (left / (ends - secs)).ln().abs()));
            }
            // (limps: its gap stands still for a while near the end)
            let worst = off.iter().fold(0.0, |a: f64, b| a.max(*b)).exp();
            let usual = (off.iter().sum::<f64>() / off.len() as f64).exp();
            assert!(worst < 2.5 && usual < 1.45, "{name}: {usual}, {worst}");
        }
    }

    #[test]
    fn on_a_card_every_stretch_takes_what_its_deals_take() {
        // 32 deals until round 600, 64 to 0.006 bb (round 903), 128 to the target
        // (round 1045); rounds of two seconds so far
        let gap = |n: u32| 0.01 * (600.0 / n as f64).powf(HELD_UP);
        let seen = [100, 150, 250, 400, 600].map(|n| (n, gap(n), 2.0 * n as f64));
        let (run, all) = on_a_card(false, 0.005, &seen);
        let effort = |deals| run.samples.as_ref().unwrap().effort(deals);
        let now = effort(64);
        let rounds = |played: f64| 350.0 - played + 100.0 * effort(128) / now;
        let left = |round, at| run.left(round, at, all.iter().copied()).unwrap();
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-6, "{a} {b}");
        near(left(600, None), rounds(0.0) * 2.0 * now / effort(32));
        // after a while by what the new rounds take: four seconds
        let later = |all: &[Check]| Some(all[4].2 + Duration::from_secs(200));
        near(left(650, later(&all)), rounds(50.0) * 4.0);
        // to a target above the next step they all read as many
        let (run, all) = on_a_card(false, 0.0075, &seen);
        let left = run.left(650, later(&all), all.iter().copied()).unwrap();
        near(left, 150.0 * 4.0);
    }

    #[test]
    fn rounds_count_from_the_check_that_changed_how_it_learns() {
        let mut run = lab_run(0.005);
        let mut steps = SampleSteps::new(false);
        let mut learns = |round, gap| {
            steps.measured(round, gap);
            run.learns_on(&steps, true);
            let s = run.samples.as_ref().unwrap();
            (s.before, s.steps.samples(), s.since)
        };
        let (before, now, since) = learns(100, 0.5);
        assert_eq!((before, now), (32, 32));
        assert_eq!(learns(150, 0.2), (32, 32, since));
        let (before, now, later) = learns(250, 0.01);
        assert!((before, now) == (32, 64) && later > since);
        // the processor goes on, and its next check says how
        run.new_pace(0);
        assert!(run.samples.is_none());
        run.learns_on(&steps, false);
        let s = run.samples.as_ref().unwrap();
        let effort = [32, 64, 256, 1024].map(|deals| s.effort(deals));
        assert!(effort.is_sorted() && effort[0] < effort[1] && effort[2] == effort[3]);
    }

    #[test]
    fn nothing_is_said_before_there_is_something_to_go_by() {
        let gap = |n: u32| 100.0 / n as f64;
        let said = |rounds: &[u32]| rounds_left(&run(0.3, 1000), &checks(rounds, gap));
        assert_eq!(said(&[]), None);
        assert_eq!(said(&[10]), None);
        assert_eq!(said(&[10, 20]), None);
        assert!(said(&[10, 20, 30]).is_some());
        // the Preflop Lab checks every 50 rounds
        assert_eq!(said(&[100]), None);
        assert!(said(&[100, 150]).is_some());
    }

    #[test]
    fn nor_at_its_target_or_once_somebody_pressed_stop() {
        let run = run(0.3, 1000);
        let seen = checks(&[10, 20, 30], |n| 100.0 / n as f64);
        assert!(rounds_left(&run, &seen).is_some());
        for gap in [0.3, 0.1, f64::NAN] {
            let mut met = seen.clone();
            met[2].1 = gap;
            assert_eq!(rounds_left(&run, &met), None);
        }
        run.stop.store(true, Ordering::Relaxed);
        assert_eq!(rounds_left(&run, &seen), None);
    }

    #[test]
    fn a_solve_that_gets_no_nearer_takes_the_rounds_it_may() {
        // it stands still from round 100 on, or its gap goes up and down there
        for wobble in [0.0, 0.02] {
            let gap = |n: u32| {
                let n = n as f64;
                (0.5 * (100.0 / n).powi(2)).max(0.5) * (1.0 + wobble * (n / 7.0).sin())
            };
            let seen = checks(&[10, 20, 30, 45, 70, 100, 140, 180, 220, 260], gap);
            assert_eq!(rounds_left(&run(0.3, 1000), &seen), Some(740.0));
        }
        // the same when it is only slow, and would need more than it may take
        let seen = checks(&[10, 20, 30], |n| 100.0 / n as f64);
        assert_eq!(rounds_left(&run(0.01, 200), &seen), Some(170.0));
        // a new game of the Preflop Lab is first checked at round 100
        let seen = checks(&[100, 150, 250], |n| 1.0 / n as f64);
        assert_eq!(rounds_left(&lab_run(0.0), &seen), Some(2750.0));
        // a solve that went on at round 400 may take as many again
        let seen = checks(&[410, 420, 430], |_| 0.5);
        assert_eq!(rounds_left(&run(0.3, 200), &seen), Some(170.0));
    }

    #[test]
    fn between_two_checks_it_only_falls() {
        let run = run(0.3, 1000);
        let seen = checks(&[10, 20, 30, 45], |n| 1000.0 / (n * n) as f64);
        let left = |round| run.left(round, None, seen.iter().copied()).unwrap();
        for round in 45..200 {
            assert!(left(round + 1) <= left(round), "{round}");
            assert!(left(round) >= 2.0, "a round at least: {round}");
        }
        assert_eq!(left(45) - left(46), 2.0);
    }

    #[test]
    fn a_round_takes_what_the_last_ones_took() {
        let gap = |n: u32| 1000.0 / (n * n) as f64;
        let run = run(0.3, 1000);
        let steady = checks(&[10, 20, 30, 40], gap);
        // the first rounds took much longer
        let mut late = steady.clone();
        late[0].2 -= Duration::from_secs(500);
        late[1].2 -= Duration::from_secs(0);
        assert_eq!(rounds_left(&run, &late), rounds_left(&run, &steady));
        // the last ones took twice as long
        let mut slow = steady.clone();
        slow[3].2 += Duration::from_secs(40);
        assert!(rounds_left(&run, &slow) > rounds_left(&run, &steady));
    }

    #[test]
    fn what_another_engine_needed_says_nothing() {
        let mut run = run(0.3, 1000);
        let gap = |n: u32| 1000.0 / (n * n) as f64;
        let long_ago = Instant::now() - Duration::from_secs(1000);
        let fast = [
            (10, gap(10), long_ago),
            (20, gap(20), long_ago),
            (30, gap(30), long_ago),
        ];
        assert!(run.left(30, None, fast.into_iter()).is_some());
        run.new_pace(0);
        assert_eq!(run.left(30, None, fast.into_iter()), None);
        // (the processor goes on from the last round the card gave back)
        let slow = checks(&[25, 35, 45], gap);
        let all = || fast.into_iter().chain(slow.iter().copied());
        assert_eq!(run.left(25, None, all().take(4)), None);
        assert_eq!(
            run.left(45, None, all()),
            run.left(45, None, slow.iter().copied())
        );
        assert!(run.left(45, None, all()).is_some());
    }

    /// None of these gets any nearer, so each takes all the rounds it may.
    #[test]
    fn a_new_pace_gives_the_rounds_it_is_told() {
        let mut run = run(0.01, 300);
        // two players and the Preflop Lab go on with those of the card
        run.new_pace(0);
        let slow = checks(&[110, 120, 130], |_| 0.5);
        assert_eq!(rounds_left(&run, &slow), Some(170.0));
        // three players get them all again
        run.new_pace(100);
        assert_eq!(rounds_left(&run, &slow), Some(270.0));
        // after that a lock took the round count back to 20
        let again = checks(&[30, 40, 50], |_| 0.5);
        assert_eq!(rounds_left(&run, &again), Some(270.0));
    }
}
