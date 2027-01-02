//! Malmuth–Harville prizes at a table when many players are left elsewhere.
//!
//! The order in which it lets players finish is that of a race. Everyone has a
//! clock that rings after a random time, sooner the more chips they have (the
//! stack is the rate of an exponential time), and the first to ring wins. So a
//! player's prize is a sum over time: the chance that the clock rings just then,
//! times the prize of the place it gets, which is how many rang before. All that
//! counts about the players elsewhere is how many of them those are, and that is
//! worked out once. A set of stacks then costs about a hundred short sums, where
//! going through the finishing orders takes a thousand times as many.
use super::{icm_after_hand, Group};

/// When the race stops for tables where nobody has less than [`TINY`]: by then
/// all their clocks rang, but for a chance of e^-20.
const USUAL: f64 = 1000.0;
/// Someone with less than this, in big blinds, is waited for until [`LONGEST`].
/// Such a stack is what is left of an all-in against one a few chips shorter.
const TINY: f64 = 20.0 / USUAL;
/// Long enough for any stack that counts as one.
const LONGEST: f64 = 1e10;
/// Tables that are gone through side by side.
pub(crate) const ABREAST: usize = 8;
pub(crate) type Abreast = [f64; ABREAST];
/// Gauss–Legendre with eight points: where between the middle and the end of a
/// stretch, and the share of half of it.
const POINTS: [(f64, f64); 4] = [
    (0.183_434_642_495_649_8, 0.362_683_783_378_362),
    (0.525_532_409_916_329, 0.313_706_645_877_887_3),
    (0.796_666_477_413_626_7, 0.222_381_034_453_374_5),
    (0.960_289_856_497_536_2, 0.101_228_536_290_376_3),
];

pub(crate) struct Race {
    /// What everyone gets for sure.
    floor: f64,
    moments: Vec<Moment>,
    /// How many of them come before [`USUAL`].
    usual: usize,
}

struct Moment {
    time: f64,
    /// How much time it stands for.
    span: f64,
    /// The prize beyond the sure one of a player whose clock rings now, by how
    /// many at the table rang before.
    prize: Vec<f64>,
}

impl Race {
    /// For up to `table` players who have `chips` together.
    pub fn new(table: usize, chips: f64, groups: &[Group], payouts: &[f64]) -> Self {
        let field: usize = groups.iter().map(|g| g.count).sum();
        let chips = chips + groups.iter().map(|g| g.stack * g.count as f64).sum::<f64>();
        let floor = payouts.get(table + field - 1).copied().unwrap_or(0.0);
        let most = payouts.iter().copied().fold(0.0, f64::max) - floor;
        let alike = Alike::of(groups, payouts.len());
        let mut moments = Vec::new();
        let mut usual = None;
        let (mut from, mut to) = (0.0, 0.5 / chips);
        loop {
            // short enough for a place to come and go in more than one
            let rung = |time: f64| {
                groups
                    .iter()
                    .map(move |g| (g.count as f64, ring(g.stack, time)))
            };
            let rang = |time: f64| rung(time).map(|(n, p)| n * p).sum::<f64>();
            let spread = rung(from)
                .map(|(n, p)| n * p * (1.0 - p))
                .sum::<f64>()
                .sqrt();
            let parts = ((rang(to) - rang(from)) / spread.max(1.0) / 3.0)
                .ceil()
                .max(1.0);
            let half = 0.5 * (to - from) / parts;
            let first = moments.len();
            for part in 0..parts as usize {
                let middle = from + (2 * part + 1) as f64 * half;
                for (off, share) in POINTS.iter().flat_map(|&(x, w)| [(-x, w), (x, w)]) {
                    let time = middle + off * half;
                    let prize = prizes_at(time, table, &alike, payouts, floor);
                    moments.push(Moment {
                        time,
                        span: share * half,
                        prize,
                    });
                }
            }
            let over = |m: &Moment| m.prize.iter().all(|x| x.abs() <= 1e-10 * most);
            if to > USUAL {
                usual.get_or_insert(moments.len());
            }
            if moments[first..].iter().all(over) || to > LONGEST {
                break;
            }
            (from, to) = (to, 2.0 * to);
        }
        Self {
            floor,
            usual: usual.unwrap_or(moments.len()),
            moments,
        }
    }

    /// What [`icm_after_hand`] gives the players at the table, but for rounding,
    /// with so many others `elsewhere`.
    pub fn after_hand(
        &self,
        before: &[f64],
        after: &[f64],
        elsewhere: usize,
        payouts: &[f64],
    ) -> Vec<f64> {
        let left: Vec<usize> = (0..after.len()).filter(|&i| after[i] > 1e-9).collect();
        // who is out has a place behind all the others
        let mut behind = vec![0.0; left.len()];
        behind.extend(payouts.iter().skip(left.len() + elsewhere));
        let mut all = icm_after_hand(before, after, &[], &behind).0;
        let stacks: Vec<Abreast> = left.iter().map(|&i| [after[i]; ABREAST]).collect();
        for (prize, &i) in self.prizes(&stacks).iter().zip(&left) {
            all[i] = prize[0];
        }
        all
    }

