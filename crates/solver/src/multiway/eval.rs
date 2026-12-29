//! Terminal counterfactual values for three players.
//!
//! For traverser hand h and opponents q, r every terminal needs
//!
//!   cfv(h) = sum over compatible (hq, hr) of pi_q(hq) pi_r(hr) u(h, hq, hr)
//!
//! where u depends only on how each opponent's hand compares with h (weaker,
//! tied, stronger) — see `payoff_table`. Writing each comparison class as a
//! difference of cumulative sets L (weaker), Q (weaker or tied) and A (all)
//! turns cfv(h) into a few "pair masses" M(X, Y)(h): the reach of compatible
//! opponent pairs with hq in X and hr in Y, both avoiding h's cards. `pairs`
//! keeps those exactly while hands are added, so a showdown walks all hands
//! once in strength order.
//!
//! The walks are written once, for `Sums`: that is `Pairs`, or `wide::Table`
//! where the processor has AVX2 and FMA. Both add the same numbers in the same
//! order, so a result is the same to the last bit whichever one ran.

use std::{cell::RefCell, ops::Range};

use super::{
    game::{MwRiverEval, MwSpot, Place},
    pairs::{Pairs, Real},
    tree::{others, MwNode, NP},
};

#[cfg(not(target_arch = "x86_64"))]
use super::pairs::Real as Lanes;
#[cfg(target_arch = "x86_64")]
use wide::Lanes;

/// Basis indices for the cumulative sets.
const L: usize = 0;
const Q: usize = 1;
const A: usize = 2;

/// Category (weaker / tied / stronger) indicator in the (L, Q, A) basis.
const B: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [-1.0, 1.0, 0.0], [0.0, -1.0, 1.0]];

/// Coefficients C[X][Y] with cfv(h) = sum C[X][Y] M(X, Y)(h).
pub fn basis_coeffs(pay: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut c = [[0.0; 3]; 3];
    for x in 0..3 {
        for y in 0..3 {
            let mut v = 0.0;
            for cq in 0..3 {
                for cr in 0..3 {
                    v += pay[cq][cr] * B[cq][x] * B[cr][y];
                }
            }
            c[x][y] = if v.abs() < 1e-12 { 0.0 } else { v };
        }
    }
    c
}

/// What the terminals of one thread work with.
pub struct Scratch<R> {
    tables: Tables<R>,
    /// Whether the tables are as empty as a walk leaves them. A panic can come
    /// before that.
    empty: bool,
    /// The hands each opponent holds, weak to strong, then `LAST`.
    held: [Vec<Held>; 2],
    mine: Mine,
    /// By place in `mine`: p's values, and the weight of all pairs.
    values: Vec<f64>,
    all: Vec<f64>,
}

/// The sums of a walk, and those of the hands of one strength alone (three
/// hands that all tie).
enum Tables<R> {
    Plain([Box<Pairs<R>>; 2]),
    #[cfg(target_arch = "x86_64")]
    Wide([Box<wide::Table<R>>; 2]),
}

/// One hand of an opponent.
#[derive(Clone, Copy)]
struct Held {
    weight: f32,
    class: u16,
    cards: [u8; 2],
}

/// Stronger than any hand, so a walk stops there.
const LAST: Held = Held {
    weight: 0.0,
    class: u16::MAX,
    cards: [0; 2],
};

/// p's hands, weak to strong where that matters, then `SPARE` times `LAST`.
#[derive(Default)]
struct Mine {
    n: usize,
    class: Vec<u16>,
    cards: Vec<[u8; 2]>,
    #[cfg(target_arch = "x86_64")]
    spots: wide::Spots,
}

/// `wide` reads four hands at a time.
const SPARE: usize = 3;

impl Mine {
    fn take(&mut self, hands: impl ExactSizeIterator<Item = (u16, [u8; 2])>) {
        self.n = hands.len();
        self.class.resize(self.n + SPARE, 0);
        self.cards.resize(self.n + SPARE, [0; 2]);
        let to = self.class.iter_mut().zip(&mut self.cards);
        for ((to_class, to_cards), (class, cards)) in to.zip(hands) {
            (*to_class, *to_cards) = (class, cards);
        }
        self.class[self.n..].fill(LAST.class);
        self.cards[self.n..].fill(LAST.cards);
    }
}

/// Lists those of an opponent's `hands` that have any reach, then `LAST`.
fn list<H>(
    held: &mut Vec<Held>,
    hands: &[H],
    reach: impl Fn(&H) -> f32,
    hand: impl Fn(usize) -> Held,
) {
    // A bit for each hand and no branch: which have no reach is hard to guess.
    let some = |eight: &[f32; 8]| {
        let eight = eight.iter().enumerate();
        eight.fold(0, |some, (i, &w)| some | ((w != 0.0) as u8) << i) as u64
    };
    held.clear();
    for (k, hands) in hands.chunks(64).enumerate() {
        let (eights, rest) = hands.as_chunks::<8>();
        let mut left = 0;
        for (i, eight) in eights.iter().enumerate() {
            left |= some(&std::array::from_fn(|i| reach(&eight[i]))) << (8 * i);
        }
        for (i, h) in rest.iter().enumerate() {
            left |= ((reach(h) != 0.0) as u64) << (8 * eights.len() + i);
        }
        while left != 0 {
            held.push(hand(64 * k + left.trailing_zeros() as usize));
            left &= left - 1;
        }
    }
    held.push(LAST);
}

/// A question about the hands the opponents hold. Each kind is compiled on its
/// own.
trait Ask {
    /// Writes the answer to `values`, which are 0, or to `all`. The tables are
    /// empty before and after.
    fn answer<S: Sums>(
        self,
        tables: [&mut S; 2],
        mine: &Mine,
        held: [&[Held]; 2],
        to: [&mut [f64]; 2],
    );
}

impl<R: Lanes> Scratch<R> {
    /// Lists p's hands on a board, and those that q and r hold.
    fn hold(&mut self, eval: &MwRiverEval, [p, q, r]: [usize; NP], reach: [&[f32]; NP]) {
        let mine = eval.places[p].iter().map(|h| (h.class, h.cards));
        self.mine.take(mine);
        for (held, o) in self.held.iter_mut().zip([q, r]) {
            let (places, reach) = (&eval.places[o], reach[o]);
            let hand = |i: usize| Held {
                weight: reach[places[i].hand as usize],
                class: places[i].class,
                cards: places[i].cards,
            };
            list(held, places, |h| reach[h.hand as usize], hand);
        }
    }

    /// Answers `ask` for the hands in `mine` and `held`.
    fn work_out(&mut self, ask: impl Ask) {
        self.values.clear();
        self.values.resize(self.mine.n + SPARE, 0.0);
        self.all.resize(self.mine.n + SPARE, 0.0);
        let held = [0, 1].map(|k| &self.held[k][..]);
        let to = [&mut self.values[..], &mut self.all[..]];
        if !std::mem::replace(&mut self.empty, false) {
            self.tables.clear();
        }
        match &mut self.tables {
            Tables::Plain([a, b]) => ask.answer([&mut **a, &mut **b], &self.mine, held, to),
            #[cfg(target_arch = "x86_64")]
            Tables::Wide([a, b]) => wide::work_out([a, b], &mut self.mine, held, ask, to),
        }
        self.empty = true;
    }
}

