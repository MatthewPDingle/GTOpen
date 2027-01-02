//! What a terminal asks of the other seats' ranges, and a range that answers it once.
//!
//! On the way down the tree each action changes one seat's range, and a terminal needs the weight
//! of all of them. Counting them there would count most ranges many times over.

use std::{
    borrow::Cow,
    sync::{Arc, OnceLock},
};

use super::{equity::NUM_CLASSES, reach_mass, removal::conditioned_mass_and_ranks};

/// How likely a seat gets here with each hand class.
pub(super) trait Reach: Sync {
    fn weights(&self) -> &[f32];

    /// The weight of them all.
    fn mass(&self) -> f32 {
        reach_mass(self.weights())
    }

    /// Each class's part of that weight, which must not be 0.
    fn dist(&self) -> Cow<'_, [f32]> {
        let all = self.mass();
        self.weights().iter().map(|&x| x / all).collect()
    }

    /// Multiplies each number of `chance` by the weight that is left once another seat holds the
    /// class's two cards. Returns which cards the range holds ([`conditioned_mass_and_ranks`]).
    fn thin(&self, chance: &mut [f64; NUM_CLASSES]) -> (f64, [f64; 13]) {
        let mut left = [0.0; NUM_CLASSES];
        let cards = conditioned_mass_and_ranks(self.weights(), &mut left);
        chance.iter_mut().zip(&left).for_each(|(c, l)| *c *= l);
        cards
    }
}

impl Reach for Vec<f32> {
    fn weights(&self) -> &[f32] {
        self
    }
}

/// A range that keeps the answers. Copies share them.
#[derive(Clone)]
pub(super) struct Held(Arc<Answers>);

struct Answers {
    weights: Vec<f32>,
    mass: OnceLock<f32>,
    dist: OnceLock<Vec<f32>>,
    left: OnceLock<Box<Left>>,
}

/// What [`Reach::thin`] multiplies by, and what it returns.
struct Left {
    by_class: [f64; NUM_CLASSES],
    cards: (f64, [f64; 13]),
}

impl From<Vec<f32>> for Held {
    fn from(weights: Vec<f32>) -> Self {
        Held(Arc::new(Answers {
            weights,
            mass: OnceLock::new(),
            dist: OnceLock::new(),
            left: OnceLock::new(),
        }))
    }
}

/// Every seat's range as one that keeps the answers.
pub(super) fn held(reaches: &[Vec<f32>]) -> Vec<Held> {
    reaches.iter().cloned().map(Held::from).collect()
}

impl Held {
    /// The range after an action that each class takes as often as `often` says.
    pub(super) fn after(&self, often: &[f32]) -> Held {
        let weights = self.0.weights.iter().zip(often).map(|(r, s)| r * s);
        Held::from(weights.collect::<Vec<_>>())
    }
}

impl Reach for Held {
    fn weights(&self) -> &[f32] {
        &self.0.weights
    }

    fn mass(&self) -> f32 {
        *self.0.mass.get_or_init(|| reach_mass(&self.0.weights))
    }

    fn dist(&self) -> Cow<'_, [f32]> {
        let dist = self.0.dist.get_or_init(|| {
            let all = self.mass();
            self.0.weights.iter().map(|&x| x / all).collect()
        });
        dist.into()
    }

    fn thin(&self, chance: &mut [f64; NUM_CLASSES]) -> (f64, [f64; 13]) {
        let left = self.0.left.get_or_init(|| {
            let mut left = Box::new(Left {
                by_class: [0.0; NUM_CLASSES],
                cards: (0.0, [0.0; 13]),
            });
            left.cards = conditioned_mass_and_ranks(&self.0.weights, &mut left.by_class);
            left
        });
        chance
            .iter_mut()
            .zip(&left.by_class)
            .for_each(|(c, l)| *c *= l);
        left.cards
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A range with hands it never holds, and one that holds nothing.
    fn ranges() -> [Vec<f32>; 3] {
        let of = |f: fn(usize) -> f32| (0..NUM_CLASSES).map(f).collect();
        [
            of(|h| ((h * 37) % 23) as f32 * 1e-3),
            of(|h| 1.0 / (h + 3) as f32),
            of(|_| 0.0),
        ]
    }

    /// Asked once or often, before or after a copy is made: the bits are those of
    /// a range that is counted every time.
    #[test]
    fn a_range_that_keeps_its_answers_gives_the_same_ones() {
        for weights in ranges() {
            let range = Held::from(weights.clone());
            let copy = range.clone();
            for held in [&range, &copy, &range] {
                assert_eq!(held.weights(), weights);
                assert_eq!(held.mass().to_bits(), weights.mass().to_bits());
                let bits = |x: &[f32]| x.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
                assert_eq!(bits(&held.dist()), bits(&weights.dist()));
                let [mut kept, mut counted] = [[0.3; NUM_CLASSES]; 2];
                assert_eq!(held.thin(&mut kept), weights.thin(&mut counted));
                assert_eq!(kept.map(f64::to_bits), counted.map(f64::to_bits));
            }
        }
    }

    /// An action takes its part of each hand, and the range before it stays.
    #[test]
    fn what_is_left_after_an_action_is_another_range() {
        let [weights, often, _] = ranges();
        let range = Held::from(weights.clone());
        let before = range.mass();
        let after = range.after(&often);
        let want: Vec<f32> = weights.iter().zip(&often).map(|(w, o)| w * o).collect();
        assert_eq!(after.weights(), want);
        assert_eq!(after.mass(), want.mass());
        assert_eq!((range.mass(), range.weights()), (before, &weights[..]));
    }
}
