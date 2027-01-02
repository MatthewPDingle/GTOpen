//! Tables for what prizes add to a showdown, per river, traverser and side.
//!
//! Where prizes are played for, a leaf also pays by which of the two opponents
//! has the better hand: for the pairs of their hands that both beat the
//! traverser's, for those that both lose to it, and for all pairs once the
//! traverser has folded (`MwIcm::order`). The kernels are in orders.metal.
//!
//! A side is a direction to go in from the traverser's strength, up or down, and
//! only pairs that lie beyond that strength count. So a hand (a, b) of the
//! traverser gets
//!
//!   all pairs beyond, less those with a, less those with b, plus those with both.
//!
//! In the last a is in one hand and b in the other, so they are a sum over the
//! strengths of a's hands (`steps`), with what b's hands weigh up to each
//! (`ranks`). The others depend on one card at most and are worked out once for
//! all hands that need them (`slots`).

use super::{
    hands::{cards_of, in_rows, none, number, Classes, HandTables, Mine},
    showdowns::{fit, held, ByCard, Strengths, HANDS, ROW},
};
use crate::multiway::{
    game::{MwRiverEval, MwSpot},
    tree::{others, NP},
};

/// The sides: hands that beat the traverser's, and hands that lose to it.
pub(super) const SIDES: usize = 2;

/// One side. Hands are counted in its direction, so "before" is nearer to the
/// traverser, and of a pair the "later" hand is the further one. The opponents
/// are in the order in which the first one's later hand makes the pair pay
/// `win`: going up that is the lower seat, going down the higher one.
#[derive(Default)]
pub(super) struct Order {
    /// `ByCard::rows`.
    pub rows: Vec<[u16; HANDS + 2]>,
    /// The hands of either opponent in order, in 32 parts of the same length,
    /// the last hand of each strength with the number of strengths so far.
    pub walk: Vec<u32>,
    /// By opponents' hand what of the other's shares a card with it: for each of
    /// its cards the sums before its strength and up to it, and of all. Then the
    /// other's strengths before it, whether one ties, and the same two cards.
    pub hands: Vec<[u16; 8]>,
    /// By card: where the sums of both opponents start, how many hands they
    /// have, its steps (first and how many), and its hands in `holdings`.
    pub cards: Vec<[u16; 8]>,
    /// By strength and card how many of both opponents' hands with the card come
    /// before it and up to it, 8 bits each. Once more after the last strength.
    pub ranks: Vec<u32>,
    /// By card the strengths its hands have.
    pub steps: Vec<u16>,
    /// By card the hands of both opponents (`hand | hand << 12 | card << 24`).
    pub holdings: Vec<u32>,
    /// By card and first strength beyond (6 and 10 bits): the first of the card's
    /// holdings from there on, and the second opponent's strengths before it.
    pub slots: Vec<u32>,
    /// By hand of the traverser, as `HandTables::mine` has them: the slots of both
    /// cards, how many steps to take, whether with the second card's, and whether
    /// the hand is there at all. Then the second opponent's strengths before the
    /// first one beyond, that one, and the first step.
    pub mine: Vec<[u32; 2]>,
    /// How long a part of either walk is, and how many strengths it has.
    parts: [usize; 2],
    strengths: [usize; 2],
    sums: usize,
}

