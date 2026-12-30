//! What [`crate::cfr::Solver::traverse_avg`] gives (for a best responder
//! [`crate::cfr::Solver::traverse_br`]), to the bit, but for several nodes and both
//! players in one walk of the tree.
//!
//! - A decision's strategy is read once. Both players' values need it.
//! - The pots that end on one board are priced eight side by side. Every pot
//!   still adds up the same reaches in the same order, in a lane of its own,
//!   so no bit depends on the lanes.
//! - What cannot count is not walked: the values of a player against a range
//!   that is empty, and those below an action that none of his hands takes.
//!
//! A street is walked down to its ends first, then its pots are priced and its
//! cards dealt, then the values go back up. The streets below a card are
//! walked the same way, the lines of a turn together where the river comes:
//! their pots end on the same board and fill the lanes.

use std::sync::Mutex;

use rayon::prelude::*;

use crate::{
    cards::permute_card,
    cfr::Solver,
    game::{Dealt, RiverBoardEval},
    tree::{Node, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, SENTINEL},
};

/// Pots priced side by side.
const LANES: usize = 8;
/// Lines that are dealt the same river card together. More of them fill
/// the lanes better but no longer fit into the memory close to a core.
const LINES: usize = 8;
/// No row, no stop.
const NONE: u32 = u32::MAX;

/// A node to value.
#[derive(Clone, Copy)]
pub(crate) struct Line<'a> {
    pub node: u32,
    /// What of each player's range gets there.
    pub reach: [&'a [f32]; 2],
    /// Whose values are asked for.
    pub want: [bool; 2],
}

/// A node on the street being walked.
#[derive(Clone, Copy)]
struct Stop {
    node: u32,
    /// Whose values are needed.
    need: [bool; 2],
    /// Rows of `plays`: what of each player gets here.
    reach: [u32; 2],
    /// Rows of `worth`: the values of each player.
    worth: [u32; 2],
    /// At a decision, the row of `plays` with the strategy of its first
    /// action and the stop which that action leads to. The other actions
    /// follow.
    sigma: u32,
    kids: u32,
}

/// A pot that ends, seen by one of the players.
#[derive(Clone, Copy)]
struct Pot {
    node: u32,
    /// The opponent's row of `plays`, the player's row of `worth`.
    reach: u32,
    worth: u32,
    /// Win, lose, split. A fold pays the first.
    pays: [f32; 3],
}

/// The working memory of one street. A row holds a number for each hand
/// of a player, filled up with zeros to whole vectors.
#[derive(Default)]
struct Room {
    stops: Vec<Stop>,
    /// Stops not looked at yet, the next one last.
    todo: Vec<u32>,
    /// Rows of reaches and strategies.
    plays: Vec<f32>,
    /// Rows of values.
    worth: Vec<f32>,
    /// Whose pots, folded or shown down.
    pots: [[Vec<Pot>; 2]; 2],
    /// The stops where a card comes, and the values below it.
    deals: Vec<Stop>,
    below: Vec<f32>,
    table: Table,
}

/// Eight pots laid out hand by hand.
#[derive(Default)]
struct Table {
    reach: Vec<[f32; LANES]>,
    value: Vec<[f32; LANES]>,
    lower: Vec<Lanes>,
}

/// Rooms nobody uses, so that the next question finds its memory warm:
/// on a river, getting it fresh takes as long as a fifth of the answer.
static ROOMS: Mutex<Vec<Room>> = Mutex::new(Vec::new());
/// At most this many rooms are kept, and none bigger than this in bytes
/// across all of its buffers (hard ceiling: 32 MiB process-wide).
const KEPT: usize = 16;
const KEPT_BYTES: usize = 2 << 20;

impl Room {
    fn bytes(&self) -> usize {
        fn cap<T>(v: &Vec<T>) -> usize {
            v.capacity() * std::mem::size_of::<T>()
        }
        let pots: usize = self.pots.iter().flatten().map(cap).sum();
        cap(&self.stops)
            + cap(&self.todo)
            + cap(&self.plays)
            + cap(&self.worth)
            + pots
            + cap(&self.deals)
            + cap(&self.below)
            + cap(&self.table.reach)
            + cap(&self.table.value)
            + cap(&self.table.lower)
    }

    fn enter() -> Room {
        let mut rooms = ROOMS.lock().unwrap_or_else(|e| e.into_inner());
        rooms.pop().unwrap_or_default()
    }

    fn leave(self) {
        if self.bytes() > KEPT_BYTES {
            return;
        }
        let mut rooms = ROOMS.lock().unwrap_or_else(|e| e.into_inner());
        if rooms.len() < KEPT {
            rooms.push(self);
        }
    }
}

/// Row `n` of `rows`.
#[inline(always)]
fn row(rows: &[f32], n: u32, wide: usize) -> &[f32] {
    &rows[n as usize * wide..][..wide]
}

