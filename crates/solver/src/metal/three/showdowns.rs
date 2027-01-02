//! Tables for showdowns, per river and traverser.
//!
//! Many threads value a few leaves together and keep what they work out next
//! to the cores. So nothing may wait for the hand before, as it does when the
//! CPU walks the hands from weak to strong. Instead the kernels make sums over
//! an opponent's hands with a card, from the weakest on, and these tables say
//! where a hand of the traverser finds what counts for it. A strength is one of
//! the traverser's; a slot is a strength together with a card held at it.

use super::{
    hands::{cards_of, in_rows, none, number, stride, Classes, HandTables, Mine, DEAD},
    orders::{Order, SIDES},
};
use crate::multiway::{
    game::{MwRiverEval, MwSpot},
    tree::{others, NP},
};

/// Lanes of a simdgroup: they share a row of pieces.
pub(super) const ROW: usize = 32;

/// What becomes of an opponent's hand from one strength to the next, as two
/// bits: it is not stronger from now on, it is weaker from now on. A hand that
/// beats all of the traverser's never changes.
const NEVER: u32 = 0;
const TIES: u32 = 1;
const PASSED: u32 = 2;
const WHOLE: u32 = 3;

/// No strength: nothing is written after this one, or the board blocks a hand.
const NO_STRENGTH: u32 = 1023;

/// The traverser's strengths on a river, and who has them.
pub(super) struct Strengths {
    pub classes: Vec<u16>,
    /// By strength, the cards held.
    held: Vec<u64>,
    /// By hand.
    of: Vec<u32>,
}

impl Strengths {
    pub fn new(spot: &MwSpot, t: &HandTables, eval: &MwRiverEval, p: usize) -> Strengths {
        let mut classes: Vec<u16> = eval.places[p].iter().map(|h| h.class).collect();
        classes.dedup();
        let mut held = vec![0u64; classes.len()];
        let mut of = vec![NO_STRENGTH; spot.hands[p].len()];
        for h in &eval.places[p] {
            let s = classes.binary_search(&h.class).unwrap();
            of[h.hand as usize] = s as u32;
            for c in h.cards {
                held[s] |= 1 << t.seat[c as usize];
            }
        }
        Strengths { classes, held, of }
    }

    fn len(&self) -> usize {
        self.classes.len()
    }

    pub fn holds(&self, s: usize, card: usize) -> bool {
        self.held[s] >> card & 1 == 1
    }

    /// The strength a hand of the traverser is valued at, unless the board
    /// blocks it.
    pub fn of(&self, mine: &Mine) -> Option<usize> {
        let of = self.of.get(mine[3] as usize);
        of.filter(|&&s| s != NO_STRENGTH).map(|&s| s as usize)
    }

    /// Goes through hands from weak to strong with what becomes of them at each
    /// strength. The hands left at the end beat all of the traverser's.
    fn changes(&self, classes: &[u16], mut at: impl FnMut(Option<usize>, &[(usize, u32)])) {
        let (mut next, mut tied) = (0, 0..0);
        for (s, &class) in self.classes.iter().enumerate() {
            let mut all: Vec<(usize, u32)> = tied.map(|i| (i, PASSED)).collect();
            let from = classes.partition_point(|&c| c < class);
            let to = classes.partition_point(|&c| c <= class);
            all.extend((next..from).map(|i| (i, WHOLE)));
            all.extend((from..to).map(|i| (i, TIES)));
            (next, tied) = (to, from..to);
            at(Some(s), &all);
        }
        let left: Vec<_> = (next..classes.len()).map(|i| (i, NEVER)).collect();
        at(None, &left);
    }
}

/// Changes a lane takes at once in `One::rows`.
const CHANGES: usize = 6;

/// After this change a state or a slot is written, or the sums of a strength.
const STATE: u32 = 1 << 30;
const SLOT: u32 = 1 << 31;
const SUMS: u32 = 1 << 31;

/// Against one opponent, while the hands of the one who folded still block
/// cards. A state is what the opponent's hands with a card count for between
/// two changes.
#[derive(Default)]
pub(super) struct One {
    /// The changes by card and strength in rows of 32 pieces, a card's in one
    /// row: where the piece writes (state, slot), the card with the first and
    /// last lane that has it, then the changes.
    pub rows: Vec<[u32; CHANGES + 2]>,
    /// The changes of all hands from weak to strong, in 32 parts of the same
    /// length.
    pub walk: Vec<[u32; 2]>,
    /// By slot the hands of the one who folded, with the state of their other
    /// card: where they start and how many fours, and the slot.
    pub slots: Vec<[u32; 2]>,
    pub lists: Vec<u32>,
    /// By hand of the traverser, as `HandTables::mine` has them: the states and
    /// slots of both cards, and the strength.
    pub hands: Vec<[u32; 2]>,
    states: usize,
    strengths: usize,
}