impl<R: Lanes> Default for Scratch<R> {
    fn default() -> Self {
        Scratch {
            tables: Tables::default(),
            empty: true,
            held: Default::default(),
            mine: Mine::default(),
            values: Vec::new(),
            all: Vec::new(),
        }
    }
}

impl<R: Lanes> Default for Tables<R> {
    fn default() -> Self {
        #[cfg(target_arch = "x86_64")]
        if let (Some(a), Some(b)) = (wide::Table::boxed(), wide::Table::boxed()) {
            return Tables::Wide([a, b]);
        }
        Tables::Plain([Pairs::boxed(), Pairs::boxed()])
    }
}

impl<R: Lanes> Tables<R> {
    fn clear(&mut self) {
        match self {
            Tables::Plain(tables) => tables.iter_mut().for_each(|t| Sums::clear(&mut **t)),
            #[cfg(target_arch = "x86_64")]
            Tables::Wide(tables) => tables.iter_mut().for_each(|t| t.clear()),
        }
    }
}

/// The weight of the opponents' pairs of hands, kept while hands are added:
/// what `Pairs` does, for lists of hands.
trait Sums {
    fn clear(&mut self);
    /// `clear` when these hands, a list for each side, are all there is.
    fn take_out(&mut self, hands: [&[Held]; 2]);
    /// Adds hands to `side` while the other side is still empty.
    fn load(&mut self, side: usize, hands: &[Held]);
    fn add(&mut self, side: usize, h: &Held);
    /// Adds the weight of the pairs beside each of p's hands at `places` to its
    /// value: times `by[0]` before the place `tied`, times `by[1]` from there.
    fn read(
        &self,
        mine: &Mine,
        places: Range<usize>,
        tied: usize,
        by: [f64; 2],
        values: &mut [f64],
    );
    /// The weight of the pairs beside each of p's hands.
    fn read_all(&self, mine: &Mine, all: &mut [f64]);
    fn weigh(&mut self, h: &Held, was: f64, now: f64);
    fn pair_up(&mut self, h: &Held);
    fn only(&mut self, h: &Held, more: f64);
    fn others(&self, h: &Held) -> f64;
    /// Adds the weight of the pairs counted so far beside each of p's hands at
    /// `places` to its value.
    fn paired(&self, mine: &Mine, places: Range<usize>, values: &mut [f64]);
}

impl<R: Real> Sums for Pairs<R> {
    fn clear(&mut self) {
        Pairs::clear(self);
    }

    fn take_out(&mut self, hands: [&[Held]; 2]) {
        // two rows of cards for each hand, or all 52
        if hands[0].len() + hands[1].len() < 26 {
            Pairs::take_out(self, hands.into_iter().flatten().map(|h| h.cards));
        } else {
            Pairs::clear(self);
        }
    }

    fn load(&mut self, side: usize, hands: &[Held]) {
        for h in hands {
            Pairs::load(self, side, h.cards, h.weight);
        }
    }

    fn add(&mut self, side: usize, h: &Held) {
        Pairs::add(self, side, h.cards, h.weight);
    }

    fn read(
        &self,
        mine: &Mine,
        places: Range<usize>,
        tied: usize,
        by: [f64; 2],
        values: &mut [f64],
    ) {
        for i in places {
            values[i] += by[(i >= tied) as usize] * self.beside(mine.cards[i]);
        }
    }

    fn read_all(&self, mine: &Mine, all: &mut [f64]) {
        // Only `read` calls `beside`. So the compiler builds it in, and reading is
        // twice as fast.
        all.fill(0.0);
        self.read(mine, 0..mine.n, 0, [1.0; 2], all);
    }

    fn weigh(&mut self, h: &Held, was: f64, now: f64) {
        Pairs::weigh(self, h.cards, was, now);
    }

    fn pair_up(&mut self, h: &Held) {
        Pairs::pair_up(self, h.cards, h.weight);
    }

    fn only(&mut self, h: &Held, more: f64) {
        Pairs::only(self, h.cards, more);
    }

    fn others(&self, h: &Held) -> f64 {
        Pairs::others(self, h.cards)
    }

    fn paired(&self, mine: &Mine, places: Range<usize>, values: &mut [f64]) {
        for i in places {
            values[i] += Pairs::paired(self, mine.cards[i]);
        }
    }
}

/// Precision of the sums: f32 while solving, f64 for the numbers shown.
pub trait Precision: Lanes + 'static {
    fn scratch<T>(work: impl FnOnce(&mut Scratch<Self>) -> T) -> T;
}

macro_rules! precision {
    ($t:ty) => {
        impl Precision for $t {
            fn scratch<T>(work: impl FnOnce(&mut Scratch<$t>) -> T) -> T {
                thread_local! {
                    static SCRATCH: RefCell<Scratch<$t>> = RefCell::default();
                }
                SCRATCH.with(|s| work(&mut s.borrow_mut()))
            }
        }
    };
}
precision!(f32);
precision!(f64);

/// Counterfactual values for player `p` at a terminal. `dealt` lists the
/// cards dealt below the root board (needed for showdowns). `out` is fully
/// overwritten; hands that cannot reach this terminal get 0 or values the
/// caller masks. `mass` gets `compatible_mass` for these reaches.
pub fn terminal_cfv<R: Precision>(
    spot: &MwSpot,
    node: &MwNode,
    dealt: &[u8],
    p: usize,
    reach: [&[f32]; NP],
    out: &mut [f32],
    mass: Option<&mut [f32]>,
) {
    let pay = spot.payoff_table(node, p);
    let coef = basis_coeffs(&pay);
    let (q, r) = others(p);
    let shown = node.kind == super::tree::KIND_TERM_SHOWDOWN;
    // what the opponents' order changes, where prizes are played for
    let order = match &spot.icm {
        Some(icm) if shown => icm.order(node, p),
        _ => [0.0; 4],
    };
    let ordered = order != [0.0; 4];
    let folded = node.live & (1 << p) == 0;
    let only_all = (0..3).all(|x| (0..3).all(|y| (x == A && y == A) || coef[x][y] == 0.0));
    if !shown || (only_all && (folded || !ordered)) {
        let lose = coef[A][A];
        if ordered {
            let pays = [lose + order[0], lose + order[1], lose];
            let eval = spot.river.get(dealt);
            showdown::<R>(eval, [p, q, r], reach, Order(pays), out, None);
        } else {
            all_mass::<R>(spot, p, q, r, reach[q], reach[r], lose, out);
        }
        if let Some(mass) = mass {
            all_mass::<R>(spot, p, q, r, reach[q], reach[r], 1.0, mass);
        }
    } else {
        let eval = spot.river.get(dealt);
        showdown::<R>(eval, [p, q, r], reach, Showdown(&coef, order), out, mass);
    }
}

/// The opponents' hands in the order of a walk from strong to weak (`down`) or
/// from weak to strong. Down the walk q's hands wait: r's that come later lose
/// to them. Up it r's wait, and q's that come later beat them.
struct InOrder<'a> {
    down: bool,
    wait: &'a [Held],
    come: &'a [Held],
}

