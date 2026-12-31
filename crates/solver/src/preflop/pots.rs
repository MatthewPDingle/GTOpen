//! Pots of three and more players, worked out eight at a time.
//!
//! Nearly all of a preflop solve on the processor is spent on them
//! (`CoupledDeck::equities`). A pot alone jumps about in memory for every
//! hand class of every sampled deck. Eight pots against as many opponents
//! make the same jumps, so their numbers lie side by side in one vector
//! register and the eight take about as long as three alone.
//!
//! Every pot's numbers are added and multiplied in the order of
//! `CoupledDeck::equities`, with no fused multiply-add, so they are the same to
//! the last bit on every processor.
//!
//! This takes pots that are known together. While one seat learns, nobody
//! else's strategy moves, so `PreflopSolver::look_ahead` finds the pots of a
//! part of the tree before the traversal prices them.
use std::{array::from_fn, cell::RefCell, ops::Range, sync::Arc};

use rayon::prelude::*;

use super::{
    equity::NUM_CLASSES,
    multiway::{
        rule, two_opponents, CoupledDeck, QUAD_T, QUAD_T2, QUAD_T3, QUAD_T4, QUAD_W, QUAD_W2,
        QUAD_W3, QUAD_W4, SAMPLES,
    },
    reach_mass, MAX_SEATS,
};

/// Pots side by side.
const WIDTH: usize = 8;
/// Particles whose shares are added up before they join the total.
const LANES: usize = 8;
/// Blocks of `LANES` particles whose shares then join the total together.
const PART: usize = 16;
/// The most opponents in one pot.
pub(super) const OPPONENTS: usize = MAX_SEATS - 1;

const _: () = assert!(OPPONENTS == 8 && NUM_CLASSES <= u8::MAX as usize);
const _: () = assert!(SAMPLES.is_multiple_of(LANES * PART));

struct Pot {
    node: usize,
    opponents: usize,
    /// The opponents' ranges, by number.
    ranges: [usize; OPPONENTS],
    /// Where its shares are.
    place: usize,
}

/// The pots below one node, in the order of the tree, and what every hand
/// class gets of each.
#[derive(Default)]
pub(super) struct Pots {
    pots: Vec<Pot>,
    /// Opponents' ranges with weights that add up to one.
    ranges: Vec<[f32; NUM_CLASSES]>,
    /// For each range met on the way its number, once a pot has asked for it.
    met: Vec<Option<usize>>,
    shares: Vec<[f64; NUM_CLASSES]>,
}

impl Pots {
    /// A name for the range a seat goes on with.
    pub(super) fn meet(&mut self) -> usize {
        self.met.push(None);
        self.met.len() - 1
    }

    /// Asks for the pot at `node` against these ranges, each with its name from
    /// `meet`. Not if one of them is empty: then nobody gets there.
    pub(super) fn ask<'a>(
        &mut self,
        node: usize,
        against: impl Iterator<Item = (usize, &'a [f32])>,
    ) {
        let mut pot = Pot {
            node,
            opponents: 0,
            ranges: [0; OPPONENTS],
            place: 0,
        };
        for (name, reach) in against {
            let range = match self.met[name] {
                Some(range) => range,
                None => {
                    let mass = reach_mass(reach);
                    if mass.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
                        return;
                    }
                    self.ranges.push(from_fn(|h| reach[h] / mass));
                    *self.met[name].insert(self.ranges.len() - 1)
                }
            };
            pot.ranges[pot.opponents] = range;
            pot.opponents += 1;
        }
        self.pots.push(pot);
    }

    /// Works out the pots asked for, on all threads if `parallel`.
    pub(super) fn work_out(&mut self, deck: &CoupledDeck, parallel: bool) {
        let mut order: Vec<usize> = (0..self.pots.len()).collect();
        order.sort_by_key(|&i| self.pots[i].opponents);
        for (place, &i) in order.iter().enumerate() {
            self.pots[i].place = place;
        }
        let mut shares = vec![[0.0; NUM_CLASSES]; order.len()];
        let (mut rest, mut jobs) = (shares.as_mut_slice(), Vec::new());
        let opponents = |i: usize| self.pots[i].opponents;
        for alike in order.chunk_by(|&a, &b| opponents(a) == opponents(b)) {
            for eight in alike.chunks(WIDTH) {
                // three alone take longer than eight together
                let together = if eight.len() < 3 { 1 } else { WIDTH };
                for row in eight.chunks(together) {
                    let (out, after) = rest.split_at_mut(row.len());
                    jobs.push((row, out));
                    rest = after;
                }
            }
        }
        let job = |(row, out): (&[usize], &mut [[f64; NUM_CLASSES]])| {
            let against = |i: usize| &self.pots[i].ranges[..opponents(i)];
            if let [i] = row {
                let of: [&[f32]; OPPONENTS] =
                    from_fn(|q| against(*i).get(q).map_or(&[][..], |&r| &self.ranges[r]));
                out[0] = deck.equities_ref(&of[..opponents(*i)]);
                return;
            }
            WORK.with_borrow_mut(|work| {
                for (k, &i) in row.iter().enumerate() {
                    for (weights, &range) in work.weights.iter_mut().zip(against(i)) {
                        for (at, &w) in weights.at.iter_mut().zip(&self.ranges[range]) {
                            at[k] = w;
                        }
                    }
                }
                let laid = deck.laid.get_or_init(|| Laid::new(deck));
                let mut sums = [[0.0; WIDTH]; NUM_CLASSES];
                for part in 0..laid.parts() {
                    work.run(laid, part, opponents(row[0]));
                    add_up(&mut sums, &work.adds);
                }
                for (k, out) in out.iter_mut().enumerate() {
                    *out = from_fn(|h| sums[h][k] / SAMPLES as f64);
                }
            });
        };
        if parallel {
            jobs.into_par_iter().for_each(job);
        } else {
            jobs.into_iter().for_each(job);
        }
        self.shares = shares;
    }

    fn at(&self, node: usize) -> Range<usize> {
        let first = self.pots.partition_point(|pot| pot.node < node);
        first..self.pots.partition_point(|pot| pot.node <= node)
    }
}