impl One {
    /// `x`: the opponent who is still in, `y`: the one who folded.
    pub fn new(
        spot: &MwSpot,
        t: &HandTables,
        eval: &MwRiverEval,
        p: usize,
        [x, y]: [usize; 2],
        mine: &[Mine],
    ) -> One {
        let cards = t.cards();
        let nobody = none(spot, x) | none(spot, y) << 11;
        let strengths = Strengths::new(spot, t, eval, p);
        let theirs = &eval.places[x];
        let classes: Vec<u16> = theirs.iter().map(|h| h.class).collect();

        // by card its changes, and by strength its state and slot
        let mut walk: Vec<[u32; 2]> = Vec::new();
        let mut changes: Vec<Vec<u32>> = vec![vec![nobody | STATE]; cards];
        let mut state = vec![vec![0u32; strengths.len()]; cards];
        let mut slot = vec![vec![0u32; strengths.len()]; cards];
        let (mut states, mut slots) = (vec![1u32; cards], vec![0u32; cards]);
        strengths.changes(&classes, |s, all| {
            let mut moved = 0u64;
            for &(i, how) in all {
                let h = &theirs[i];
                let [c, d] = h.cards.map(|c| t.seat[c as usize] as usize);
                let pair = h.hand as u32 | number(spot, y, h.cards[0], h.cards[1]) << 11;
                walk.push([pair | how << 22, (c | d << 6) as u32]);
                for (c, d) in [(c, d), (d, c)] {
                    changes[c].push(pair | (d as u32) << 22 | how << 28);
                    moved |= 1 << c;
                }
            }
            let Some(s) = s else { return };
            match walk.last_mut() {
                Some(w) if w[1] & SUMS == 0 => w[1] |= SUMS | (s as u32) << 12,
                _ => walk.push([nobody, SUMS | (s as u32) << 12]),
            }
            for c in 0..cards {
                if moved >> c & 1 == 1 {
                    *changes[c].last_mut().unwrap() |= STATE;
                    states[c] += 1;
                }
                state[c][s] = states[c] - 1;
                if strengths.holds(s, c) {
                    if changes[c].last().unwrap() & SLOT != 0 {
                        changes[c].push(nobody);
                    }
                    *changes[c].last_mut().unwrap() |= SLOT;
                    slot[c][s] = slots[c];
                    slots[c] += 1;
                }
            }
        });
        let part = walk.len().div_ceil(ROW).next_multiple_of(4);
        walk.resize(part * ROW, [nobody, 0]);

        let mut me = One {
            walk,
            strengths: strengths.len(),
            ..One::default()
        };
        let nothing = {
            let mut row = [nobody; CHANGES + 2];
            row[..2].fill(0);
            row
        };
        let (mut first_state, mut first_slot) = (Vec::new(), Vec::new());
        let (mut to_state, mut to_slot) = (0, 0);
        for (c, changes) in changes.iter().enumerate() {
            first_state.push(to_state);
            first_slot.push(to_slot);
            let first = room_in_row(&mut me.rows, changes.len().div_ceil(CHANGES), nothing);
            let last = first + changes.len().div_ceil(CHANGES) - 1;
            for piece in changes.chunks(CHANGES) {
                let mut row = nothing;
                row[0] = to_state | to_slot << 16;
                row[1] = (c | first << 6 | last << 11) as u32;
                row[2..2 + piece.len()].copy_from_slice(piece);
                me.rows.push(row);
                let ends = |what: u32| piece.iter().filter(|&&s| s & what != 0).count() as u32;
                to_state += ends(STATE);
                to_slot += ends(SLOT);
            }
        }
        me.rows.resize(me.rows.len().next_multiple_of(ROW), nothing);
        me.states = to_state as usize;

        let mut out = vec![true; stride(spot.hands[y].len()) + 1];
        eval.places[y]
            .iter()
            .for_each(|h| out[h.hand as usize] = false);
        for a in 0..cards {
            for s in (0..strengths.len()).filter(|&s| strengths.holds(s, a)) {
                let from = me.lists.len() / 4;
                for c in (0..cards).filter(|&c| c != a) {
                    let h = number(spot, y, t.live[a], t.live[c]);
                    if !out[h as usize] {
                        me.lists.push(h | (first_state[c] + state[c][s]) << 11);
                    }
                }
                me.lists
                    .resize(me.lists.len().next_multiple_of(4), none(spot, y));
                let fours = me.lists.len() / 4 - from;
                me.slots
                    .push([(from | fours << 20) as u32, me.slots.len() as u32]);
            }
        }
        // lanes that work side by side should have lists of the same length
        me.slots.sort_by_key(|s| std::cmp::Reverse(s[0] >> 20));
        me.hands = (mine.iter())
            .map(|m| match strengths.of(m) {
                None => [63 << 26, 15 << 24],
                Some(s) => {
                    let of =
                        |first: &[u32], at: &[Vec<u32>]| cards_of(m).map(|c| first[c] + at[c][s]);
                    let ([a, b], [c, d]) = (of(&first_state, &state), of(&first_slot, &slot));
                    let s = s as u32;
                    [a | b << 13 | s << 26, c | d << 12 | (s >> 6) << 24]
                }
            })
            .collect();
        me
    }
}