    /// The prize of every player at the table, all of them with chips:
    /// `stacks[i][l]` is what the i-th has in the l-th of the tables.
    pub fn prizes(&self, stacks: &[Abreast]) -> Vec<Abreast> {
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
            // SAFETY: the processor has both
            return unsafe { self.prizes_avx2(stacks) };
        }
        self.prizes_portable(stacks)
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma")]
    unsafe fn prizes_avx2(&self, stacks: &[Abreast]) -> Vec<Abreast> {
        self.prizes_portable(stacks)
    }

    #[inline(always)]
    fn prizes_portable(&self, stacks: &[Abreast]) -> Vec<Abreast> {
        const NONE: Abreast = [0.0; ABREAST];
        let n = stacks.len();
        let mut sums = vec![NONE; n];
        let mut open = vec![NONE; n];
        // the prize when so many of the first i players rang, whatever the rest do
        let mut ahead = vec![vec![NONE; n + 1]; n + 1];
        let mut rang = vec![NONE; n + 1];
        let tiny = stacks.iter().flatten().any(|&stack| stack < TINY);
        let moments = match tiny {
            true => &self.moments[..],
            false => &self.moments[..self.usual],
        };
        for moment in moments {
            for (open, stack) in open.iter_mut().zip(stacks) {
                *open = exp(std::array::from_fn(|l| -stack[l] * moment.time));
            }
            for (x, prize) in ahead[n].iter_mut().zip(&moment.prize) {
                *x = [*prize; ABREAST];
            }
            for i in (1..n).rev() {
                let (rows, next) = ahead.split_at_mut(i + 1);
                let (row, next, open) = (&mut rows[i], &next[0], &open[i]);
                for k in 0..i {
                    let (stays, rings) = (&next[k], &next[k + 1]);
                    row[k] = std::array::from_fn(|l| rings[l] + open[l] * (stays[l] - rings[l]));
                }
            }
            rang.fill(NONE);
            rang[0] = [1.0; ABREAST];
            for i in 0..n {
                let mut prize = NONE;
                for (rang, next) in rang[..=i].iter().zip(&ahead[i + 1]) {
                    (0..ABREAST).for_each(|l| prize[l] += rang[l] * next[l]);
                }
                let (stack, open, sum) = (&stacks[i], &open[i], &mut sums[i]);
                (0..ABREAST).for_each(|l| sum[l] += moment.span * stack[l] * open[l] * prize[l]);
                for k in (0..=i).rev() {
                    let before = rang[k];
                    let next = &mut rang[k + 1];
                    (0..ABREAST).for_each(|l| next[l] += (1.0 - open[l]) * before[l]);
                    rang[k] = std::array::from_fn(|l| open[l] * before[l]);
                }
            }
        }
        sums.iter().map(|x| x.map(|x| x + self.floor)).collect()
    }
}

/// e^x for x of 0 or less, in steps that a processor takes for all at once: a
/// power of two times the series of what is left.
#[inline(always)]
fn exp(x: Abreast) -> Abreast {
    use std::f64::consts::{LN_2, LOG2_E};
    /// Added to a number, its last bits hold the nearest whole one.
    const WHOLE: f64 = 6_755_399_441_055_744.0;
    std::array::from_fn(|l| {
        let x = x[l].max(-700.0);
        let held = x * LOG2_E + WHOLE;
        let rest = x - (held - WHOLE) * LN_2;
        let mut sum = 1.0;
        for k in (1..=11).rev() {
            sum = 1.0 + sum * rest * INVERSE[k];
        }
        sum * f64::from_bits(held.to_bits().wrapping_add(1023) << 52)
    })
}

/// 1 / k.
const INVERSE: [f64; 12] = {
    let mut all = [0.0; 12];
    let mut k = 1;
    while k < 12 {
        all[k] = 1.0 / k as f64;
        k += 1;
    }
    all
};

/// The chance that the clock of a stack rang by then.
fn ring(stack: f64, time: f64) -> f64 {
    -(-stack * time).exp_m1()
}

/// The prize of every player at a table as they sit there.
pub(crate) fn prizes_now(stacks: &[f64], groups: &[Group], payouts: &[f64]) -> Vec<f64> {
    let race = Race::new(stacks.len(), stacks.iter().sum(), groups, payouts);
    let stacks: Vec<Abreast> = stacks.iter().map(|&x| [x; ABREAST]).collect();
    race.prizes(&stacks).iter().map(|x| x[0]).collect()
}