thread_local! {
    /// The pots of the terminal this thread is pricing.
    static AT_HAND: RefCell<Option<(Arc<Pots>, Range<usize>)>> = const { RefCell::new(None) };
    static WORK: RefCell<Box<Work>> = RefCell::new(Work::new());
}

/// Runs `price`, which prices the terminal `node`, with that terminal's pots at
/// hand.
pub(super) fn with(pots: Option<&Arc<Pots>>, node: usize, price: impl FnOnce()) {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            AT_HAND.set(None);
        }
    }
    let _clear = Clear;
    AT_HAND.set(pots.map(|pots| (pots.clone(), pots.at(node))));
    price();
}

/// `CoupledDeck::equities` against these ranges, if that very pot is at hand.
pub(super) fn at_hand<D: AsRef<[f32]>>(opponents: &[D]) -> Option<[f64; NUM_CLASSES]> {
    AT_HAND.with_borrow(|at_hand| {
        let (pots, here) = at_hand.as_ref()?;
        let same = |(&range, dist): (&usize, &D)| {
            let mut pairs = pots.ranges[range].iter().zip(dist.as_ref());
            pairs.all(|(a, b)| a.to_bits() == b.to_bits())
        };
        let pot = pots.pots[here.clone()].iter().find(|pot| {
            pot.opponents == opponents.len() && pot.ranges.iter().zip(opponents).all(same)
        })?;
        #[cfg(test)]
        tests::HANDED.set(tests::HANDED.get() + 1);
        Some(pots.shares[pot.place])
    })
}

/// The deck in the order `sweep` reads it.
pub(super) struct Laid {
    particles: Vec<Particle>,
    /// For every `LANES` particles the group of ties each class falls in,
    /// counted from 1.
    groups: Vec<[[u8; LANES]; NUM_CLASSES]>,
}

struct Particle {
    /// The classes from the weakest up, and the group of each.
    order: [u8; NUM_CLASSES],
    group: [u8; NUM_CLASSES],
    groups: usize,
}

impl Laid {
    fn parts(&self) -> usize {
        self.groups.len() / PART
    }

    fn new(deck: &CoupledDeck) -> Self {
        let mut laid = Laid {
            particles: Vec::with_capacity(SAMPLES),
            groups: vec![[[0; LANES]; NUM_CLASSES]; SAMPLES / LANES],
        };
        let [order, lower] = [&deck.order, &deck.lower].map(|t| t.as_chunks::<NUM_CLASSES>().0);
        for (s, (order, lower)) in order.iter().zip(lower).enumerate() {
            let mut particle = Particle {
                order: from_fn(|i| order[i] as u8),
                group: [0; NUM_CLASSES],
                groups: 0,
            };
            for (i, &h) in order.iter().enumerate() {
                particle.groups += usize::from(lower[h as usize] as usize == i);
                particle.group[i] = particle.groups as u8;
                laid.groups[s / LANES][h as usize][s % LANES] = particle.groups as u8;
            }
            laid.particles.push(particle);
        }
        laid
    }
}