/// Fills a row up if `pieces` more do not fit in it. The lane that comes next.
fn room_in_row<T: Copy>(rows: &mut Vec<T>, pieces: usize, nothing: T) -> usize {
    if rows.len() % ROW + pieces > ROW {
        rows.resize(rows.len().next_multiple_of(ROW), nothing);
    }
    rows.len() % ROW
}

/// Hands a lane takes at once in `ByCard::rows`.
pub(super) const HANDS: usize = 14;

/// A hand of an opponent on its way into the tables: where the kernels keep its
/// weight, how strong it is, and its cards as they number them.
#[derive(Clone, Copy)]
pub(super) struct Held {
    pub at: u16,
    pub class: u16,
    pub cards: [usize; 2],
}

/// The hands of both opponents on a river, the weakest first. Their weights lie
/// one after the other, with one of nobody after each.
pub(super) fn held(
    spot: &MwSpot,
    t: &HandTables,
    eval: &MwRiverEval,
    [q, r]: [usize; 2],
) -> [Vec<Held>; 2] {
    let half = none(spot, q) as u16 + 1;
    [(q, 0), (r, half)].map(|(k, first)| {
        let hands = eval.places[k].iter().map(|h| Held {
            at: first + h.hand,
            class: h.class,
            cards: h.cards.map(|c| t.seat[c as usize] as usize),
        });
        hands.collect()
    })
}

/// The hands of two opponents by card in rows of 32 pieces, a card's in one row,
/// for the sums over them up to each hand (`add_up` in leaves.metal).
pub(super) struct ByCard {
    /// Where the piece writes, its first lane and how many hands it has, the
    /// hands.
    pub rows: Vec<[u16; HANDS + 2]>,
    /// By opponent and card: where the sums start, with that of no hand, and how
    /// strong its hands are.
    pub starts: [Vec<u16>; 2],
    pub classes: [Vec<Vec<u16>>; 2],
    /// How many sums there are, with one that nobody reads.
    pub sums: usize,
}

impl ByCard {
    /// `hands` by opponent in the order they are added up.
    pub fn new(cards: usize, hands: &[Vec<Held>; 2], nobody: u16) -> ByCard {
        let mut me = ByCard {
            rows: Vec::new(),
            starts: [vec![0; cards], vec![0; cards]],
            classes: [vec![Vec::new(); cards], vec![Vec::new(); cards]],
            sums: 0,
        };
        let mut to = 0u16;
        let mut idle = [nobody; HANDS + 2];
        idle[1] = 0;
        for (i, hands) in hands.iter().enumerate() {
            let mut of_card = vec![vec![nobody]; cards];
            for h in hands {
                for c in h.cards {
                    of_card[c].push(h.at);
                    me.classes[i][c].push(h.class);
                }
            }
            for (c, hands) in of_card.iter().enumerate() {
                me.starts[i][c] = to;
                let lane = room_in_row(&mut me.rows, hands.len().div_ceil(HANDS), idle);
                for piece in hands.chunks(HANDS) {
                    let mut row = idle;
                    row[0] = to;
                    row[1] = (lane | piece.len() << 8) as u16;
                    row[2..2 + piece.len()].copy_from_slice(piece);
                    me.rows.push(row);
                    to += piece.len() as u16;
                }
            }
        }
        me.rows.resize(me.rows.len().next_multiple_of(ROW), idle);
        for (i, row) in me.rows.iter_mut().enumerate() {
            if row[1] == 0 {
                // a lane without a card writes the last sum, which nobody reads
                row[0] = to;
                row[1] = ((i % ROW) | (1 << 8)) as u16;
            }
        }
        me.sums = to as usize + 1;
        me
    }
}