impl Order {
    pub fn new(
        spot: &MwSpot,
        t: &HandTables,
        eval: &MwRiverEval,
        p: usize,
        side: usize,
        mine: &[Mine],
        class: &Classes,
    ) -> Order {
        let down = side == 1;
        let (q, r) = others(p);
        let cards = t.cards();
        let mut who = [q, r];
        let mut hands = held(spot, t, eval, who);
        let mut classes: Vec<u16> = hands.iter().flatten().map(|h| h.class).collect();
        classes.sort_unstable();
        classes.dedup();
        if down {
            who.reverse();
            hands.reverse();
            hands.iter_mut().for_each(|h| h.reverse());
            classes.reverse();
        }
        // strengths by number from here on
        let first_from = |class: u16, itself: bool| {
            classes.partition_point(|&c| match down {
                false => c < class || (c == class && !itself),
                true => c > class || (c == class && !itself),
            }) as u16
        };
        for h in hands.iter_mut().flatten() {
            h.class = first_from(h.class, true);
        }
        let nobody = none(spot, q) as u16;
        let by = ByCard::new(cards, &hands, nobody);
        let mut me = Order {
            rows: by.rows,
            hands: vec![[0; 8]; nobody as usize + 1 + none(spot, r) as usize + 1],
            sums: by.sums,
            ..Order::default()
        };

        let mut own = [Vec::new(), Vec::new()];
        for (i, hands) in hands.iter().enumerate() {
            let start = me.walk.len();
            for (j, h) in hands.iter().enumerate() {
                let last = hands.get(j + 1).is_none_or(|next| next.class != h.class);
                if last {
                    own[i].push(h.class);
                }
                let so_far = if last { own[i].len() as u32 } else { 0 };
                me.walk.push(h.at as u32 | so_far << 16);
            }
            me.parts[i] = hands.len().div_ceil(ROW);
            me.walk.resize(start + me.parts[i] * ROW, nobody as u32);
            me.strengths[i] = own[i].len();
        }
        let up_to = |i: usize, c: usize, class: u16| {
            let of = &by.classes[i][c];
            [
                of.partition_point(|&k| k < class),
                of.partition_point(|&k| k <= class),
            ]
        };
        for (i, hands) in hands.iter().enumerate() {
            let other = 1 - i;
            let start = |c: usize| by.starts[other][c];
            for h in hands {
                let [c, d] = h.cards;
                let [[a, b], [e, f]] =
                    [c, d].map(|c| up_to(other, c, h.class).map(|n| start(c) + n as u16));
                let [all_c, all_d] = [c, d].map(|c| start(c) + by.classes[other][c].len() as u16);
                let before = own[other].partition_point(|&k| k < h.class);
                let ties = own[other].get(before) == Some(&h.class);
                let same = number(spot, who[other], t.live[c], t.live[d]) as u16;
                let same = same + if who[other] == q { 0 } else { nobody + 1 };
                me.hands[h.at as usize] = [
                    a,
                    b,
                    e,
                    f,
                    all_c,
                    all_d,
                    before as u16 | (ties as u16) << 15,
                    same,
                ];
            }
        }

        let strengths = classes.len() as u16;
        for k in 0..=strengths {
            me.ranks.extend((0..cards).map(|c| {
                let ([a, b], [e, f]) = (up_to(0, c, k), up_to(1, c, k));
                (a | b << 8 | e << 16 | f << 24) as u32
            }));
        }
        let mut holdings = Vec::new();
        for (c, all) in t.holdings(spot, p, class).into_iter().enumerate() {
            let mut all: Vec<(u16, u32)> = (all.into_iter())
                .map(|(class, u)| {
                    let (x, y) = (u & 2047, (u >> 11 & 2047) + nobody as u32 + 1);
                    let (x, y) = if down { (y, x) } else { (x, y) };
                    (first_from(class, true), x | y << 12 | (u >> 22) << 24)
                })
                .collect();
            all.sort_unstable();
            let first = me.steps.len();
            let mut steps: Vec<u16> = all.iter().map(|h| h.0).collect();
            steps.dedup();
            me.steps.extend(steps);
            let [f, g] = [0, 1].map(|i: usize| by.classes[i][c].len() as u16);
            me.cards.push([
                by.starts[0][c],
                by.starts[1][c],
                f,
                g,
                first as u16,
                (me.steps.len() - first) as u16,
                all.len() as u16,
                0,
            ]);
            holdings.push(all);
        }

        // what a hand of the traverser needs depends on its strength only by the
        // first one beyond it
        let mine_at = Strengths::new(spot, t, eval, p);
        let beyond: Vec<u16> = (mine_at.classes.iter())
            .map(|&class| first_from(class, false))
            .collect();
        for (s, &k) in beyond.iter().enumerate() {
            for c in (0..cards).filter(|&c| mine_at.holds(s, c)) {
                let from = holdings[c].partition_point(|h| h.0 < k) as u32;
                let done = own[1].partition_point(|&o| o < k) as u32;
                me.slots
                    .push(c as u32 | (k as u32) << 6 | from << 16 | done << 22);
            }
        }
        me.slots.sort_unstable();
        me.slots.dedup();
        // lanes that work side by side should have lists of the same length
        let left = |s: &u32| holdings[(s & 63) as usize].len() as u32 - (s >> 16 & 63);
        me.slots.sort_by_key(|s| std::cmp::Reverse(left(s)));
        let mut slot = vec![0u32; cards * (strengths as usize + 1)];
        for (i, s) in me.slots.iter().enumerate() {
            slot[(s >> 6 & 1023) as usize * cards + (s & 63) as usize] = i as u32;
        }
        let steps_from = |c: usize, k: u16| {
            let [first, count] = [4, 5].map(|i: usize| me.cards[c][i] as usize);
            let before = me.steps[first..first + count].partition_point(|&s| s < k);
            [first + before, count - before]
        };
        me.mine = (mine.iter())
            .map(|m| {
                let Some(s) = mine_at.of(m) else {
                    return [0; 2];
                };
                let k = beyond[s];
                let two = cards_of(m);
                let [a, b] = two.map(|c| slot[k as usize * cards + c]);
                let [x, y] = two.map(|c| steps_from(c, k));
                let second = y[1] < x[1];
                let [first, count] = if second { y } else { x };
                let done = own[1].partition_point(|&o| o < k) as u32;
                [
                    a | b << 12 | (count as u32) << 24 | (second as u32) << 30 | 1 << 31,
                    done | (k as u32) << 10 | (first as u32) << 20,
                ]
            })
            .collect();
        let rows = holdings.into_iter();
        let rows = rows.map(|l| l.into_iter().map(|h| h.1).collect()).collect();
        me.holdings = in_rows(rows, nobody as u32 | (nobody as u32) << 12);
        me
    }