/// A number of every pot in each of 256 places: any byte is a place. The
/// gap keeps the first places of neighbours, the ones in use, from
/// competing for the same lines of the processor's cache.
#[derive(Clone, Copy)]
#[repr(C, align(64))]
struct Rows {
    at: [[f32; WIDTH]; 256],
    gap: [[f32; WIDTH]; 72],
}

/// What `LANES` particles add to the sums of every class.
type Adds = [[f32; WIDTH]; NUM_CLASSES];
type Sums = [[f64; WIDTH]; NUM_CLASSES];

/// Adds a part's shares to `sums`, in the order of the particles.
fn add_up(sums: &mut Sums, adds: &[Adds]) {
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: the processor has AVX2
        return unsafe { add_up_avx2(sums, adds) };
    }
    add_up_portable(sums, adds);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn add_up_avx2(sums: &mut Sums, adds: &[Adds]) {
    add_up_portable(sums, adds);
}

#[inline(always)]
fn add_up_portable(sums: &mut Sums, adds: &[Adds]) {
    for adds in adds {
        for (sums, adds) in sums.iter_mut().zip(adds) {
            for (sum, &add) in sums.iter_mut().zip(adds) {
                *sum += add as f64;
            }
        }
    }
}

struct Work {
    /// Each opponent's weights by class (heap-allocated slice of length `OPPONENTS`).
    weights: Box<[Rows]>,
    /// The weight of each opponent up to and with every group, group 0
    /// being nothing (length `OPPONENTS`).
    upto: Box<[Rows]>,
    /// By particle, the share of every group (length `LANES`).
    shares: Box<[Rows]>,
    /// Of the part gone through last.
    adds: Vec<Adds>,
}

impl Work {
    fn new() -> Box<Self> {
        let none = Rows {
            at: [[0.0; WIDTH]; 256],
            gap: [[0.0; WIDTH]; 72],
        };
        Box::new(Work {
            weights: vec![none; OPPONENTS].into_boxed_slice(),
            upto: vec![none; OPPONENTS].into_boxed_slice(),
            shares: vec![none; LANES].into_boxed_slice(),
            adds: vec![[[0.0; WIDTH]; NUM_CLASSES]; PART],
        })
    }

    /// The shares of eight pots over one part of the deck, into `adds`.
    fn run(&mut self, deck: &Laid, part: usize, opponents: usize) {
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has AVX2
            return unsafe { self.run_avx2(deck, part, opponents) };
        }
        self.run_portable(deck, part, opponents);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn run_avx2(&mut self, deck: &Laid, part: usize, opponents: usize) {
        self.run_portable(deck, part, opponents);
    }

    /// The rules of `CoupledDeck::equities`. With two opponents there are
    /// registers left to take two particles at once.
    #[inline(always)]
    fn run_portable(&mut self, deck: &Laid, part: usize, opponents: usize) {
        match opponents {
            2 => self.sweep::<2, 2>(deck, part, two_opponents),
            3 => self.sweep::<3, 1>(deck, part, rule(QUAD_T2, QUAD_W2)),
            4 => self.sweep::<4, 1>(deck, part, rule(QUAD_T3, QUAD_W3)),
            5 => self.sweep::<5, 1>(deck, part, rule(QUAD_T3, QUAD_W3)),
            6 => self.sweep::<6, 1>(deck, part, rule(QUAD_T4, QUAD_W4)),
            7 => self.sweep::<7, 1>(deck, part, rule(QUAD_T4, QUAD_W4)),
            8 => self.sweep::<8, 1>(deck, part, rule(QUAD_T, QUAD_W)),
            n => panic!("{n} opponents in one pot"),
        }
    }