impl<'a> InOrder<'a> {
    fn new(down: bool, held: [&'a [Held]; 2]) -> InOrder<'a> {
        let [q, r] = held.map(|held| &held[..held.len() - 1]);
        let (wait, come) = if down { (q, r) } else { (r, q) };
        InOrder { down, wait, come }
    }
}

/// The next strength in the walk, its hands that wait and those that come.
impl<'a> Iterator for InOrder<'a> {
    type Item = (u16, &'a [Held], &'a [Held]);

    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        let down = self.down;
        let head = |list: &[Held]| if down { list.last() } else { list.first() }.map(|h| h.class);
        let class = match (head(self.wait), head(self.come)) {
            (Some(a), Some(b)) if down => a.max(b),
            (Some(a), Some(b)) => a.min(b),
            (a, b) => a.or(b)?,
        };
        let take = |list: &mut &'a [Held]| {
            let same = |h: &&Held| h.class == class;
            if down {
                let n = list.iter().rev().take_while(same).count();
                let (rest, tied) = list.split_at(list.len() - n);
                *list = rest;
                tied
            } else {
                let (tied, rest) = list.split_at(list.iter().take_while(same).count());
                *list = rest;
                tied
            }
        };
        Some((class, take(&mut self.wait), take(&mut self.come)))
    }
}

/// `win` for each pair of opponents' hands where q's beats r's and `tie` where
/// they tie, of the pairs that both beat p's hand (`above`) or both lose to it.
#[inline(always)]
fn side_in_order<S: Sums>(
    sums: &mut S,
    mine: &Mine,
    held: [&[Held]; 2],
    above: bool,
    [win, tie]: [f64; 2],
    values: &mut [f64],
) {
    let hands = InOrder::new(above, held);
    let sides = [hands.wait, hands.come];
    // p's hands that are still to be read, and whether there is any pair yet
    let mut left = 0..mine.n;
    let mut some = false;
    for (class, wait, come) in hands {
        // The walk comes by these of p's hands before it is at that strength.
        let classes = &mine.class[left.clone()];
        let places = if above {
            left.start + classes.partition_point(|&c| c < class)..left.end
        } else {
            left.start..left.start + classes.partition_point(|&c| c <= class)
        };
        if above {
            left.end = places.start;
        } else {
            left.start = places.end;
        }
        if some {
            sums.paired(mine, places, values);
        }
        if left.is_empty() {
            break;
        }
        for h in wait {
            sums.weigh(h, 0.0, tie * h.weight as f64);
        }
        for h in come {
            sums.pair_up(h);
        }
        for h in wait {
            let w = h.weight as f64;
            sums.weigh(h, tie * w, win * w);
        }
        some |= !come.is_empty();
    }
    sums.paired(mine, left, values);
    sums.take_out(sides);
}

/// Values for a p who has folded where the others show down for prizes: `win`
/// for each pair of hands where q's beats r's, `tie` where they tie, `lose`
/// where r's beats q's.
struct Order([f64; 3]);

impl Ask for Order {
    #[inline(always)]
    fn answer<S: Sums>(
        self,
        [sums, _]: [&mut S; 2],
        mine: &Mine,
        held: [&[Held]; 2],
        [values, _]: [&mut [f64]; 2],
    ) {
        let Order([win, tie, lose]) = self;
        // only the hands that come cost work, so the fewer do
        let hands = InOrder::new(held[1].len() <= held[0].len(), held);
        let sides = [hands.wait, hands.come];
        for h in sides[0] {
            sums.weigh(h, 0.0, lose * h.weight as f64);
        }
        // A hand that waits may be the very cards p folded. Then its own pairs
        // do not count, and `paired` has to find nothing of them: `only` puts
        // back what it takes off twice.
        for (_, wait, come) in hands {
            for h in wait {
                let w = h.weight as f64;
                sums.only(h, (lose - tie) * w * sums.others(h));
                sums.weigh(h, lose * w, tie * w);
            }
            for h in come {
                sums.pair_up(h);
                sums.load(1, std::slice::from_ref(h));
            }
            for h in wait {
                let w = h.weight as f64;
                sums.only(h, (tie - win) * w * sums.others(h));
                sums.weigh(h, tie * w, win * w);
            }
        }
        for h in sides[0] {
            sums.only(h, win * h.weight as f64 * sums.others(h));
        }
        sums.paired(mine, 0..mine.n, values);
        sums.take_out(sides);
    }
}

/// Reach mass of the opponents' compatible hand pairs for each of p's hands
/// (the normalizer that turns counterfactual values into per-hand EVs). 0 for
/// a hand that no pair fits beside: the sums can leave a crumb there, and a
/// value divided by it is any number.
pub fn compatible_mass(spot: &MwSpot, p: usize, reach: [&[f32]; NP], out: &mut [f32]) {
    let (q, r) = others(p);
    all_mass::<f64>(spot, p, q, r, reach[q], reach[r], 1.0, out);
    let all = |o: usize| reach[o].iter().map(|&w| w as f64).sum::<f64>();
    let crumb = 1e-12 * all(q) * all(r);
    for mass in out {
        if (*mass as f64) < crumb {
            *mass = 0.0;
        }
    }
}

/// `compatible_mass` of only the pairs `counts` keeps: how each opponent's
/// hand compares with p's on the board `eval` is for, the lower seat's first
/// (0 weaker, 1 tied, 2 stronger; see `payoff_table`).
pub fn standing_mass(
    eval: &MwRiverEval,
    p: usize,
    reach: [&[f32]; NP],
    counts: impl Fn(usize, usize) -> bool,
    out: &mut [f32],
) {
    let (q, r) = others(p);
    let pay = std::array::from_fn(|x| std::array::from_fn(|y| counts(x, y) as u8 as f64));
    let coef = basis_coeffs(&pay);
    showdown::<f64>(eval, [p, q, r], reach, Showdown(&coef, [0.0; 4]), out, None);
}

/// Values for a player who has folded: whatever the others still do, the chips
/// put in are gone. (Not under ICM, where it matters who wins them.)
pub fn folded_cfv<R: Precision>(
    spot: &MwSpot,
    node: &MwNode,
    p: usize,
    reach: [&[f32]; NP],
    out: &mut [f32],
) {
    let (q, r) = others(p);
    let lost = -(node.put[p] as f64);
    all_mass::<R>(spot, p, q, r, reach[q], reach[r], lost, out);
}

/// The weight of all pairs.
struct All;

impl Ask for All {
    #[inline(always)]
    fn answer<S: Sums>(
        self,
        [sums, _]: [&mut S; 2],
        mine: &Mine,
        held: [&[Held]; 2],
        [_, all]: [&mut [f64]; 2],
    ) {
        // Only the hands that come second cost work, so the fewer do.
        let [q, r] = held.map(|held| &held[..held.len() - 1]);
        let (many, few) = if q.len() > r.len() { (q, r) } else { (r, q) };
        sums.load(0, many);
        for h in few {
            sums.add(1, h);
        }
        sums.read_all(mine, all);
        sums.take_out([many, few]);
    }
}