/// The players elsewhere with one stack, and ln(ways to pick so many of them) as
/// far as there are prizes.
struct Alike {
    stack: f64,
    ways: Vec<f64>,
    all: f64,
}

impl Alike {
    /// The groups with the most players first: what each adds to the sums of
    /// `prizes_at` goes by those before it.
    fn of(groups: &[Group], places: usize) -> Vec<Self> {
        let mut groups: Vec<&Group> = groups.iter().filter(|g| g.count > 0).collect();
        groups.sort_by_key(|g| std::cmp::Reverse(g.count));
        let alike = |g: &Group| {
            let all = g.count as f64;
            let mut ways = vec![0.0];
            for k in 1..=g.count.min(places - 1) {
                ways.push(ways[k - 1] + ((all - k as f64 + 1.0) / k as f64).ln());
            }
            Alike {
                stack: g.stack,
                ways,
                all,
            }
        };
        groups.into_iter().map(alike).collect()
    }
}

/// The prize beyond `floor` of whoever rings at `time`, by how many at the table
/// rang before.
fn prizes_at(time: f64, table: usize, groups: &[Alike], payouts: &[f64], floor: f64) -> Vec<f64> {
    // the chance that so many elsewhere rang, as far as there are prizes
    let mut rang = vec![1.0];
    for g in groups {
        let rings = ring(g.stack, time).ln();
        let some: Vec<f64> = (g.ways.iter().enumerate())
            .map(|(k, ways)| {
                let k = k as f64;
                (ways + k * rings - (g.all - k) * g.stack * time).exp()
            })
            .collect();
        let most = (rang.len() + some.len() - 1).min(payouts.len());
        rang = (0..most)
            .map(|k| {
                let from = (k + 1).saturating_sub(rang.len());
                let some = &some[from..some.len().min(k + 1)];
                let rest = rang[..=k - from].iter().rev();
                some.iter().zip(rest).map(|(a, b)| a * b).sum()
            })
            .collect();
    }
    (0..table)
        .map(|k| {
            let left = payouts.iter().skip(k).zip(&rang);
            left.map(|(pay, chance)| (pay - floor) * chance).sum()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icm::malmuth_harville_groups;

    /// The race and the finishing orders give the same prizes: with everyone
    /// paid, close to the money and far from it, for short and deep stacks.
    #[test]
    fn a_race_pays_what_the_finishing_orders_pay() {
        let table = [0.3, 6.0, 1.0, 25.0, 9.5, 14.0];
        let falling = |n: usize| (1..=n).map(|k| 100.0 / k as f64).collect::<Vec<_>>();
        let one = |stack, count| Group { stack, count };
        for (groups, payouts) in [
            (vec![one(20.0, 12)], falling(18)),
            (vec![one(20.0, 40), one(7.5, 9)], falling(51)),
            (vec![one(25.0, 143)], falling(147)),
            (vec![one(25.0, 494)], falling(75)),
        ] {
            let chips = table.iter().sum();
            let race = Race::new(table.len(), chips, &groups, &payouts);
            for left in [2, 5, 6] {
                let want = malmuth_harville_groups(&table[..left], &groups, &payouts).0;
                let stacks: Vec<Abreast> = table[..left].iter().map(|&x| [x; ABREAST]).collect();
                for (got, want) in race.prizes(&stacks).iter().zip(&want) {
                    let off = (got[7] - want).abs() / want;
                    assert!(
                        off < 1e-6,
                        "{} for {want}, {} prizes",
                        got[7],
                        payouts.len()
                    );
                }
            }
        }
    }

    /// Two all-in with nearly the same stack leave one of them next to nothing.
    /// That still is a place in the money when somebody else went out.
    #[test]
    fn a_stack_of_next_to_nothing_gets_its_prize() {
        let before = [10.0, 10.001, 8.0, 30.0, 25.0];
        let payouts: Vec<f64> = (1..=147).map(|k| 100.0 / k as f64).collect();
        for field in [
            vec![Group {
                stack: 25.0,
                count: 143,
            }],
            vec![
                Group {
                    stack: 25.0,
                    count: 142,
                },
                Group {
                    stack: 0.002,
                    count: 1,
                },
            ],
        ] {
            let race = Race::new(before.len(), before.iter().sum(), &field, &payouts);
            for left in [1e-7, 1e-4, 1e-3, 5e-3, TINY, 0.03] {
                for after in [
                    [28.0, left, 0.0, 30.0, 25.0], // one out
                    [28.0, left, 2.0 * left, 30.0, 25.0],
                    [0.0, left, 0.0, 58.0, 25.0],
                ] {
                    let got = race.after_hand(&before, &after, 143, &payouts);
                    let want = icm_after_hand(&before, &after, &field, &payouts).0;
                    for (got, want) in got.iter().zip(&want) {
                        assert!((got - want).abs() < 1e-7, "{after:?}: {got}, not {want}");
                    }
                }
            }
        }
    }
}