/// Against both opponents.
///
/// A hand's place among those with a card, from weak to strong, says how much
/// of the card's weight is weaker and how much is not stronger. The kernel makes
/// the sums up to every place; these tables say where to look, for each strength
/// and card, and once more above all strengths, where every hand counts.
#[derive(Default)]
pub(super) struct Two {
    /// `ByCard::rows`.
    pub rows: Vec<[u16; HANDS + 2]>,
    /// By strength and card: the places after the weaker hands and after those
    /// not stronger, for both opponents.
    pub places: Vec<[u16; 4]>,
    /// By strength the cards whose places change: before and after, with the
    /// card and the strength that is complete then.
    pub moves: Vec<[u32; 4]>,
    /// The hands both opponents can have, by strength as they tie and pass.
    pub same: Vec<[u32; 2]>,
    /// By slot its card and strength, and how many of the hands with the card
    /// are weaker and not stronger.
    pub slots: Vec<u32>,
    /// By hand of the traverser, as `HandTables::mine` has them: the slots of
    /// both cards at its strength and above all, and the strength.
    pub hands: Vec<[u32; 2]>,
    /// By card the hands of both opponents on this river, the weakest first.
    pub holdings: Vec<u32>,
    sums: usize,
    strengths: usize,
}

impl Two {
    pub fn new(
        spot: &MwSpot,
        t: &HandTables,
        eval: &MwRiverEval,
        p: usize,
        mine: &[Mine],
        class: &Classes,
    ) -> Two {
        let (q, r) = others(p);
        let cards = t.cards();
        let strengths = Strengths::new(spot, t, eval, p);
        let above = strengths.len();
        let mut me = Two {
            strengths: strengths.len(),
            ..Two::default()
        };
        let ByCard {
            rows,
            starts,
            classes,
            sums,
        } = ByCard::new(cards, &held(spot, t, eval, [q, r]), none(spot, q) as u16);
        (me.rows, me.sums) = (rows, sums);

        let place = |i: usize, c: usize, s: usize| -> [u16; 2] {
            let of = &classes[i][c];
            let n = match strengths.classes.get(s) {
                Some(&s) => [
                    of.partition_point(|&h| h < s),
                    of.partition_point(|&h| h <= s),
                ],
                None => [of.len(); 2],
            };
            n.map(|n| starts[i][c] + n as u16)
        };
        let mut before: Vec<[u16; 4]> = (0..cards)
            .map(|c| {
                let [x, y] = [0, 1].map(|i: usize| starts[i][c]);
                [x, x, y, y]
            })
            .collect();
        for s in 0..=above {
            let from = me.moves.len();
            for (c, before) in before.iter_mut().enumerate() {
                let ([a, b], [d, e]) = (place(0, c, s), place(1, c, s));
                let after = [a, b, d, e];
                me.places.push(after);
                if after != *before {
                    let [old, new] = [*before, after].map(|p| p.map(|p| p as u32));
                    me.moves.push([
                        old[0] | old[1] << 13 | (c as u32) << 26,
                        old[2] | old[3] << 13,
                        new[0] | new[1] << 13,
                        new[2] | new[3] << 13,
                    ]);
                    *before = after;
                }
            }
            if me.moves.len() == from {
                me.moves.push([0; 4]);
            }
            let last = me.moves.len() - 1;
            for (i, m) in me.moves.iter_mut().enumerate().skip(from) {
                let done = if i == last { s as u32 } else { NO_STRENGTH };
                m[2] |= (done & 63) << 26;
                m[3] |= (done >> 6) << 26;
            }
        }

        let both: Vec<(u16, u32)> = (eval.places[q].iter())
            .filter_map(|h| {
                let y = number(spot, r, h.cards[0], h.cards[1]);
                (y != none(spot, r)).then_some((h.class, h.hand as u32 | y << 11))
            })
            .collect();
        let both_classes: Vec<u16> = both.iter().map(|h| h.0).collect();
        let nothing = none(spot, q) | none(spot, r) << 11;
        strengths.changes(&both_classes, |s, all| {
            let from = me.same.len();
            // above all strengths those left count too
            let how = |how: u32| if how == NEVER { WHOLE } else { how };
            let entry = |&(i, h): &(usize, u32)| [both[i].1 | how(h) << 22, NO_STRENGTH];
            me.same.extend(all.iter().map(entry));
            if s.is_none() {
                // (and those that tied with the last)
                let class = strengths.classes.last();
                let tied = both.iter().filter(|h| Some(&h.0) == class);
                me.same
                    .extend(tied.map(|h| [h.1 | PASSED << 22, NO_STRENGTH]));
            }
            if me.same.len() == from {
                me.same.push([nothing, NO_STRENGTH]);
            }
            me.same.last_mut().unwrap()[1] = s.unwrap_or(above) as u32;
        });

        let holdings = t.holdings(spot, p, class);
        for s in 0..=above {
            for c in (0..cards).filter(|&c| s == above || strengths.holds(s, c)) {
                let of = &holdings[c];
                let up_to = |most: u16| of.partition_point(|h| h.0 < most) as u32;
                let [weaker, tied] = match strengths.classes.get(s) {
                    Some(&s) => [up_to(s), up_to(s + 1)],
                    None => [of.len() as u32; 2],
                };
                me.slots
                    .push(c as u32 | (s as u32) << 6 | weaker << 16 | tied << 22);
            }
        }
        // lanes that work side by side should have lists of the same length
        me.slots.sort_by_key(|s| std::cmp::Reverse(s >> 22));
        let mut slot = vec![0u32; cards * (above + 1)];
        for (i, s) in me.slots.iter().enumerate() {
            slot[(s >> 6 & 1023) as usize * cards + (s & 63) as usize] = i as u32;
        }
        me.hands = (mine.iter())
            .map(|m| match strengths.of(m) {
                None => [255 << 24, 3 << 24],
                Some(s) => {
                    let at = |s: usize| cards_of(m).map(|c| slot[s * cards + c]);
                    let ([a, b], [c, d]) = (at(s), at(above));
                    let s = s as u32;
                    [a | b << 12 | (s & 255) << 24, c | d << 12 | (s >> 8) << 24]
                }
            })
            .collect();
        let rows = holdings.into_iter();
        let rows = rows.map(|l| l.into_iter().map(|h| h.1).collect()).collect();
        me.holdings = in_rows(rows, nothing);
        me
    }
}