/// Fold terminals and anything else whose payoff ignores hand strength:
/// cfv(h) = amount * M(A, A)(h).
#[allow(clippy::too_many_arguments)]
fn all_mass<R: Precision>(
    spot: &MwSpot,
    p: usize,
    q: usize,
    r: usize,
    reach_q: &[f32],
    reach_r: &[f32],
    amount: f64,
    out: &mut [f32],
) {
    R::scratch(|scratch| {
        for (held, (o, reach)) in scratch.held.iter_mut().zip([(q, reach_q), (r, reach_r)]) {
            let hands = &spot.hands[o];
            let reach = &reach[..hands.len().min(reach.len())];
            let hand = |i: usize| Held {
                weight: reach[i],
                class: 0,
                cards: [hands[i].c1, hands[i].c2],
            };
            list(held, reach, |&w| w, hand);
        }
        if scratch.held.iter().any(|held| held.len() == 1) || amount == 0.0 {
            out.fill(0.0);
            return;
        }
        let mine = spot.hands[p].iter().map(|h| (0, [h.c1, h.c2]));
        scratch.mine.take(mine);
        scratch.work_out(All);
        for (o, &all) in out.iter_mut().zip(&scratch.all[..scratch.mine.n]) {
            *o = (amount * all) as f32;
        }
    });
}

/// What a walk over the hands in strength order reads at p's hands of one
/// strength: `low` before the tied hands are in, `half` with q's in, `tied`
/// with both in, `three` of the pairs that both tie.
#[derive(Clone, Copy, Default)]
struct Reads {
    low: f64,
    half: f64,
    tied: f64,
    three: f64,
}

/// Answers `ask` for the hands on a river board: p's values in `out`, and the
/// weight of all pairs in `mass`.
fn showdown<R: Precision>(
    eval: &MwRiverEval,
    seats: [usize; NP],
    reach: [&[f32]; NP],
    ask: impl Ask,
    out: &mut [f32],
    mass: Option<&mut [f32]>,
) {
    R::scratch(|scratch| {
        scratch.hold(eval, seats, reach);
        scratch.work_out(ask);
        let places = &eval.places[seats[0]];
        show(places, &scratch.values, out);
        if let Some(mass) = mass {
            show(places, &scratch.all, mass);
        }
    });
}

/// Hands out the numbers of `places` by hand.
fn show(places: &[Place], numbers: &[f64], out: &mut [f32]) {
    out.fill(0.0);
    for (places, numbers) in places.chunks(8).zip(numbers.chunks(8)) {
        let mut short = [0.0; 8];
        for (short, &x) in short.iter_mut().zip(numbers) {
            *short = x as f32;
        }
        for (h, x) in places.iter().zip(short) {
            out[h.hand as usize] = x;
        }
    }
}

/// p's values at a showdown, and the weight of all pairs: the coefficients of
/// `basis_coeffs`, and what the opponents' order changes, as `MwIcm::order` has
/// it (0: nothing).
struct Showdown<'a>(&'a [[f64; 3]; 3], [f64; 4]);

impl Ask for Showdown<'_> {
    #[inline(always)]
    fn answer<S: Sums>(
        self,
        [sums, ties]: [&mut S; 2],
        mine: &Mine,
        held: [&[Held]; 2],
        [values, all]: [&mut [f64]; 2],
    ) {
        let Showdown(c, order) = self;
        // M(L, Q) = M(L, L) + M(Q, Q) - M(Q, L) - M(tied, tied)
        let walks = [
            // both hands count
            Reads {
                low: c[L][L] + c[L][Q],
                half: c[Q][L] - c[L][Q],
                tied: c[Q][Q] + c[L][Q],
                three: -c[L][Q],
            },
            // q's hand counts, r's only blocks cards
            Reads {
                low: c[L][A],
                tied: c[Q][A],
                ..Default::default()
            },
            // the other way round
            Reads {
                low: c[A][L],
                tied: c[A][Q],
                ..Default::default()
            },
        ];
        let asked = |w: &Reads| w.low != 0.0 || w.half != 0.0 || w.tied != 0.0 || w.three != 0.0;
        let none = !walks.iter().any(asked);
        let mut full = false;
        for (i, in_order) in [[true, true], [true, false], [false, true]]
            .into_iter()
            .enumerate()
        {
            if asked(&walks[i]) || (none && i == 1) {
                if full {
                    sums.take_out(held);
                }
                walk(sums, ties, mine, held, in_order, &walks[i], values);
                full = true;
            }
        }
        // A walk ends with every hand in.
        sums.read_all(mine, all);
        sums.take_out(held);
        for (v, &all) in values.iter_mut().zip(&*all) {
            *v += c[A][A] * all;
        }
        for (above, pays) in [(true, &order[..2]), (false, &order[2..])] {
            if pays != [0.0; 2] {
                side_in_order(sums, mine, held, above, [pays[0], pays[1]], values);
            }
        }
    }
}

/// One walk over the hands from weak to strong. An opponent who is not
/// `in_order` has all hands in from the start.
#[inline(always)]
fn walk<S: Sums>(
    sums: &mut S,
    ties: &mut S,
    mine: &Mine,
    held: [&[Held]; 2],
    in_order: [bool; 2],
    reads: &Reads,
    values: &mut [f64],
) {
    // Before each opponent has a hand in there is no pair, and most of p's hands
    // may be weaker than that: the walk begins behind them.
    let first = [0, 1].map(|k| if in_order[k] { held[k][0].class } else { 0 });
    let first = first[0].max(first[1]);
    let mut place = mine.class[..mine.n].partition_point(|&c| c < first);
    let passed = place.checked_sub(1).map(|last| mine.class[last]);
    // each opponent's first hand that is not in yet
    let mut next = [0, 1].map(|k| {
        let behind = held[k].iter().take_while(|h| Some(h.class) <= passed);
        let n = if in_order[k] {
            behind.count()
        } else {
            held[k].len() - 1
        };
        sums.load(k, &held[k][..n]);
        n
    });
    let every = reads.low + reads.half + reads.tied;
    while place < mine.n {
        // the next strength an opponent holds: p's hands below it, then those
        // that tie
        let class = held[0][next[0]].class.min(held[1][next[1]].class);
        let below = |from: usize, class: u16| {
            let classes = mine.class[from..mine.n].iter();
            from + classes.take_while(|&&c| c < class).count()
        };
        let tied = below(place, class);
        let end = below(tied, class.saturating_add(1));
        if tied == end {
            sums.read(mine, place..end, end, [every; 2], values);
            place = end;
            // in comes all that is weaker than the next of p's hands
            for k in 0..2 {
                while held[k][next[k]].class < mine.class[place] {
                    sums.add(k, &held[k][next[k]]);
                    next[k] += 1;
                }
            }
            continue;
        }
        // What is due is read just before the sets change, or at the end.
        let mut due = reads.low;
        let (mut from, before) = (place, next);
        for (k, then) in [reads.half, reads.tied].into_iter().enumerate() {
            if held[k][next[k]].class == class {
                if from < tied || due != 0.0 {
                    sums.read(mine, from..end, tied, [every, due], values);
                }
                (from, due) = (tied, 0.0);
                while held[k][next[k]].class == class {
                    sums.add(k, &held[k][next[k]]);
                    next[k] += 1;
                }
            }
            due += then;
        }
        if due != 0.0 {
            sums.read(mine, tied..end, tied, [due; 2], values);
        }
        if reads.three != 0.0 && next[0] > before[0] && next[1] > before[1] {
            // only the hands that come second cost work, so the fewer do
            let both = [0, 1].map(|k| &held[k][before[k]..next[k]]);
            let few = (both[1].len() < both[0].len()) as usize;
            ties.load(1 - few, both[1 - few]);
            for h in both[few] {
                ties.add(few, h);
            }
            ties.read(mine, tied..end, tied, [reads.three; 2], values);
            ties.take_out(both);
        }
        place = end;
    }
    for k in 0..2 {
        for h in &held[k][next[k]..held[k].len() - 1] {
            sums.add(k, h);
        }
    }
}

