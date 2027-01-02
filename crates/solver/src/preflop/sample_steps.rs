//! How many of the 1,024 sample deals a learning round on the graphics card
//! prices the pots of four and more players on (of three, too, where they are
//! not on the exact table, as in all that was measured here).
//!
//! Few deals make a round quick and its answer noisy. Far from the target the
//! noise does not show; close to it a game gets no nearer until it reads more
//! of them. So the count goes up in steps as the gap falls (`STEPS`). How much
//! noise a game can take is not the same for all: one where most pots have
//! three players, or where a bounty hangs on them, can stand still far above
//! the gap of its next step. The solve's own checks show that, and it goes up a
//! step then (`STANDS_STILL`).
//!
//! Like the plan of the checks (`check_plan.rs`) this reads rounds and gaps and
//! never the clock: a solve goes the same way on every machine.
use super::multiway::SAMPLES;

/// From a gap (bb) on, this many deals: the first line that fits. Under the
/// last one all of them.
pub const STEPS: [(f64, u32); 5] = [
    (0.015, 32),
    (0.006, 64),
    (0.003, 128),
    (0.0015, 256),
    (0.0008, 512),
];
/// A game for prizes reads twice as many from the start: with 32 deals bounty
/// games went astray in their first rounds and took long to come back.
const FEWEST_FOR_PRIZES: u32 = 64;
/// A gap that fell by less than this power of the round count is held up by
/// noise: then it falls to about the power 0.3 to 0.9, and in a game that gets
/// on to 1.4 and more.
const STANDS_STILL: f64 = 1.2;
/// The power is read since the last step, over at least this many rounds...
const ROUNDS: u32 = 100;
/// ...and a quarter more of them than there were: shorter stretches say more
/// about the luck of two checks. Older than half the rounds is too old.
const STRETCH: f64 = 1.25;
const WINDOW: f64 = 0.5;

/// The deals a solve's rounds read from here on.
#[derive(Clone, Debug)]
pub struct SampleSteps {
    /// Never fewer than this.
    fewest: u32,
    samples: u32,
    /// The checks since the last step: (round, gap).
    seen: Vec<(u32, f64)>,
    /// It reads all of them, and that got it no nearer.
    all: bool,
}

impl SampleSteps {
    /// For a game that was not solved yet, for prizes or not.
    pub fn new(prizes: bool) -> SampleSteps {
        let fewest = if prizes {
            FEWEST_FOR_PRIZES
        } else {
            STEPS[0].1
        };
        SampleSteps {
            fewest,
            samples: fewest,
            seen: Vec::new(),
            all: false,
        }
    }

    /// For a solve that goes on from a check that found `gap`. What the one
    /// before it learned about the game still holds.
    pub fn go_on(mut self, gap: f64) -> SampleSteps {
        self.samples = self.at(gap);
        self.seen.clear();
        self
    }

    /// What its rounds read now.
    pub fn samples(&self) -> u32 {
        self.samples
    }

    /// Whether every pot is to read all of them, also those that hardly ever
    /// come up, for which the processor leaves some out (`sample_share.rs`).
    pub(super) fn takes_all(&self) -> bool {
        self.all
    }

    /// What they will read at this gap, as far as anybody knows now.
    pub fn at(&self, gap: f64) -> u32 {
        let step = STEPS.iter().find(|(from, _)| gap >= *from);
        step.map_or(SAMPLES as u32, |s| s.1).max(self.fewest)
    }

    /// A check at `round` found this gap: how many deals from here on. Fewer
    /// again only when the gap is far above its step, as it can be once Leafnet
    /// has priced the flops anew: a gap that wobbles needs the deals it has.
    pub fn measured(&mut self, round: u32, gap: f64) -> u32 {
        self.seen.push((round, gap));
        let mut samples = self.at(gap).max(self.samples.min(self.at(gap / 2.0)));
        if samples == self.samples && self.stands_still() {
            self.all = samples == SAMPLES as u32;
            self.fewest = (2 * self.samples).min(SAMPLES as u32);
            samples = self.fewest;
        }
        if samples != self.samples {
            self.samples = samples;
            self.seen = vec![(round, gap)];
        }
        samples
    }

    /// The averages started again: earlier checks say nothing now.
    pub fn restart(&mut self) {
        self.seen.clear();
    }