    /// What it takes.
    pub fn bytes(&self) -> usize {
        size_of_val(&self.rows[..])
            + size_of_val(&self.walk[..])
            + size_of_val(&self.hands[..])
            + size_of_val(&self.cards[..])
            + size_of_val(&self.ranks[..])
            + size_of_val(&self.steps[..])
            + size_of_val(&self.holdings[..])
            + size_of_val(&self.slots[..])
            + size_of_val(&self.mine[..])
    }
}

/// The tables of all rivers, one after the other, with where each starts and
/// how long some of its parts are.
#[derive(Default)]
pub(super) struct Orders {
    /// Per river, traverser and side: rows and how many, both walks and how long
    /// a part of them is, hands, cards, ranks, steps, holdings (in fours), slots
    /// and how many, the traverser's hands, both opponents' strengths.
    pub at: Vec<[u32; 16]>,
    pub all: Order,
    /// Room for the most sums, strengths (from none to all, and one more for what
    /// is not wanted) and slots a traverser meets.
    pub room: [[u32; 3]; NP],
}

impl Orders {
    /// (No order: nobody asks for that side.)
    pub fn add(&mut self, p: usize, order: Option<Order>) {
        let Some(one) = order else {
            self.at.push([0; 16]);
            return;
        };
        let all = &mut self.all;
        let walk = all.walk.len();
        self.at.push(
            [
                all.rows.len() / ROW,
                one.rows.len() / ROW,
                walk,
                walk + one.parts[0] * ROW,
                one.parts[0],
                one.parts[1],
                all.hands.len(),
                all.cards.len(),
                all.ranks.len(),
                all.steps.len(),
                all.holdings.len() / 4,
                all.slots.len(),
                one.slots.len(),
                all.mine.len(),
                one.strengths[0],
                one.strengths[1],
            ]
            .map(|n| n as u32),
        );
        let strengths = one.strengths[0].max(one.strengths[1]) + 2;
        fit(&mut self.room[p], [one.sums, strengths, one.slots.len()], 0);
        all.rows.extend(one.rows);
        all.walk.extend(one.walk);
        all.hands.extend(one.hands);
        all.cards.extend(one.cards);
        all.ranks.extend(one.ranks);
        all.steps.extend(one.steps);
        all.holdings.extend(one.holdings);
        all.slots.extend(one.slots);
        all.mine.extend(one.mine);
    }
}