/// Showdown equity of each of p's hands: the share of one pot p wins when
/// the hand is checked down from here against the players still in, over
/// the other players' reach (card removal exact, a folded player's cards
/// included) and every runout still to come. NaN for a hand no opponent
/// holding is compatible with, and for every hand of a player who folded.
///
/// `mass` is `compatible_mass` for p (the reach of compatible opponent hand
/// pairs). Every such pair leaves the same number of runouts, so the sum of
/// the per-runout masses is `mass` times that count.
pub fn showdown_equity(
    spot: &MwSpot,
    live: u8,
    dealt: &[u8],
    p: usize,
    reach: [&[f32]; NP],
    mass: &[f32],
) -> Vec<f32> {
    use rayon::prelude::*;
    let nh = spot.hands[p].len();
    if live & (1 << p) == 0 {
        return vec![f32::NAN; nh];
    }
    let (q, r) = others(p);
    let in_q = live & (1 << q) != 0;
    let in_r = live & (1 << r) != 0;
    let dead = dealt.iter().fold(spot.board_mask, |m, &c| m | (1u64 << c));
    if !in_q && !in_r {
        return spot.hands[p]
            .iter()
            .zip(mass)
            .map(|(h, &m)| {
                if h.mask & dead == 0 && m > 0.0 {
                    1.0
                } else {
                    f32::NAN
                }
            })
            .collect();
    }
    // pay[cq][cr]: p's share given how each opponent compares (0 weaker,
    // 1 tied, 2 stronger); a folded opponent never counts.
    let mut pay = [[0.0f64; 3]; 3];
    for (cq, row) in pay.iter_mut().enumerate() {
        for (cr, v) in row.iter_mut().enumerate() {
            let mut ties = 1.0;
            let mut best = true;
            for (alive, c) in [(in_q, cq), (in_r, cr)] {
                if alive {
                    match c {
                        0 => {}
                        1 => ties += 1.0,
                        _ => best = false,
                    }
                }
            }
            *v = if best { 1.0 / ties } else { 0.0 };
        }
    }
    let coef = basis_coeffs(&pay);
    let board_len = spot.board.len() + dealt.len();
    let free: Vec<u8> = (0..52u8).filter(|&c| dead & (1u64 << c) == 0).collect();
    let mut runouts: Vec<Vec<u8>> = Vec::new();
    match 5 - board_len {
        0 => runouts.push(dealt.to_vec()),
        1 => {
            for &c in &free {
                let mut d = dealt.to_vec();
                d.push(c);
                runouts.push(d);
            }
        }
        _ => {
            for (i, &a) in free.iter().enumerate() {
                for &b in &free[i + 1..] {
                    runouts.push(vec![a, b]);
                }
            }
        }
    }
    // Runouts a compatible hand triple (six cards) leaves open.
    let left = (52 - board_len - 6) as f64;
    let count = match 5 - board_len {
        0 => 1.0,
        1 => left,
        _ => left * (left - 1.0) / 2.0,
    };
    let won = runouts
        .par_iter()
        .fold(
            || (vec![0f64; nh], vec![0f32; nh]),
            |(mut acc, mut buf), d| {
                let eval = spot.river.get(d);
                showdown::<f64>(
                    eval,
                    [p, q, r],
                    reach,
                    Showdown(&coef, [0.0; 4]),
                    &mut buf,
                    None,
                );
                for (a, &b) in acc.iter_mut().zip(buf.iter()) {
                    *a += b as f64;
                }
                (acc, buf)
            },
        )
        .map(|(acc, _)| acc)
        .reduce(
            || vec![0f64; nh],
            |mut a, b| {
                for (x, y) in a.iter_mut().zip(b) {
                    *x += y;
                }
                a
            },
        );
    spot.hands[p]
        .iter()
        .zip(won.iter().zip(mass))
        .map(|(h, (&w, &m))| {
            if h.mask & dead == 0 && m > 0.0 {
                (w / (m as f64 * count)).clamp(0.0, 1.0) as f32
            } else {
                f32::NAN
            }
        })
        .collect()
}

/// `Pairs` for processors with AVX2 and FMA. It adds the same numbers in the
/// same order, so a result is the same to the last bit, but it reads the sums
/// for four of p's hands at once.
#[cfg(target_arch = "x86_64")]
mod wide {
    use std::{arch::x86_64::*, mem::offset_of, ops::Range, ptr::from_ref};

    use super::super::pairs::Real;
    use super::{Ask, Held, Mine, Sums, SPARE};

    const CARDS: usize = 52;
    /// 52 cards, made up to whole registers of either kind of number.
    const ROW: usize = 56;
    /// Any card masked with 63 has its row, and there is more behind the last.
    const GRID: usize = 64 * ROW + 64;

    /// A register full of `Real`s. Only for code compiled for such processors.
    pub trait Lanes: Real {
        type V: Copy;
        const WIDTH: usize;
        unsafe fn get(p: *const Self) -> Self::V;
        unsafe fn put(p: *mut Self, v: Self::V);
        unsafe fn every(x: Self) -> Self::V;
        unsafe fn sum(a: Self::V, b: Self::V) -> Self::V;
        /// w * a + b, rounded as `Real::times_plus` rounds it.
        unsafe fn times_sum(w: Self::V, a: Self::V, b: Self::V) -> Self::V;
        /// Four numbers from anywhere. It reads up to three more on either side
        /// of each: to blend whole loads is faster than to insert numbers.
        unsafe fn four(p: [*const Self; 4]) -> __m256d;
    }

    impl Lanes for f32 {
        type V = __m256;
        const WIDTH: usize = 8;
        #[inline(always)]
        unsafe fn get(p: *const f32) -> __m256 {
            _mm256_loadu_ps(p)
        }
        #[inline(always)]
        unsafe fn put(p: *mut f32, v: __m256) {
            _mm256_storeu_ps(p, v)
        }
        #[inline(always)]
        unsafe fn every(x: f32) -> __m256 {
            _mm256_set1_ps(x)
        }
        #[inline(always)]
        unsafe fn sum(a: __m256, b: __m256) -> __m256 {
            _mm256_add_ps(a, b)
        }
        #[inline(always)]
        unsafe fn times_sum(w: __m256, a: __m256, b: __m256) -> __m256 {
            if cfg!(target_feature = "fma") {
                _mm256_fmadd_ps(w, a, b)
            } else {
                _mm256_add_ps(_mm256_mul_ps(w, a), b)
            }
        }
        #[inline(always)]
        unsafe fn four(p: [*const f32; 4]) -> __m256d {
            let x = _mm_loadu_ps(p[0]);
            let x = _mm_blend_ps::<0b0010>(x, _mm_loadu_ps(p[1].sub(1)));
            let x = _mm_blend_ps::<0b0100>(x, _mm_loadu_ps(p[2].sub(2)));
            let x = _mm_blend_ps::<0b1000>(x, _mm_loadu_ps(p[3].sub(3)));
            _mm256_cvtps_pd(x)
        }
    }