    fn stands_still(&self) -> bool {
        let &[.., (round, gap)] = &self.seen[..] else {
            return false;
        };
        let back = (WINDOW * round as f64) as u32;
        let Some(&(from, was)) = self.seen.iter().find(|c| c.0 >= back) else {
            return false;
        };
        let grown = round as f64 / from as f64;
        round >= from + ROUNDS && grown >= STRETCH && (was / gap).ln() < STANDS_STILL * grown.ln()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The checks of a solve, and the deals each one asks for.
    fn asked(steps: &mut SampleSteps, checks: &[(u32, f64)]) -> Vec<u32> {
        checks
            .iter()
            .map(|&(n, gap)| steps.measured(n, gap))
            .collect()
    }

    #[test]
    fn a_solve_that_gets_nearer_goes_by_its_gap() {
        // six seats, 100 bb, on a T4
        let six = [
            (100, 0.4547),
            (150, 0.2347),
            (250, 0.1233),
            (400, 0.0457),
            (600, 0.0200),
            (800, 0.0134),
            (1000, 0.0097),
            (1200, 0.0079),
            (1400, 0.0063),
            (1600, 0.0054),
        ];
        let mut steps = SampleSteps::new(false);
        assert_eq!(steps.samples(), 32);
        assert_eq!(
            asked(&mut steps, &six),
            [32, 32, 32, 32, 32, 64, 64, 64, 64, 128]
        );
        // for prizes never fewer than 64
        let mut steps = SampleSteps::new(true);
        assert_eq!(steps.samples(), 64);
        assert_eq!(
            asked(&mut steps, &six),
            [64, 64, 64, 64, 64, 64, 64, 64, 64, 128]
        );
        // (close to the target it takes all of them in the end)
        let further = [(2000, 0.0029), (2400, 0.0014), (2800, 0.0007)];
        assert_eq!(asked(&mut steps, &further), [256, 512, 1024]);
        assert_eq!(
            asked(&mut steps, &[(4000, 0.0007), (6000, 0.0007)]),
            [1024, 1024]
        );
    }

    #[test]
    fn a_solve_that_stands_still_reads_more() {
        // a mystery bounty for six seats, on a T4: on 64 deals it stood still
        let mystery = [
            (100, 0.1241),
            (150, 0.0984),
            (250, 0.0795),
            (400, 0.0348),
            (600, 0.0213),
            (800, 0.0169),
            (1000, 0.0107),
            (1200, 0.0079),
            (1400, 0.0062),
            (1600, 0.0053),
        ];
        let mut steps = SampleSteps::new(true);
        assert_eq!(
            asked(&mut steps, &mystery),
            [64, 64, 128, 128, 128, 256, 256, 256, 256, 256]
        );
        // it never goes back to fewer, and the steps go on from there: also
        // after STOP
        for steps in [steps.clone(), steps.clone().go_on(0.01)] {
            assert_eq!(
                [0.02, 0.01, 0.001].map(|gap| steps.at(gap)),
                [256, 256, 512]
            );
        }
        // one that no number of deals gets nearer reads all of them in the end
        let stuck: Vec<_> = (1..20).map(|n| (200 * n, 0.02)).collect();
        assert_eq!(asked(&mut steps, &stuck).last(), Some(&1024));
    }

    #[test]
    fn a_gap_that_wobbles_keeps_its_deals_and_one_that_jumps_does_not() {
        let mut steps = SampleSteps::new(false);
        assert_eq!(asked(&mut steps, &[(50, 0.005), (100, 0.008)]), [128, 128]);
        // Leafnet priced the flops anew
        assert_eq!(asked(&mut steps, &[(150, 0.3)]), [32]);
    }

    #[test]
    fn a_measured_solve_goes_on_where_it_was() {
        assert_eq!(SampleSteps::new(false).go_on(0.004).samples(), 128);
        assert_eq!(SampleSteps::new(true).go_on(0.1).samples(), 64);
        let mut steps = SampleSteps::new(false).go_on(0.02);
        steps.measured(600, 0.02);
        // a restart takes the round count back
        steps.restart();
        assert_eq!(asked(&mut steps, &[(50, 0.02), (100, 0.02)]), [32, 32]);
    }
}