/// The tables of all rivers, one after the other, with where each starts and
/// how long some of its parts are.
#[derive(Default)]
pub(super) struct Ones {
    /// Per river, traverser and opponent: rows, how many, walk, how long a part
    /// of it is, slots, how many, lists (in fours), hands.
    pub at: Vec<[u32; 8]>,
    pub all: One,
    /// Room for the most states, strengths and slots a traverser meets, and one
    /// more of each for what is written and not wanted.
    pub room: [[u32; 3]; NP],
}

impl Ones {
    pub fn add(&mut self, p: usize, one: One) {
        let all = &mut self.all;
        self.at.push([
            (all.rows.len() / ROW) as u32,
            (one.rows.len() / ROW) as u32,
            all.walk.len() as u32,
            (one.walk.len() / ROW) as u32,
            all.slots.len() as u32,
            one.slots.len() as u32,
            (all.lists.len() / 4) as u32,
            all.hands.len() as u32,
        ]);
        fit(
            &mut self.room[p],
            [one.states, one.strengths, one.slots.len()],
            1,
        );
        all.rows.extend(one.rows);
        all.walk.extend(one.walk);
        all.slots.extend(one.slots);
        all.lists.extend(one.lists);
        all.hands.extend(one.hands);
    }
}

#[derive(Default)]
pub(super) struct Twos {
    /// Per river and traverser: rows, how many, places, strengths, moves, how
    /// many, same, how many, slots, how many, hands, holdings (in fours).
    pub at: Vec<[u32; 12]>,
    pub all: Two,
    /// Room for the most sums, strengths and slots a traverser meets: with the
    /// one above all, and one more for what is written and not wanted.
    pub room: [[u32; 3]; NP],
}