#[inline(always)]
fn row_mut(rows: &mut [f32], n: u32, wide: usize) -> &mut [f32] {
    &mut rows[n as usize * wide..][..wide]
}

/// Make room for `n` rows. What they hold is left from before.
#[inline(always)]
fn make_room(rows: &mut Vec<f32>, n: u32, wide: usize) {
    if rows.len() < n as usize * wide {
        rows.resize(n as usize * wide, 0.0);
    }
}

/// A number for each of the pots, on a cache line of its own.
#[derive(Clone, Copy, PartialEq)]
#[repr(align(64))]
struct Lanes([f64; LANES]);

const ZERO: Lanes = Lanes([0.0; LANES]);

impl Lanes {
    #[inline(always)]
    fn of(x: &[f32; LANES]) -> Lanes {
        Lanes(x.map(f64::from))
    }

    #[inline(always)]
    fn add(&mut self, x: &Lanes) {
        for l in 0..LANES {
            self.0[l] += x.0[l];
        }
    }
}

/// Reach the opponent holds in each pot: in all, and with each card (as in
/// `game.rs`, whose sums these are).
struct Held {
    all: Lanes,
    with: [Lanes; 64],
}

impl Held {
    #[inline(always)]
    fn new() -> Held {
        Held {
            all: ZERO,
            with: [ZERO; 64],
        }
    }

    #[inline(always)]
    fn add(&mut self, [c1, c2]: [u8; 2], reach: &Lanes) {
        self.all.add(reach);
        self.with[(c1 & 63) as usize].add(reach);
        self.with[(c2 & 63) as usize].add(reach);
    }

    /// Reach left once a hand blocks both its cards.
    #[inline(always)]
    fn beside(&self, [c1, c2]: [u8; 2]) -> Lanes {
        let (a, b) = (
            &self.with[(c1 & 63) as usize],
            &self.with[(c2 & 63) as usize],
        );
        let mut left = ZERO;
        for l in 0..LANES {
            left.0[l] = self.all.0[l] - a.0[l] - b.0[l];
        }
        left
    }

    /// `beside`, with the very same two cards put back: they were taken
    /// off twice.
    #[inline(always)]
    fn valid(&self, cards: [u8; 2], same: u32, reach: &[[f32; LANES]]) -> Lanes {
        let mut valid = self.beside(cards);
        valid.add(&if same != SENTINEL {
            Lanes::of(&reach[same as usize])
        } else {
            ZERO
        });
        valid
    }
}

/// `game::fold_cfv` for the pots on the table.
#[inline(always)]
fn fold(cards: [&[[u8; 2]]; 2], same: &[u32], pays: &Lanes, t: &mut Table) {
    let [mine, theirs] = cards;
    let mut held = Held::new();
    // the hands come in runs that share their first card
    let (mut first, mut sum) = (0u8, ZERO);
    for (c, reach) in theirs.iter().zip(&t.reach) {
        if c[0] != first {
            held.with[(first & 63) as usize] = sum;
            first = c[0];
            sum = held.with[(first & 63) as usize];
        }
        let reach = Lanes::of(reach);
        held.all.add(&reach);
        sum.add(&reach);
        held.with[(c[1] & 63) as usize].add(&reach);
    }
    held.with[(first & 63) as usize] = sum;
    for ((&c, &same), value) in mine.iter().zip(same).zip(&mut t.value) {
        let valid = held.valid(c, same, &t.reach);
        for l in 0..LANES {
            value[l] = (pays.0[l] * valid.0[l]) as f32;
        }
    }
}

/// `game::showdown_cfv` for the pots on the table. `TIES`: whether a split
/// pays anything in any of them.
#[inline(always)]
fn showdown<const TIES: bool>(
    eval: &RiverBoardEval,
    me: usize,
    cards: [&[[u8; 2]]; 2],
    same: &[u32],
    [win, lose, tie]: &[Lanes; 3],
    t: &mut Table,
) {
    let (mine, opps) = (&eval.sorted[me][..], &eval.sorted[1 - me][..]);
    let [my_cards, their_cards] = cards;
    let reach = &t.reach[..their_cards.len()];
    let value = &mut t.value[..my_cards.len()];
    let lower = &mut t.lower[..mine.len()];

    // the reach of weaker hands, from the weakest hand up
    let mut all = Held::new();
    let mut next = 0;
    for (&(stren, i), lower) in mine.iter().zip(&mut *lower) {
        while next < opps.len() && opps[next].0 < stren {
            let j = opps[next].1 as usize;
            all.add(their_cards[j], &Lanes::of(&reach[j]));
            next += 1;
        }
        *lower = all.beside(my_cards[i as usize]);
    }
    if TIES {
        for &(_, j) in &opps[next..] {
            all.add(their_cards[j as usize], &Lanes::of(&reach[j as usize]));
        }
    }

    // the reach of stronger hands, from the strongest hand down
    let mut above = Held::new();
    let mut next = opps.len();
    for (&(stren, i), lower) in mine.iter().zip(&*lower).rev() {
        while next > 0 && opps[next - 1].0 > stren {
            next -= 1;
            let j = opps[next].1 as usize;
            above.add(their_cards[j], &Lanes::of(&reach[j]));
        }
        let i = i as usize;
        let higher = above.beside(my_cards[i]);
        let mut v = ZERO;
        for l in 0..LANES {
            v.0[l] = win.0[l] * lower.0[l] + lose.0[l] * higher.0[l];
        }
        if TIES {
            let valid = all.valid(my_cards[i], same[i], reach);
            for l in 0..LANES {
                let split = v.0[l] + tie.0[l] * (valid.0[l] - lower.0[l] - higher.0[l]);
                v.0[l] = if tie.0[l] == 0.0 { v.0[l] } else { split };
            }
        }
        for l in 0..LANES {
            value[i][l] = v.0[l] as f32;
        }
    }
}