    /// `run` for `Q` opponents, `P` particles at once. `share` is as in
    /// `CoupledDeck::sweep`.
    #[inline(always)]
    fn sweep<const Q: usize, const P: usize>(
        &mut self,
        deck: &Laid,
        part: usize,
        share: impl Fn([f32; Q], [f32; Q]) -> f32,
    ) {
        let weights = self.weights.first_chunk::<Q>().unwrap();
        let upto = self.upto.as_chunks_mut::<Q>().0.first_chunk_mut::<P>();
        let upto = upto.unwrap();
        let particles = deck.particles.as_chunks::<LANES>().0;
        let blocks = particles.iter().zip(&deck.groups).skip(part * PART);
        for ((particles, groups), adds) in blocks.zip(&mut self.adds) {
            let together = particles.as_chunks::<P>().0.iter();
            for (particles, shares) in together.zip(self.shares.as_chunks_mut::<P>().0) {
                // up to each class; the last one of a group stays as the group's
                let mut sum = [[[0f32; WIDTH]; Q]; P];
                for i in 0..NUM_CLASSES {
                    for ((particle, sum), upto) in particles.iter().zip(&mut sum).zip(&mut *upto) {
                        let (class, group) = (particle.order[i], particle.group[i]);
                        for q in 0..Q {
                            for (sum, w) in sum[q].iter_mut().zip(&weights[q].at[class as usize]) {
                                *sum += w;
                            }
                            upto[q].at[group as usize] = sum[q];
                        }
                    }
                }
                for ((particle, upto), shares) in particles.iter().zip(&*upto).zip(shares) {
                    // one flat loop over groups and pots, which compiles to vector code
                    let len = particle.groups * WIDTH;
                    let table: [&[f32]; Q] = from_fn(|q| upto[q].at.as_flattened());
                    let less: [&[f32]; Q] = from_fn(|q| &table[q][..len]);
                    let upto: [&[f32]; Q] = from_fn(|q| &table[q][WIDTH..][..len]);
                    let shares = &mut shares.at.as_flattened_mut()[WIDTH..][..len];
                    for (i, out) in shares.iter_mut().enumerate() {
                        *out = share(from_fn(|q| less[q][i]), from_fn(|q| upto[q][i]));
                    }
                }
            }
            for (add, groups) in adds.iter_mut().zip(groups) {
                let v: [&[f32; WIDTH]; LANES] = from_fn(|l| &self.shares[l].at[groups[l] as usize]);
                // (`from_fn` became a call of its own here in a build for any processor)
                let mut sum = [0f32; WIDTH];
                for k in 0..WIDTH {
                    sum[k] = ((v[0][k] + v[1][k]) + (v[2][k] + v[3][k]))
                        + ((v[4][k] + v[5][k]) + (v[6][k] + v[7][k]));
                }
                *add = sum;
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::preflop::{equity::EquityTable, PreflopSolver, KIND_ACTION, PAR_DEPTH};

    thread_local! {
        /// Switches `look_ahead` off on this thread.
        pub(in super::super) static OFF: Cell<bool> = const { Cell::new(false) };
        /// Pots this thread was handed instead of working them out.
        pub(in super::super) static HANDED: Cell<usize> = const { Cell::new(0) };
    }

    /// Ranges of every kind: whole ones, narrow ones and one hand alone.
    fn range(k: usize) -> Vec<f32> {
        let weight = |h: usize| match k % 4 {
            0 => ((h * 37 + k * 11) % 23) as f32,
            1 => f32::from((h * 7 + k).is_multiple_of(9)),
            2 => f32::from(h == (k * 13) % NUM_CLASSES),
            _ => ((h * h + k) % 5) as f32 * 1e-3,
        };
        (0..NUM_CLASSES).map(weight).collect()
    }

    #[test]
    fn eight_pots_at_once_give_what_each_gives_alone_to_the_bit() {
        let deck = CoupledDeck::shared();
        let mut pots = Pots::default();
        let mut names = Vec::new();
        // 21 pots of each size: two rows of eight, then one that is not full
        let seats = |at: usize| (0..2 + at / 21).map(move |q| at + 5 * q);
        for at in 0..7 * 21 {
            let against: Vec<Vec<f32>> = seats(at).map(range).collect();
            names.clear();
            names.extend(against.iter().map(|_| pots.meet()));
            pots.ask(
                at,
                names.iter().copied().zip(against.iter().map(|r| &r[..])),
            );
        }
        pots.work_out(&deck, true);
        let pots = Arc::new(pots);
        for at in 0..7 * 21 {
            let normal = |k: usize| -> Vec<f32> {
                let (range, mass) = (range(k), reach_mass(&range(k)));
                range.iter().map(|x| x / mass).collect()
            };
            let mut against: Vec<Vec<f32>> = seats(at).map(normal).collect();
            let alone = deck.equities(&against);
            with(Some(&pots), at, || {
                let got = at_hand(&against).expect("the pot is at hand");
                assert_eq!(got.map(f64::to_bits), alone.map(f64::to_bits), "pot {at}");
                // another range is another pot
                against[0][3] += 0.5;
                assert!(at_hand(&against).is_none());
            });
            assert!(at_hand(&against).is_none());
        }
        // what a processor without AVX2 does
        let (laid, mut work) = (Laid::new(&deck), Work::new());
        for (q, weights) in work.weights.iter_mut().enumerate() {
            for (h, row) in weights.at.iter_mut().take(NUM_CLASSES).enumerate() {
                *row = from_fn(|k| range(k + 3 * q)[h]);
            }
        }
        for opponents in 2..=OPPONENTS {
            work.run(&laid, 1, opponents);
            let adds = work.adds.clone();
            work.run_portable(&laid, 1, opponents);
            let bits = |adds: &[Adds]| {
                adds.iter()
                    .flatten()
                    .flatten()
                    .map(|x| x.to_bits())
                    .collect()
            };
            let (a, b): (Vec<u32>, Vec<u32>) = (bits(&adds), bits(&work.adds));
            assert!(a == b, "{opponents} opponents");
        }
    }

    fn game(more: serde_json::Value) -> PreflopSolver {
        static TABLE: std::sync::OnceLock<Arc<EquityTable>> = std::sync::OnceLock::new();
        let table = TABLE.get_or_init(|| Arc::new(EquityTable::build(100)));
        let mut cfg = serde_json::json!({
            "positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.5, 1.0], "stack": 6.0,
            "limp": true, "open_raises": [2.0], "raise_mults": [3.0], "max_raises": 1,
            "add_allin": false, "rake_pct": 5.0, "rake_cap": 0.3, "realization": "balanced",
            "card_removal": true,
        });
        let more = more.as_object().unwrap().clone();
        cfg.as_object_mut().unwrap().extend(more);
        PreflopSolver::new(serde_json::from_value(cfg).unwrap(), table.clone()).unwrap()
    }

    /// Everything a few passes of every kind give, and how many pots they were
    /// handed.
    fn passes(mut s: PreflopSolver, off: bool) -> (Vec<u32>, usize) {
        OFF.set(off);
        let (mut bits, before) = (Vec::new(), HANDED.get());
        for mode in [0, 0, 1, 2, 3] {
            for p in (0..s.n).filter(|&p| mode > 0 || !s.seat_static(p)) {
                // (from PAR_DEPTH on it all stays on this thread)
                let values = s.traverse(0, p, &mut s.root_reaches(), mode, PAR_DEPTH);
                bits.extend(values.iter().map(|x| x.to_bits()));
            }
            s.iteration += 1;
        }
        OFF.set(false);
        let (regrets, sums) = s.arena_snapshot();
        bits.extend(regrets.iter().chain(&sums).map(|x| x.to_bits()));
        (bits, HANDED.get() - before)
    }

    #[test]
    fn looking_ahead_changes_no_bit() {
        let prizes = serde_json::json!({"payouts": [50.0, 30.0, 20.0], "field": [4.0, 9.0]});
        let games = [
            (
                "side pots",
                serde_json::json!({"stacks": [6.0, 3.0, 4.5, 6.0], "add_allin": true}),
            ),
            (
                "prize money",
                serde_json::json!({"rake_pct": 0.0, "limp": false, "icm": prizes}),
            ),
            (
                "a side game",
                serde_json::json!({"side_game": {"kind": "seven_deuce", "amount": 1.0}}),
            ),
            ("no blockers", serde_json::json!({"card_removal": false})),
        ];
        for (name, more) in games {
            let (alone, none) = passes(game(more.clone()), true);
            let (ahead, handed) = passes(game(more), false);
            assert!(alone == ahead, "{name}: looking ahead changes the numbers");
            assert!(none == 0 && handed > 0, "{name}: {handed} pots handed on");
        }
        // a frozen seat, an action nobody takes, and pruning
        let held = |off| {
            let mut s = game(serde_json::json!({}));
            s.iterate();
            s.set_table(vec![false, true, false, false], vec![None; 4])
                .unwrap();
            let na = s.nodes[0].actions.len();
            let limp = (0..na * NUM_CLASSES).map(|i| f32::from(i / NUM_CLASSES == 1));
            s.lock_point_strategy(&[], limp.collect()).unwrap();
            (s.prune, s.iteration) = (true, 33);
            passes(s, off)
        };
        let ((alone, _), (ahead, handed)) = (held(true), held(false));
        assert!(alone == ahead && handed > 0);
    }

    #[test]
    fn a_part_of_the_tree_ends_before_its_neighbour() {
        let s = game(serde_json::json!({"add_allin": true}));
        for (node, nd) in s.nodes.iter().enumerate() {
            let mut next = node + 1;
            for a in 0..nd.actions.len() {
                assert_eq!(s.child(node, a), next);
                next += s.subtree_len(next);
            }
            assert!(nd.kind != KIND_ACTION || next == node + s.subtree_len(node));
        }
    }
}