    impl Lanes for f64 {
        type V = __m256d;
        const WIDTH: usize = 4;
        #[inline(always)]
        unsafe fn get(p: *const f64) -> __m256d {
            _mm256_loadu_pd(p)
        }
        #[inline(always)]
        unsafe fn put(p: *mut f64, v: __m256d) {
            _mm256_storeu_pd(p, v)
        }
        #[inline(always)]
        unsafe fn every(x: f64) -> __m256d {
            _mm256_set1_pd(x)
        }
        #[inline(always)]
        unsafe fn sum(a: __m256d, b: __m256d) -> __m256d {
            _mm256_add_pd(a, b)
        }
        #[inline(always)]
        unsafe fn times_sum(w: __m256d, a: __m256d, b: __m256d) -> __m256d {
            if cfg!(target_feature = "fma") {
                _mm256_fmadd_pd(w, a, b)
            } else {
                _mm256_add_pd(_mm256_mul_pd(w, a), b)
            }
        }
        #[inline(always)]
        unsafe fn four(p: [*const f64; 4]) -> __m256d {
            let even = _mm256_loadu2_m128d(p[2], p[0]);
            let odd = _mm256_loadu2_m128d(p[3].sub(1), p[1].sub(1));
            _mm256_blend_pd::<0b1010>(even, odd)
        }
    }

    /// Where the numbers of each of p's hands lie: twice either card, then the
    /// pair of cards both ways round.
    #[derive(Default)]
    pub struct Spots(Vec<[u16; 4]>);

    impl Spots {
        /// Cards masked with 63 keep each inside its field of a `Table`.
        #[inline(always)]
        fn find(&mut self, cards: &[[u8; 2]]) {
            const FIRST: u16 = ROW as u16;
            self.0.clear();
            self.0.extend(cards.iter().map(|&[a, b]| {
                let (a, b) = ((a & 63) as u16, (b & 63) as u16);
                [2 * a, 2 * b, FIRST * a + b, FIRST * b + a]
            }));
        }

        /// For the hand at `i`, which has to be one there is.
        #[inline(always)]
        unsafe fn at(&self, i: usize, which: usize) -> usize {
            self.0.get_unchecked(i)[which] as usize
        }
    }

    /// The sums of `Pairs`. `boxed` makes the only ones there are, so where there
    /// is one the processor is right. `Lanes::four` reads around `v`, `g` and
    /// `w`: neither of them comes first or last.
    #[repr(C, align(64))]
    pub struct Table<R> {
        /// Both sides' weight through each card.
        s: [[f64; 2]; 64],
        v: [R; 64],
        less: [R; 64],
        g: [R; GRID],
        w: [[R; GRID]; 2],
        t: [f64; 2],
        rest: f64,
        /// The rows of `g` that are not all 0, a bit each.
        rows: u64,
    }

    #[inline(always)]
    fn both(cards: [u8; 2]) -> (usize, usize) {
        ((cards[0] & 63) as usize, (cards[1] & 63) as usize)
    }

    /// Ones in the first `n` of four lanes.
    #[inline(always)]
    unsafe fn first(n: usize) -> __m256d {
        static LANES: [u64; 8] = [!0, !0, !0, !0, 0, 0, 0, 0];
        _mm256_loadu_pd(LANES.as_ptr().add(4 - n.min(4)).cast())
    }

    impl<R: Lanes> Table<R> {
        /// None on another processor.
        pub fn boxed() -> Option<Box<Table<R>>> {
            let here = is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma");
            here.then(|| {
                Box::new(Table {
                    s: [[0.0; 2]; 64],
                    v: [R::ZERO; 64],
                    less: [R::ZERO; 64],
                    g: [R::ZERO; GRID],
                    w: [[R::ZERO; GRID]; 2],
                    t: [0.0; 2],
                    rest: 0.0,
                    rows: 0,
                })
            })
        }

        /// Adds w times what `n` makes of the rows c and d of a side, and of
        /// `less`, to `v` and to the rows c and d of `g`.
        #[inline(always)]
        unsafe fn add_rows(
            &mut self,
            side: usize,
            (c, d): (usize, usize),
            w: f32,
            n: impl Fn(R::V, R::V, R::V) -> [R::V; 3],
        ) {
            let of = self.w[side].as_ptr();
            let g = self.g.as_mut_ptr();
            let to = [self.v.as_mut_ptr(), g.add(c * ROW), g.add(d * ROW)];
            let w = R::every(R::new(w as f64));
            for j in (0..CARDS).step_by(R::WIDTH) {
                let (x, y) = (R::get(of.add(c * ROW + j)), R::get(of.add(d * ROW + j)));
                let more = n(x, y, R::get(self.less.as_ptr().add(j)));
                for (to, more) in to.into_iter().zip(more) {
                    R::put(to.add(j), R::times_sum(w, more, R::get(to.add(j))));
                }
            }
            self.rows |= 1 << c | 1 << d;
        }

        /// A field, to read from it and around it.
        #[inline(always)]
        fn field<T>(&self, at: usize) -> *const T {
            from_ref(self).cast::<u8>().wrapping_add(at).cast()
        }

        /// `Pairs::beside` for the four hands from the place `i` on.
        #[inline(always)]
        unsafe fn beside(&self, spots: &Spots, i: usize) -> __m256d {
            let s = self.field::<f64>(offset_of!(Self, s));
            let w = self.field::<R>(offset_of!(Self, w));
            let t = _mm256_broadcast_pd(&*self.t.as_ptr().cast());
            // Both sides of two hands, i and i + 2 or i + 1 and i + 3: unpacked
            // they are one side of all four, in order.
            let part = |i: usize| {
                let through = |card: usize| {
                    let (x, y) = (s.add(spots.at(i, card)), s.add(spots.at(i + 2, card)));
                    _mm256_loadu2_m128d(y, x)
                };
                let (x, y) = (w.add(spots.at(i, 2)), w.add(spots.at(i + 2, 2)));
                let ab = R::four([x, x.add(GRID), y, y.add(GRID)]);
                let (sa, sb) = (_mm256_sub_pd(through(0), ab), _mm256_sub_pd(through(1), ab));
                let left = _mm256_sub_pd(_mm256_sub_pd(_mm256_sub_pd(t, sa), sb), ab);
                [left, sa, sb, ab]
            };
            let (even, odd) = (part(i), part(i + 1));
            let times = |k: usize| {
                let x = _mm256_unpacklo_pd(even[k], odd[k]);
                _mm256_mul_pd(x, _mm256_unpackhi_pd(even[k], odd[k]))
            };
            let m = _mm256_add_pd(times(0), times(1));
            let m = _mm256_add_pd(_mm256_add_pd(m, times(2)), times(3));
            let [va, vb, ab, ba] = self.through(spots, i);
            let more = _mm256_sub_pd(_mm256_add_pd(va, vb), _mm256_add_pd(ab, ba));
            _mm256_add_pd(_mm256_add_pd(m, more), _mm256_set1_pd(self.rest))
        }