impl Twos {
    pub fn add(&mut self, p: usize, two: Two) {
        let all = &mut self.all;
        self.at.push([
            (all.rows.len() / ROW) as u32,
            (two.rows.len() / ROW) as u32,
            all.places.len() as u32,
            two.strengths as u32,
            all.moves.len() as u32,
            two.moves.len() as u32,
            all.same.len() as u32,
            two.same.len() as u32,
            all.slots.len() as u32,
            two.slots.len() as u32,
            all.hands.len() as u32,
            (all.holdings.len() / 4) as u32,
        ]);
        fit(
            &mut self.room[p],
            [two.sums, two.strengths + 1, two.slots.len()],
            1,
        );
        all.rows.extend(two.rows);
        all.places.extend(two.places);
        all.moves.extend(two.moves);
        all.same.extend(two.same);
        all.slots.extend(two.slots);
        all.hands.extend(two.hands);
        all.holdings.extend(two.holdings);
    }
}

pub(super) fn fit(room: &mut [u32; 3], needed: [usize; 3], more: usize) {
    for (room, n) in room.iter_mut().zip(needed) {
        *room = (*room).max((n + more) as u32);
    }
}

/// Which pairs of the opponents' hands pay by their order: those that both beat
/// the traverser's hand, those that both lose to it, and all.
pub(super) const COUNTS: [fn([u16; NP]) -> bool; SIDES + 1] = [
    |[mine, x, y]| x > mine && y > mine,
    |[mine, x, y]| x < mine && y < mine,
    |_| true,
];

/// A river's tables for all traversers.
pub(super) struct River {
    pub ones: Vec<(usize, One)>,
    pub twos: Vec<Two>,
    pub relations: [Vec<u16>; NP],
    /// By traverser and side, where prizes ask for it.
    pub orders: Vec<(usize, Option<Order>)>,
    /// `HandTables::ahead` by what counts (`COUNTS`) and traverser.
    pub ahead: [[Vec<u8>; NP]; SIDES + 1],
}

impl River {
    pub fn new(spot: &MwSpot, t: &HandTables, eval: &MwRiverEval, mine: &[Vec<Mine>; NP]) -> River {
        let class = super::hands::classes(spot, eval);
        debug_assert!(class.iter().all(|c| c.last() == Some(&DEAD)));
        let one = |i: usize| {
            let p = i / 2;
            let (q, r) = others(p);
            let two = if i % 2 == 0 { [q, r] } else { [r, q] };
            (p, One::new(spot, t, eval, p, two, &mine[p]))
        };
        let by_order = (spot.icm.as_ref()).map_or([[false; SIDES]; NP], |icm| icm.by_order());
        let order = |i: usize| {
            let (p, side) = (i / SIDES, i % SIDES);
            let new = || Order::new(spot, t, eval, p, side, &mine[p], &class);
            (p, by_order[p][side].then(new))
        };
        // (a traverser who has folded has the tables of the first side)
        let ahead = |i: usize, p: usize| match by_order[p][i % SIDES] {
            true => t.ahead(p, &class, COUNTS[i]),
            false => Vec::new(),
        };
        River {
            ones: (0..2 * NP).map(one).collect(),
            twos: (0..NP)
                .map(|p| Two::new(spot, t, eval, p, &mine[p], &class))
                .collect(),
            relations: std::array::from_fn(|p| t.relations(p, &class)),
            orders: (0..SIDES * NP).map(order).collect(),
            ahead: std::array::from_fn(|i| std::array::from_fn(|p| ahead(i, p))),
        }
    }

    /// What its tables take.
    pub fn bytes(&self) -> usize {
        let ones = self.ones.iter().map(|(_, t)| {
            size_of_val(&t.rows[..])
                + size_of_val(&t.walk[..])
                + size_of_val(&t.slots[..])
                + size_of_val(&t.lists[..])
                + size_of_val(&t.hands[..])
        });
        let twos = self.twos.iter().map(|t| {
            size_of_val(&t.rows[..])
                + size_of_val(&t.places[..])
                + size_of_val(&t.moves[..])
                + size_of_val(&t.same[..])
                + size_of_val(&t.slots[..])
                + size_of_val(&t.hands[..])
                + size_of_val(&t.holdings[..])
        });
        let relations = self.relations.iter().map(|r| size_of_val(&r[..]));
        let orders = self.orders.iter().flat_map(|(_, t)| t).map(Order::bytes);
        let ahead = self.ahead.iter().flatten().map(Vec::len);
        ones.sum::<usize>()
            + twos.sum::<usize>()
            + relations.sum::<usize>()
            + orders.sum::<usize>()
            + ahead.sum::<usize>()
    }
}