/// Turn a block over: `out[i][l] = from[l][i]`.
#[inline(always)]
fn turn<const AVX2: bool>(from: [&[f32; 8]; 8], out: &mut [[f32; 8]; 8]) {
    #[cfg(target_arch = "x86_64")]
    if AVX2 {
        // SAFETY: `AVX2` is only set where the processor has it
        unsafe { turn_avx2(from, out) };
        return;
    }
    for (i, out) in out.iter_mut().enumerate() {
        for (l, out) in out.iter_mut().enumerate() {
            *out = from[l][i];
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[inline]
#[target_feature(enable = "avx2")]
fn turn_avx2(from: [&[f32; 8]; 8], out: &mut [[f32; 8]; 8]) {
    use std::arch::x86_64::*;

    #[inline]
    #[target_feature(enable = "avx2")]
    fn half(a: &[f32; 4], b: &[f32; 4]) -> __m256 {
        // SAFETY: both hold the four numbers that are read
        unsafe { _mm256_loadu2_m128(b.as_ptr(), a.as_ptr()) }
    }

    for (at, out) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let from = from.map(|row| &row.as_chunks::<4>().0[at]);
        let (a, b) = (half(from[0], from[4]), half(from[1], from[5]));
        let (c, d) = (half(from[2], from[6]), half(from[3], from[7]));
        let (ab, cd) = (_mm256_unpacklo_ps(a, b), _mm256_unpacklo_ps(c, d));
        let (ab2, cd2) = (_mm256_unpackhi_ps(a, b), _mm256_unpackhi_ps(c, d));
        let turned = [
            _mm256_shuffle_ps::<0b01_00_01_00>(ab, cd),
            _mm256_shuffle_ps::<0b11_10_11_10>(ab, cd),
            _mm256_shuffle_ps::<0b01_00_01_00>(ab2, cd2),
            _mm256_shuffle_ps::<0b11_10_11_10>(ab2, cd2),
        ];
        for (out, v) in out.iter_mut().zip(turned) {
            // SAFETY: `out` holds the eight numbers that are written
            unsafe { _mm256_storeu_ps(out.as_mut_ptr(), v) };
        }
    }
}

/// The hands of a player that hold each card.
struct Holders {
    hands: [[u16; 51]; 52],
    count: [u8; 52],
}

impl Holders {
    fn of(&self, card: u8) -> &[u16] {
        &self.hands[card as usize][..self.count[card as usize] as usize]
    }
}

struct Walk<'a> {
    solver: &'a Solver,
    /// The player who answers with a best response.
    best: Option<usize>,
    /// Numbers in a row.
    wide: usize,
    cards: [Vec<[u8; 2]>; 2],
    holders: [Holders; 2],
}

impl Solver {
    /// Each player's values at each of `lines`, all of them on the board
    /// `dealt`, when both play the average strategy. With `best`, that
    /// player answers with a best response instead, and only his values
    /// mean anything.
    pub(crate) fn values(
        &self,
        lines: &[Line],
        best: Option<usize>,
        dealt: Dealt,
    ) -> Vec<[Vec<f32>; 2]> {
        let hands = &self.spot.hands;
        let wide = hands[0].len().max(hands[1].len()).next_multiple_of(8);
        let walk = Walk {
            solver: self,
            best,
            wide,
            cards: [0, 1].map(|p| hands[p].iter().map(|h| [h.c1, h.c2]).collect()),
            holders: [0, 1].map(|p| {
                let mut by = Holders {
                    hands: [[0; 51]; 52],
                    count: [0; 52],
                };
                for (i, h) in hands[p].iter().enumerate() {
                    for c in [h.c1 as usize, h.c2 as usize] {
                        by.hands[c][by.count[c] as usize] = i as u16;
                        by.count[c] += 1;
                    }
                }
                by
            }),
        };
        let mut out = vec![0f32; lines.len() * 2 * wide];
        walk.street(lines, dealt, None, &mut out);
        out.chunks(2 * wide)
            .map(|line| [0, 1].map(|p| line[p * wide..][..hands[p].len()].to_vec()))
            .collect()
    }
}

impl Walk<'_> {
    /// Values of the players at each of `lines` on the board `dealt`: two
    /// rows of `out` a line. `card` has just come and its holders are out.
    fn street(&self, lines: &[Line], dealt: Dealt, card: Option<u8>, out: &mut [f32]) {
        let mut room = Room::enter();
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has AVX2
            unsafe { self.street_avx2(lines, dealt, card, &mut room, out) };
            return room.leave();
        }
        self.street_any::<false>(lines, dealt, card, &mut room, out);
        room.leave();
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn street_avx2(
        &self,
        lines: &[Line],
        dealt: Dealt,
        card: Option<u8>,
        room: &mut Room,
        out: &mut [f32],
    ) {
        self.street_any::<true>(lines, dealt, card, room, out)
    }

    #[inline(always)]
    fn street_any<const AVX2: bool>(
        &self,
        lines: &[Line],
        dealt: Dealt,
        card: Option<u8>,
        room: &mut Room,
        out: &mut [f32],
    ) {
        let spot = &*self.solver.spot;
        let wide = self.wide;
        let nh = [0, 1].map(|p| spot.hands[p].len());
        room.stops.clear();
        room.deals.clear();
        room.pots.iter_mut().flatten().for_each(Vec::clear);
        // rows given out so far
        let (mut plays, mut worth) = (0u32, 0u32);

        make_room(&mut room.plays, 2 * lines.len() as u32, wide);
        for line in lines {
            let mut arrives = [false; 2];
            for p in 0..2 {
                let reach = row_mut(&mut room.plays, plays + p as u32, wide);
                reach[..nh[p]].copy_from_slice(&line.reach[p][..nh[p]]);
                reach[nh[p]..].fill(0.0);
                for &i in card.map_or(&[][..], |c| self.holders[p].of(c)) {
                    reach[i as usize] = 0.0;
                }
                arrives[p] = reach.iter().fold(false, |any, &r| any | (r > 0.0));
            }
            let need = [0, 1].map(|p| line.want[p] && arrives[1 - p]);
            room.stops
                .push(self.stop(line.node, need, [plays, plays + 1], &mut worth));
            plays += 2;
        }

        // Down to the ends of the street, in the order of the tree: the
        // strategies lie in it, too.
        room.todo.clear();
        room.todo.extend((0..room.stops.len() as u32).rev());
        while let Some(at) = room.todo.pop() {
            let stop = room.stops[at as usize];
            if stop.need == [false; 2] {
                continue;
            }
            let node = &spot.tree.nodes[stop.node as usize];
            let shown = node.kind == KIND_TERM_SHOWDOWN;
            if shown || node.kind == KIND_TERM_FOLD {
                for p in (0..2).filter(|&p| stop.need[p]) {
                    let pays = if shown {
                        spot.showdown_payoffs(stop.node, node, p).into()
                    } else {
                        [spot.fold_payoff(stop.node, node, p), 0.0, 0.0]
                    };
                    room.pots[p][usize::from(shown)].push(Pot {
                        node: stop.node,
                        reach: stop.reach[1 - p],
                        worth: stop.worth[p],
                        pays,
                    });
                }
                continue;
            }
            if node.kind == KIND_CHANCE {
                room.deals.push(stop);
                continue;
            }

            let (actor, na) = (node.player as usize, node.num_children as u32);
            let kids = room.stops.len() as u32;
            // a best response to choose here has no use for the strategy
            let chooses = self.chooses(actor, stop.node);
            let sigma = if !chooses {
                let sigma = plays;
                plays += na;
                make_room(&mut room.plays, plays + na, wide);
                self.strategy(stop.node, node, sigma, room);
                sigma
            } else {
                NONE
            };
            (room.stops[at as usize].sigma, room.stops[at as usize].kids) = (sigma, kids);
            for a in 0..na {
                let (mut need, mut reach) = (stop.need, stop.reach);
                if !chooses {
                    let (rows, new) = room.plays.split_at_mut(plays as usize * wide);
                    let sigma = row(rows, sigma + a, wide);
                    need[actor] &= sigma.iter().fold(false, |any, &s| any | (s != 0.0));
                    if need[1 - actor] {
                        let new = &mut new[..wide];
                        let old = row(rows, stop.reach[actor], wide);
                        let mut arrives = false;
                        for i in 0..wide {
                            new[i] = old[i] * sigma[i];
                            arrives |= new[i] > 0.0;
                        }
                        need[1 - actor] = arrives;
                        reach[actor] = plays;
                        plays += 1;
                    }
                }
                let child = spot.tree.children[node.children_start as usize + a as usize];
                let kid = self.stop(child, need, reach, &mut worth);
                room.stops.push(kid);
            }
            room.todo.extend((kids..kids + na).rev());
        }

        make_room(&mut room.worth, worth, wide);
        self.price::<AVX2>(room, &dealt);
        if !room.deals.is_empty() {
            if self.best.is_none()
                && !self.solver.locks_moved()
                && spot.board.len() + dealt.len as usize == 4
            {
                if let Some(cfvs) = self.solver.river_cfvs.as_deref() {
                    let mut uncached = Vec::new();
                    for stop in room.deals.drain(..) {
                        if let Some(cached) = cfvs.get(stop.node, false) {
                            for p in (0..2).filter(|&p| stop.need[p]) {
                                let dst = row_mut(&mut room.worth, stop.worth[p], wide);
                                dst[..nh[p]].copy_from_slice(&cached[p][..nh[p]]);
                                dst[nh[p]..].fill(0.0);
                            }
                        } else {
                            uncached.push(stop);
                        }
                    }
                    room.deals = uncached;
                }
            }
            if !room.deals.is_empty() {
                self.deal(room, dealt, card.is_none());
            }
        }

        // Back up: a stop comes after the one that leads to it.
        for at in (0..room.stops.len()).rev() {
            let stop = room.stops[at];
            if stop.kids == NONE {
                continue;
            }
            let node = &spot.tree.nodes[stop.node as usize];
            let actor = node.player as usize;
            let chooses = self.chooses(actor, stop.node);
            for p in (0..2).filter(|&p| stop.need[p]) {
                let mut first = true;
                for a in 0..node.num_children as u32 {
                    let kid = room.stops[(stop.kids + a) as usize];
                    if !kid.need[p] {
                        continue; // adds nothing
                    }
                    // the rows of later stops lie further on
                    let (rows, below) = room.worth.split_at_mut(kid.worth[p] as usize * wide);
                    let sum = row_mut(rows, stop.worth[p], wide);
                    let value = &below[..wide];
                    if first {
                        sum.fill(0.0);
                    }
                    if p != actor {
                        for i in 0..wide {
                            sum[i] += value[i];
                        }
                    } else if !chooses {
                        let sigma = row(&room.plays, stop.sigma + a, wide);
                        for i in 0..wide {
                            sum[i] += sigma[i] * value[i];
                        }
                    } else if first {
                        sum.copy_from_slice(value);
                    } else {
                        for i in 0..wide {
                            sum[i] = if value[i] > sum[i] { value[i] } else { sum[i] };
                        }
                    }
                    first = false;
                }
                if first {
                    row_mut(&mut room.worth, stop.worth[p], wide).fill(0.0);
                }
            }
        }

        for (stop, out) in room
            .stops
            .iter()
            .zip(out.chunks_mut(2 * wide))
            .take(lines.len())
        {
            for (p, out) in out.chunks_mut(wide).enumerate() {
                if !stop.need[p] {
                    out.fill(0.0);
                    continue;
                }
                out.copy_from_slice(row(&room.worth, stop.worth[p], wide));
                for &i in card.map_or(&[][..], |c| self.holders[p].of(c)) {
                    out[i as usize] = 0.0;
                }
            }
        }
    }

    /// Whether the best responder is free to choose at this decision. Where
    /// his play is locked or being fitted he is not (`Solver::traverse_br`).
    #[inline(always)]
    fn chooses(&self, actor: usize, node: u32) -> bool {
        self.best == Some(actor) && !self.is_fixed(node)
    }

    #[inline(always)]
    fn is_fixed(&self, node: u32) -> bool {
        self.solver.locks.contains_key(&node)
            || self.best.is_some() && self.solver.fits.contains_key(&node)
    }

    /// A stop at `node`, or where its only action leads.
    #[inline(always)]
    fn stop(&self, mut node: u32, need: [bool; 2], reach: [u32; 2], rows: &mut u32) -> Stop {
        let tree = &self.solver.spot.tree;
        loop {
            let n = &tree.nodes[node as usize];
            if n.kind != KIND_ACTION || n.num_children != 1 || self.is_fixed(node) {
                break;
            }
            node = tree.children[n.children_start as usize];
        }
        let worth = need.map(|need| {
            let row = *rows;
            *rows += u32::from(need);
            if need {
                row
            } else {
                NONE
            }
        });
        Stop {
            node,
            need,
            reach,
            worth,
            sigma: NONE,
            kids: NONE,
        }
    }

    /// `Solver::average_strategy_into`, a row an action from `first` on.
    #[inline(always)]
    fn strategy(&self, idx: u32, node: &Node, first: u32, room: &mut Room) {
        let wide = self.wide;
        let (p, na) = (node.player as usize, node.num_children as usize);
        let nh = self.solver.spot.hands[p].len();
        let rows = &mut room.plays[first as usize * wide..][..na * wide];
        for row in rows.chunks_exact_mut(wide) {
            row[nh..].fill(0.0);
        }
        if let Some(lock) = self.solver.locks.get(&idx) {
            for (row, lock) in rows.chunks_exact_mut(wide).zip(lock.chunks_exact(nh)) {
                row[..nh].copy_from_slice(lock);
            }
            return;
        }
        let kept = self.solver.arenas(p, false).1;
        self.solver.strategy_from(kept, node, rows);
    }

    /// Price the pots that ended on this street.
    #[inline(always)]
    fn price<const AVX2: bool>(&self, room: &mut Room, dealt: &Dealt) {
        let spot = &*self.solver.spot;
        let wide = self.wide;
        let Room {
            plays,
            worth,
            pots,
            table: t,
            ..
        } = room;
        t.reach.resize(wide, [0.0; LANES]);
        t.value.resize(wide, [0.0; LANES]);
        t.lower.resize(wide, ZERO);
        for (p, pots) in pots.iter().enumerate() {
            let nh = [p, 1 - p].map(|p| spot.hands[p].len());
            let cards = [&self.cards[p][..], &self.cards[1 - p][..]];
            let same = &spot.same_combo[p][..];
            for (shown, pots) in pots.iter().enumerate() {
                let shown = shown == 1;
                for pots in pots.chunks(LANES) {
                    // One pot gains nothing from lanes. The seven-deuce
                    // prize depends on the hands: pot by pot as well.
                    if pots.len() == 1 || spot.prize.is_some() {
                        for pot in pots {
                            let node = &spot.tree.nodes[pot.node as usize];
                            let reach = &row(plays, pot.reach, wide)[..nh[1]];
                            let value = row_mut(worth, pot.worth, wide);
                            value.fill(0.0);
                            let value = &mut value[..nh[0]];
                            if shown {
                                spot.showdown_values(pot.node, node, dealt, p, reach, value);
                            } else {
                                spot.fold_values(pot.node, node, p, reach, value);
                            }
                        }
                        continue;
                    }

                    // lanes left over take the last pot once more
                    let pot = |l: usize| &pots[l.min(pots.len() - 1)];
                    let rows: [&[[f32; 8]]; LANES] =
                        std::array::from_fn(|l| row(plays, pot(l).reach, wide).as_chunks().0);
                    let hands = t.reach.as_chunks_mut::<8>().0;
                    for (b, hands) in hands.iter_mut().enumerate() {
                        turn::<AVX2>(rows.map(|row| &row[b]), hands);
                    }
                    let pays: [Lanes; 3] = std::array::from_fn(|k| {
                        Lanes(std::array::from_fn(|l| pot(l).pays[k] as f64))
                    });
                    if shown {
                        // a hand that holds a board card earns nothing
                        t.value.fill([0.0; LANES]);
                        let eval = spot.river.get(dealt);
                        if pays[2] == ZERO {
                            showdown::<false>(eval, p, cards, same, &pays, t);
                        } else {
                            showdown::<true>(eval, p, cards, same, &pays, t);
                        }
                    } else {
                        // Clear padding lanes past `nh[0]` so reused rooms
                        // never carry stale values into `worth` padding.
                        t.value[nh[0]..].fill([0.0; LANES]);
                        fold(cards, same, &pays[0], t);
                    }
                    let mut turned = [[0f32; 8]; 8];
                    for (b, hands) in t.value.as_chunks::<8>().0.iter().enumerate() {
                        turn::<AVX2>(hands.each_ref(), &mut turned);
                        for (pot, value) in pots.iter().zip(&turned) {
                            row_mut(worth, pot.worth, wide)[b * 8..][..8].copy_from_slice(value);
                        }
                    }
                }
            }
        }
    }

    /// Deal the next card to all the stops that wait for one, as
    /// `Solver::chance_node` does to one of them.
    #[inline(always)]
    fn deal(&self, room: &mut Room, dealt: Dealt, first: bool) {
        let spot = &*self.solver.spot;
        let wide = self.wide;
        let Room {
            deals,
            plays,
            worth,
            below,
            ..
        } = room;
        let node = |stop: &Stop| &spot.tree.nodes[stop.node as usize];
        let child = |stop: &Stop, card: u8| {
            spot.tree.children[node(stop).children_start as usize + card as usize]
        };

        // Of the cards that a suit symmetry carries into each other only
        // the lowest is dealt. The others take its values, hands renamed.
        let maps = if self.solver.use_isomorphism && spot.suit_perms.len() > 1 {
            spot.perms_fixing(&dealt)
        } else {
            Vec::new()
        };
        let mut cards: Vec<(u8, u8, usize)> = Vec::with_capacity(52);
        for c in (0..52u8).filter(|&c| child(&deals[0], c) != SENTINEL && !dealt.contains(c)) {
            let (mut rep, mut map) = (c, 0);
            for &k in &maps {
                let twin = permute_card(c, &spot.suit_perms[k]);
                if twin < rep {
                    (rep, map) = (twin, k);
                }
            }
            cards.push((c, rep, map));
        }
        let reps: Vec<u8> = cards.iter().filter(|c| c.0 == c.1).map(|c| c.0).collect();

        // The first cards of a walk are dealt side by side, unless all
        // that follows is a showdown. Lines only go together where that
        // fills the lanes; elsewhere they are better shared out.
        let side_by_side = first
            && deals.iter().any(|stop| {
                let next = &spot.tree.nodes[child(stop, reps[0]) as usize];
                matches!(next.kind, KIND_ACTION | KIND_CHANCE)
            });
        let river = spot.board.len() + dealt.len as usize == 4;
        let lines = if river { LINES.min(deals.len()) } else { 1 };
        let size = lines * 2 * wide;
        let at_once = if side_by_side {
            deals.len().min(32)
        } else {
            lines
        };
        for deals in deals.chunks(at_once) {
            // Side by side, every card keeps a place for its values. One
            // after another, only cards with twins have to.
            let groups = deals.len().div_ceil(lines);
            let keep = side_by_side || maps.len() > 1;
            let places = if keep { groups * reps.len() } else { 1 };
            make_room(below, 1, places * size);
            let run = |place: usize, card: u8, out: &mut [f32]| {
                let group = &deals[place / reps.len() * lines..];
                let mut next = [Line {
                    node: NONE,
                    reach: [&[]; 2],
                    want: [false; 2],
                }; LINES];
                let n = lines.min(group.len());
                for (next, stop) in next.iter_mut().zip(&group[..n]) {
                    *next = Line {
                        node: child(stop, card),
                        reach: stop.reach.map(|r| row(plays, r, wide)),
                        want: stop.need,
                    };
                }
                self.street(&next[..n], dealt.push(card), Some(card), out);
            };
            if side_by_side {
                below[..places * size]
                    .par_chunks_mut(size)
                    .enumerate()
                    .for_each(|(place, out)| run(place, reps[place % reps.len()], out));
            }
            for (n, &(card, rep, map)) in cards.iter().enumerate() {
                let place = if keep {
                    reps.binary_search(&rep).expect("a lowest card is dealt")
                } else {
                    0
                };
                if !side_by_side && card == rep {
                    run(place, card, &mut below[place * size..][..size]);
                }
                for (l, stop) in deals.iter().enumerate() {
                    let from = &below[(l / lines * reps.len() + place) * size..];
                    let from = &from[l % lines * 2 * wide..][..2 * wide];
                    for p in (0..2).filter(|&p| stop.need[p]) {
                        let value = &from[p * wide..][..wide];
                        let sum = row_mut(worth, stop.worth[p], wide);
                        if n == 0 {
                            sum.fill(0.0);
                        }
                        if card == rep {
                            for i in 0..wide {
                                sum[i] += value[i];
                            }
                        } else {
                            for (sum, &j) in sum.iter_mut().zip(&spot.hand_perm[p][map]) {
                                *sum += value[j as usize];
                            }
                        }
                    }
                }
            }
            for stop in deals {
                let inv = 1.0 / (46 - node(stop).street as i32) as f32;
                for p in (0..2).filter(|&p| stop.need[p]) {
                    for x in row_mut(worth, stop.worth[p], wide) {
                        *x *= inv;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::{Spot, SpotConfig},
        icm::postflop::PostflopIcm,
        query::{LockMode, PathStep},
        seven_deuce::SevenDeucePrize,
        store::Storage,
        tree::{parse_sizes, StreetSizing, TreeConfig},
    };
    use std::sync::Arc;

    fn steps(path: &str) -> Vec<PathStep> {
        (path.split_whitespace())
            .map(|s| match s.parse() {
                Ok(index) => PathStep::Action { index },
                Err(_) => PathStep::Card { card: s.into() },
            })
            .collect()
    }

    /// `Solver::values` gives what the walks of `best_response.rs` give for
    /// one node and one player at a time, to the bit: whatever the pots pay,
    /// with locks, a fit, ranges that never get there and suits that are alike.
    #[test]
    fn values_are_those_of_the_single_walks() {
        type Change = fn(&mut TreeConfig);
        let icm: Change = |t| {
            t.icm = Some(PostflopIcm {
                payouts: vec![50.0, 30.0, 20.0],
                behind: Some(vec![16.0, 23.0]),
                others: vec![12.0, 25.0],
                field_groups: vec![],
                bounties: None,
            })
        };
        let side: Change = |t| t.side_gains = Some(vec![vec![4.0, -1.0], vec![-2.0, 0.5]]);
        let prize: Change = |t| {
            t.seven_deuce = Some(SevenDeucePrize {
                gain: 5.0,
                pay: 2.0,
                suited: true,
            })
        };
        let rake_and_rows: Change = |t| {
            (t.rake_pct, t.rake_cap) = (0.05, 1.5);
            t.single_action_rows = Some(true);
            t.oop[1].bet = Vec::new();
        };
        let spots: [(&str, Storage, Change); 5] = [
            ("Ks8h4d", Storage::Compressed, rake_and_rows),
            ("Kh9h5h", Storage::F32, icm),
            ("Ks8h4d2c", Storage::F32, prize),
            ("KsTs7s2s", Storage::Compressed, side),
            ("Ks8h4d2c7s", Storage::F32, icm),
        ];
        for (board, storage, change) in spots {
            let menu = || StreetSizing {
                bet: parse_sizes("50,a").unwrap(),
                raise: parse_sizes("60").unwrap(),
                ..Default::default()
            };
            let mut tree = TreeConfig {
                starting_pot: 10.0,
                effective_stack: 16.0,
                oop: [menu(), menu(), menu()],
                ip: [menu(), menu(), menu()],
                ..Default::default()
            };
            change(&mut tree);
            let spot = Spot::new(SpotConfig {
                board: board.into(),
                range_oop: "KK,AKs,KQ:0.4,88,A8s,72s".into(),
                range_ip: "AA,KQs,KJ:0.5,77,44:0.7,72o:0.3".into(),
                tree,
            });
            let mut s = Solver::with_storage(Arc::new(spot.unwrap()), storage);
            for _ in 0..3 {
                s.iterate();
            }
            // up to the river, whose card is on none of the boards
            let root = s.spot.board.len();
            let river = ["0 0 Jd 0 0 3s", "0 0 3s", ""][root - 3];
            // the first player always checks the river, a check is always bet,
            // and a bet of half the pot is on its way to a frequency
            let at = |more: &str| steps(&format!("{river} {more}"));
            let range = |freqs: &[f32]| LockMode::Range {
                freqs: freqs.to_vec(),
            };
            (s.lock_node(&at(""), range(&[1.0, 0.0, 0.0]), String::new())).unwrap();
            (s.lock_node(&at("0"), range(&[0.0, 0.3, 0.7]), String::new())).unwrap();
            s.lock_node(&at("0 1"), LockMode::Freeze, String::new())
                .unwrap();
            (s.add_fit(&at("1"), &[0.5, 0.3, 0.2], String::new())).unwrap();
            s.ensure_symmetric();

            let mut checked = 0;
            let mut seen = Vec::new();
            for path in ["", "0", "1", "1 1", "0 0", "0 0 3s", "0 0 Jd", river] {
                for more in ["", "0", "1", "1 0", "0 2 1"] {
                    let Ok(walk) = s.walk_path(&steps(&format!("{path} {more}"))) else {
                        continue;
                    };
                    if seen.contains(&walk.node_idx) {
                        continue;
                    }
                    seen.push(walk.node_idx);
                    let node = &s.spot.tree.nodes[walk.node_idx as usize];
                    let kids = &s.spot.tree.children[node.children_start as usize..];
                    let kids = match node.kind {
                        KIND_ACTION => &kids[..node.num_children as usize],
                        _ => &[],
                    };
                    let none = vec![0f32; walk.reach[1].len()];
                    let [oop, ip] = [&walk.reach[0][..], &walk.reach[1]];
                    let line = |node, ip, want| Line {
                        node,
                        reach: [oop, ip],
                        want,
                    };
                    let mut lines = vec![
                        line(walk.node_idx, ip, [true; 2]),
                        line(walk.node_idx, &none, [true; 2]),
                        line(walk.node_idx, ip, [false, true]),
                        line(walk.node_idx, ip, [true, false]),
                    ];
                    lines.extend(kids.iter().map(|&kid| line(kid, ip, [true; 2])));
                    for best in [None, Some(0), Some(1)] {
                        let got = s.values(&lines, best, walk.dealt);
                        for (line, got) in lines.iter().zip(&got) {
                            for p in (0..2).filter(|&p| line.want[p] && best.is_none_or(|b| b == p))
                            {
                                let (node, reach) = (line.node, line.reach[1 - p]);
                                let want = match best {
                                    Some(_) => s.traverse_br(node, p, reach, walk.dealt),
                                    None => s.traverse_avg(node, p, reach, walk.dealt),
                                };
                                assert!(want.iter().all(|x| x.is_finite()));
                                let same = |(a, b): (&f32, &f32)| a.to_bits() == b.to_bits();
                                assert!(
                                    got[p].len() == want.len()
                                        && got[p].iter().zip(&want).all(same),
                                    "{board} {path} {more} {best:?} {p}"
                                );
                                checked += 1;
                            }
                        }
                    }
                }
            }
            assert!(checked > 100, "{board}: only {checked} checked");
        }
    }
}