        /// `v` of either card of the four hands from the place `i` on, then `g`
        /// both ways round.
        #[inline(always)]
        unsafe fn through(&self, spots: &Spots, i: usize) -> [__m256d; 4] {
            let v = self.field::<u8>(offset_of!(Self, v));
            let g = self.field::<R>(offset_of!(Self, g));
            let card = |which: usize| {
                let one = |k: usize| v.add(spots.at(i + k, which) * (size_of::<R>() / 2)).cast();
                R::four([one(0), one(1), one(2), one(3)])
            };
            let pair = |which: usize| {
                let one = |k: usize| g.add(spots.at(i + k, which));
                R::four([one(0), one(1), one(2), one(3)])
            };
            [card(0), card(1), pair(2), pair(3)]
        }
    }

    // SAFETY of the blocks below: where there is a `Table` the processor has AVX2
    // and FMA, and the places read are checked first.
    impl<R: Lanes> Sums for Table<R> {
        fn clear(&mut self) {
            self.w = [[R::ZERO; GRID]; 2];
            self.rows = !0;
            self.take_out([&[], &[]]);
        }

        #[inline(always)]
        fn take_out(&mut self, hands: [&[Held]; 2]) {
            for (w, hands) in self.w.iter_mut().zip(hands) {
                for h in hands {
                    let (c, d) = both(h.cards);
                    w[c * ROW + d] = R::ZERO;
                    w[d * ROW + c] = R::ZERO;
                }
            }
            while self.rows != 0 {
                let row = self.rows.trailing_zeros() as usize * ROW;
                self.g[row..row + ROW].fill(R::ZERO);
                self.rows &= self.rows - 1;
            }
            self.v = [R::ZERO; 64];
            self.less = [R::ZERO; 64];
            self.s = [[0.0; 2]; 64];
            self.t = [0.0; 2];
            self.rest = 0.0;
        }

        #[inline(always)]
        fn load(&mut self, side: usize, hands: &[Held]) {
            let mut t = self.t[side];
            for h in hands {
                let (c, d) = both(h.cards);
                let w = h.weight as f64;
                self.w[side][c * ROW + d] = R::new(w);
                self.w[side][d * ROW + c] = R::new(w);
                self.s[c][side] += w;
                self.s[d][side] += w;
                t += w;
            }
            self.t[side] = t;
        }

        #[inline(always)]
        fn add(&mut self, side: usize, h: &Held) {
            let (c, d) = both(h.cards);
            unsafe { self.add_rows(1 - side, (c, d), h.weight, |x, y, _| [R::sum(x, y), y, x]) };
            let w = h.weight as f64;
            let same = self.w[1 - side][c * ROW + d].wide();
            let (sc, sd) = (self.s[c][1 - side], self.s[d][1 - side]);
            self.v[c] = self.v[c].plus(R::new(w * (sd - 2.0 * same)));
            self.v[d] = self.v[d].plus(R::new(w * (sc - 2.0 * same)));
            self.rest += w * (same - sc - sd);
            self.load(side, std::slice::from_ref(h));
        }

        #[inline(always)]
        fn read(
            &self,
            mine: &Mine,
            places: Range<usize>,
            tied: usize,
            by: [f64; 2],
            values: &mut [f64],
        ) {
            assert!(places.end + SPARE <= mine.spots.0.len().min(values.len()));
            for i in places.clone().step_by(4) {
                unsafe {
                    let (before, then) = (_mm256_set1_pd(by[0]), _mm256_set1_pd(by[1]));
                    let by = _mm256_blendv_pd(then, before, first(tied.saturating_sub(i)));
                    let by = _mm256_and_pd(by, first(places.end - i));
                    let more = _mm256_mul_pd(by, self.beside(&mine.spots, i));
                    let to = values.as_mut_ptr().add(i);
                    _mm256_storeu_pd(to, _mm256_add_pd(_mm256_loadu_pd(to), more));
                }
            }
        }

        #[inline(always)]
        fn read_all(&self, mine: &Mine, all: &mut [f64]) {
            assert!(mine.n + SPARE <= mine.spots.0.len().min(all.len()));
            for i in (0..mine.n).step_by(4) {
                unsafe { _mm256_storeu_pd(all.as_mut_ptr().add(i), self.beside(&mine.spots, i)) };
            }
        }

        #[inline(always)]
        fn weigh(&mut self, h: &Held, was: f64, now: f64) {
            let (c, d) = both(h.cards);
            self.w[0][c * ROW + d] = R::new(now);
            self.w[0][d * ROW + c] = R::new(now);
            for j in [c, d] {
                self.s[j][0] += now - was;
                self.less[j] = R::new(-self.s[j][0]);
            }
            self.t[0] += now - was;
        }

        #[inline(always)]
        fn pair_up(&mut self, h: &Held) {
            let (c, d) = both(h.cards);
            let n = |x, y, less| unsafe { [R::sum(R::sum(x, y), less); 3] };
            unsafe { self.add_rows(0, (c, d), h.weight, n) };
            let w = h.weight as f64;
            let same = self.w[0][c * ROW + d].wide();
            let [nc, nd] = [c, d].map(|j| w * (same - self.s[j][0]));
            let beside = w * (self.t[0] - self.s[c][0] - self.s[d][0] + same);
            self.v[c] = self.v[c].plus(R::new(-(nc + beside)));
            self.v[d] = self.v[d].plus(R::new(-(nd + beside)));
            self.only(h, nc + nd + beside);
            self.rest += beside;
        }

        #[inline(always)]
        fn only(&mut self, h: &Held, more: f64) {
            let (c, d) = both(h.cards);
            let g = &mut self.g[c * ROW + d];
            *g = g.plus(R::new(-more));
            self.rows |= 1 << c;
        }

        #[inline(always)]
        fn others(&self, h: &Held) -> f64 {
            let (a, b) = both(h.cards);
            self.t[1] - self.s[a][1] - self.s[b][1] + self.w[1][a * ROW + b].wide()
        }

        #[inline(always)]
        fn paired(&self, mine: &Mine, places: Range<usize>, values: &mut [f64]) {
            assert!(places.end + SPARE <= mine.spots.0.len().min(values.len()));
            for i in places.clone().step_by(4) {
                unsafe {
                    let [va, vb, ab, ba] = self.through(&mine.spots, i);
                    let m = _mm256_add_pd(_mm256_set1_pd(self.rest), _mm256_add_pd(va, vb));
                    let m = _mm256_sub_pd(_mm256_sub_pd(m, ab), ba);
                    let m = _mm256_and_pd(m, first(places.end - i));
                    let to = values.as_mut_ptr().add(i);
                    _mm256_storeu_pd(to, _mm256_add_pd(_mm256_loadu_pd(to), m));
                }
            }
        }
    }

    /// `ask.answer`, compiled for these processors.
    pub fn work_out<R: Lanes>(
        sums: [&mut Table<R>; 2],
        mine: &mut Mine,
        held: [&[Held]; 2],
        ask: impl Ask,
        to: [&mut [f64]; 2],
    ) {
        #[target_feature(enable = "avx2,fma")]
        fn work<R: Lanes, A: Ask>(
            sums: [&mut Table<R>; 2],
            mine: &mut Mine,
            held: [&[Held]; 2],
            ask: A,
            to: [&mut [f64]; 2],
        ) {
            mine.spots.find(&mine.cards);
            ask.answer(sums, mine, held, to);
        }
        // SAFETY: where there is a `Table` the processor has these.
        unsafe { work(sums, mine, held, ask, to) }
    }
}

/// O(n^3) reference used by tests.
pub fn terminal_cfv_brute(
    spot: &MwSpot,
    node: &MwNode,
    dealt: &[u8],
    p: usize,
    reach: [&[f32]; NP],
) -> Vec<f64> {
    let pay = spot.payoff_table(node, p);
    let (q, r) = others(p);
    let showdown = node.kind == super::tree::KIND_TERM_SHOWDOWN;
    let eval = if showdown {
        Some(spot.river.get(dealt))
    } else {
        None
    };
    let mut dmask = 0u64;
    for &c in dealt {
        dmask |= 1u64 << c;
    }
    let rank = |o: usize, j: usize| -> u32 {
        let h = &spot.hands[o][j];
        eval.unwrap().rank[crate::cards::combo_index(h.c1, h.c2)]
    };
    let cat = |mine: u32, theirs: u32| {
        if theirs < mine {
            0
        } else if theirs == mine {
            1
        } else {
            2
        }
    };
    let cache = std::sync::Mutex::new(std::collections::HashMap::new());
    spot.hands[p]
        .iter()
        .enumerate()
        .map(|(i, h)| {
            if h.mask & dmask != 0 {
                return 0.0;
            }
            let mut v = 0f64;
            for (jq, hq) in spot.hands[q].iter().enumerate() {
                if hq.mask & (h.mask | dmask) != 0 {
                    continue;
                }
                for (jr, hr) in spot.hands[r].iter().enumerate() {
                    if hr.mask & (h.mask | hq.mask | dmask) != 0 {
                        continue;
                    }
                    let w = reach[q][jq] as f64 * reach[r][jr] as f64;
                    if w == 0.0 {
                        continue;
                    }
                    let u = match (&spot.icm, showdown) {
                        // Exact: every player's hand strength.
                        (Some(icm), true) => {
                            let mut st = [0i32; NP];
                            st[p] = rank(p, i) as i32;
                            st[q] = rank(q, jq) as i32;
                            st[r] = rank(r, jr) as i32;
                            icm.values(node, st, &mut cache.lock().unwrap())[p]
                        }
                        (_, true) => {
                            let s = rank(p, i);
                            pay[cat(s, rank(q, jq))][cat(s, rank(r, jr))]
                        }
                        _ => pay[0][0],
                    };
                    v += w * u;
                }
            }
            v
        })
        .collect()
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::{cards::*, game::HandInfo};

    /// From 0 to 1.
    fn draw(seed: &mut u64) -> f64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 11) as f64 / (1u64 << 53) as f64
    }

    /// `wide::Table` and `Pairs` add the same numbers in the same order. On
    /// boards where few hands tie, many do and all do, for a few hands and for
    /// all, and for reaches whose products are too small for an f32.
    fn same_bits<R: Precision>() {
        let mut wide = Scratch::<R>::default();
        if let Tables::Plain(_) = wide.tables {
            return; // this processor has no AVX2
        }
        let mut plain = Scratch::<R> {
            tables: Tables::Plain([Pairs::boxed(), Pairs::boxed()]),
            ..Default::default()
        };
        let seed = &mut 41;
        let mut asked = 0;
        for board in ["Ks9d4c7h2s", "9h9d8c8s2c", "AsKdQcJhTs"] {
            let board = parse_cards(board).unwrap();
            for (share, most) in [(0.002, 1.0), (0.05, 1e-20), (0.3, 1.0), (1.0, 1e-37)] {
                let hands: [Vec<HandInfo>; NP] = std::array::from_fn(|_| {
                    let held = (0..NUM_COMBOS).filter(|_| draw(seed) < share);
                    let hand = |k| {
                        let (c1, c2) = combo_from_index(k);
                        let mask = card_mask(c1) | card_mask(c2);
                        let weight = 1.0;
                        HandInfo {
                            c1,
                            c2,
                            weight,
                            mask,
                        }
                    };
                    held.map(hand).collect()
                });
                let eval = MwRiverEval::new(&board, &hands);
                for turn in 0..24 {
                    let reach: [Vec<f32>; NP] = std::array::from_fn(|o| {
                        let mut one = || {
                            if draw(seed) < 0.4 {
                                0.0
                            } else {
                                most * draw(seed)
                            }
                        };
                        hands[o].iter().map(|_| one() as f32).collect()
                    });
                    let reach = reach.each_ref().map(|reach| &reach[..]);
                    let seats = [[0, 1, 2], [1, 0, 2], [2, 0, 1]][turn % 3];
                    // both opponents' hands count, or one's, or none's
                    let table: [[f64; 3]; 3] =
                        [[(); 3]; 3].map(|row| row.map(|_| draw(seed) - 0.5));
                    let both = turn / 3;
                    let counts = |o: usize| (both >> o & 1) * 2;
                    let of = |x: usize, y: usize| table[x.min(counts(0))][y.min(counts(1))];
                    let pay = std::array::from_fn(|x| std::array::from_fn(|y| of(x, y)));
                    let coef = basis_coeffs(&pay);
                    let order = [0; 4].map(|_| if turn < 12 { 0.0 } else { draw(seed) - 0.5 });
                    let mut answers = [&mut wide, &mut plain].map(|scratch| {
                        let mut bits = Vec::new();
                        scratch.hold(&eval, seats, reach);
                        for ask in 0..3 {
                            match ask {
                                0 => scratch.work_out(All),
                                1 => scratch.work_out(Showdown(&coef, order)),
                                _ => scratch.work_out(Order([order[0], order[1], pay[2][2]])),
                            }
                            for list in [&scratch.values, &scratch.all] {
                                let list = &list[..scratch.mine.n];
                                assert!(list.iter().all(|x| x.is_finite()));
                                bits.extend(list.iter().map(|x| x.to_bits()));
                            }
                        }
                        bits
                    });
                    asked += answers[0].iter().filter(|&&x| x != 0).count();
                    let [wide, plain] = answers.each_mut().map(std::mem::take);
                    assert!(wide == plain, "{board:?} {share} {turn}");
                }
            }
        }
        assert!(asked > 100_000, "{asked}");
    }

    #[test]
    fn both_tables_give_the_same_bits() {
        same_bits::<f32>();
        same_bits::<f64>();
    }
}
