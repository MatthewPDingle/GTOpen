//! ICM payoffs on the GPU. Before each traverser's terminal pass,
//! `pf_icm_prepare` (icm.cu) rewrites that traverser's pot amounts and
//! investments so the chip-EV terminal kernels return ICM values; see
//! `IcmTables` in preflop/icm.rs for the model and the CPU reference. It
//! weighs the prizes by the other seats' ranges against each other, which
//! `pf_icm_project` has worked out by then, every pair of ranges once
//! ([`PairPlan`]). When two-player all-ins have a non-zero split-pot
//! correction (non-linear ICM payouts, bounties, or a side game),
//! `pf_icm_split` then adds what split all-ins are worth.
use std::{cmp::Reverse, collections::HashMap, ops::Range};

use super::*;
use crate::preflop::icm::IcmFlat;

/// Ranges that a block works on side by side (`ICM_RANGES` in icm.cu).
pub(super) const RANGES: usize = 8;
/// Pairs of one first range that a block takes at most. Most have one or two;
/// a few have hundreds, and one block with all of them would keep the rest waiting.
const PAIRS: usize = 8;
/// Row length of the 169 x 169 tables on the card (`ICM_ROW`).
pub(super) const ROW: usize = 192;
/// No range, or no pair (`ICM_NONE`).
const NONE: u32 = u32::MAX;
/// Room of a thread of `pf_icm_prepare` for seats' products and the sums of them
/// (`ICM_KEPT`).
const KEPT: usize = 28;
const _: () = assert!(KEPT <= 32, "a step has five bits for a place in it");

/// The kernels. With `project` the inner sums of the players' odds against
/// each other are kept between updates ([`Lists::slots`]).
pub(super) fn kernels(project: bool) -> &'static str {
    if project {
        concat!("#define PF_ICM_PROJECT\n", include_str!("icm.cu"))
    } else {
        include_str!("icm.cu")
    }
}

/// The terminals the kernels take at a time: all of them, or in large-game
/// mode those of one part of the tree. Later parts write over the ranges of
/// earlier ones, so each has its own pairs and work lists.
struct Part {
    count: u32,
    /// Where its terminals start in `d_order`, `count` for each traverser.
    order: usize,
    /// Its work lists: every pair, then those that change with a seat.
    pairs: Vec<Range<usize>>,
    seconds: Range<usize>,
    /// Its split all-ins, for each traverser.
    splits: Vec<Range<usize>>,
}

/// How the kernels go through the terminals.
pub(super) enum Cut {
    /// All at once. With `spare` bytes to spare the inner sums of the odds are kept.
    Whole { spare: usize },
    /// A part of the tree at a time, by its terminals.
    Parts(Vec<Range<usize>>),
}

pub(super) struct IcmGpu {
    f_project: CudaFunction,
    f_prepare: CudaFunction,
    f_split: CudaFunction,
    parts: Vec<Part>,
    /// The terminals, for each part and in it for each traverser.
    d_order: CudaSlice<u32>,
    d_program: CudaSlice<u32>,
    /// What the terminals have in common to be done ([`Steps`]).
    d_step_start: CudaSlice<u32>,
    d_steps: CudaSlice<u32>,
    d_nodes: CudaSlice<u32>,
    d_kinds: CudaSlice<i32>,
    d_sp_base: CudaSlice<u32>,
    /// Prizes of every way a terminal's pots can fall, then those of its all-in.
    d_way_start: CudaSlice<u32>,
    d_values: CudaSlice<f32>,
    d_weight: CudaSlice<f32>,
    d_pot: CudaSlice<f32>,
    /// The pot before rake over the pot after it.
    d_gross: CudaSlice<f32>,
    d_commit: CudaSlice<f32>,
    d_wins: CudaSlice<f32>,
    /// The pairs of ranges ([`PairPlan`]) and what they came to.
    #[cfg(test)]
    pair_count: usize,
    d_pair_start: CudaSlice<u32>,
    d_pairs: CudaSlice<u32>,
    d_tie: CudaSlice<u32>,
    d_seconds: CudaSlice<u32>,
    d_odds: CudaSlice<f32>,
    /// The work lists ([`Lists`]).
    d_keys: CudaSlice<u32>,
    d_from: CudaSlice<u32>,
    d_list: CudaSlice<u32>,
    /// With memory to spare: `Lists::slots`, and the inner sums of every first range.
    kept: Option<(CudaSlice<u32>, CudaSlice<f32>)>,
    /// All-ins between two players with a non-zero split-pot correction
    /// (none in affine ICM without bounties).
    pub(super) split_count: u32,
    /// Those each seat is in with something to gain or lose by a split.
    d_split_terms: CudaSlice<u32>,
    d_split: CudaSlice<f32>,
    /// With blockers, project both the weighted chances and the legal deals.
    blockers: bool,
    d_bal: CudaSlice<f32>,
    d_deals: CudaSlice<f32>,
    d_tied: CudaSlice<f32>,
}

/// Which ranges the terminals weigh against each other, every pair once.
///
/// What a pair comes to depends on the two reach blocks alone, so one number
/// serves all the terminals and traversers that ask for it. The range of the
/// lower seat goes first: that settles the order of the additions.
struct PairPlan {
    /// Where terminal t's pairs start in `pairs`: those of its live seats in
    /// the order (first, second), (first, third) ... (second, third) ...
    start: Vec<u32>,
    pairs: Vec<u32>,
    /// The pair whose chance of a split terminal t's folded seats ask for.
    tie: Vec<u32>,
    /// The reach block of each pair's second range, and the seat it is of.
    seconds: Vec<u32>,
    second_seats: Vec<usize>,
    /// The first ranges: the key (its reach block * 2, + 1 for the chance of a
    /// split), the seat it is of and its pairs. Those for a split come last.
    firsts: Vec<(u32, usize, Range<usize>)>,
    seats: usize,
}

impl PairPlan {
    /// The plan of the terminals `range`, whose places in `start` and `tie`
    /// count from its first one.
    fn new(s: &PreflopSolver, flat: &IcmFlat, sources: &[u32], range: Range<usize>) -> Self {
        // The question (split?, first range, second range), who holds the two
        // and where the number of the pair goes.
        let mut asked: Vec<(u64, [usize; 2], usize)> = Vec::new();
        let question = |split: bool, first: u32, second: u32| {
            (split as u64) << 63 | (first as u64) << 32 | second as u64
        };
        let mut start = Vec::with_capacity(range.len());
        let mut pairs = Vec::new();
        let mut tie = vec![NONE; range.len()];
        for (local, t) in range.enumerate() {
            let node = flat.nodes[t];
            start.push(pairs.len() as u32);
            let live = s.nodes[node as usize].live;
            let of = |seat: usize| sources[node as usize * s.n + seat];
            let seats: Vec<usize> = (0..s.n).filter(|q| live & (1 << q) != 0).collect();
            if flat.needs_odds[t] != 0 {
                for (i, &a) in seats.iter().enumerate() {
                    for &b in &seats[i + 1..] {
                        // a third seat has to want to know
                        if flat.needs_odds[t] & !(1 << a | 1 << b) != 0 {
                            asked.push((question(false, of(a), of(b)), [a, b], pairs.len()));
                        }
                        pairs.push(NONE);
                    }
                }
            }
            if let (&[a, b], false) = (&seats[..], flat.split.is_empty()) {
                if (0..s.n).any(|p| live & (1 << p) == 0 && flat.split[t * s.n + p] != 0.) {
                    asked.push((question(true, of(a), of(b)), [a, b], local));
                }
            }
        }
        asked.sort_unstable();
        // Every first range with its pairs, those for the chance of a split last.
        let mut firsts: Vec<(u32, usize, Range<usize>)> = Vec::new();
        let (mut seconds, mut second_seats) = (Vec::new(), Vec::new());
        let mut last = None;
        for (question, [a, b], place) in asked {
            let split = question >> 63 != 0;
            if last != Some(question) {
                last = Some(question);
                let key = ((question >> 32) as u32) << 1 | split as u32;
                if firsts.last().is_none_or(|f| f.0 != key) {
                    firsts.push((key, a, seconds.len()..seconds.len()));
                }
                seconds.push(question as u32);
                second_seats.push(b);
                firsts.last_mut().unwrap().2.end = seconds.len();
            }
            let numbers = if split { &mut tie } else { &mut pairs };
            numbers[place] = seconds.len() as u32 - 1;
        }
        Self {
            start,
            pairs,
            tie,
            seconds,
            second_seats,
            firsts,
            seats: s.n,
        }
    }
}

/// What `pf_icm_project` has to work out, one list after another. [`Lists::add`]
/// gives the lists of a part: the first has all its pairs, list q + 1 those that
/// change with seat q's ranges.
///
/// Entry e is a first range `keys[e]` and the pairs `list[from[e]..from[e + 1]]`
/// of it. `RANGES` entries in a row go to a block, which reads one table for all
/// of them; `NONE` fills up.
#[derive(Default)]
struct Lists {
    keys: Vec<u32>,
    from: Vec<u32>,
    list: Vec<u32>,
    /// Where the inner sums of the first range are kept. A pair whose second
    /// range alone has changed reads them (all of a block's entries, or none of
    /// them); the first entry of a range that has changed itself writes them.
    slots: Vec<u32>,
}

impl Lists {
    const READ: u32 = 1 << 31;
    const WRITE: u32 = 1 << 30;

    /// The lists of `plan`. Without `by_seat` only the first, for a part whose
    /// ranges are worked out anew each time.
    fn add(&mut self, plan: &PairPlan, keep: bool, by_seat: bool) -> Vec<Range<usize>> {
        let seats = if by_seat { plan.seats } else { 0 };
        let mut spans = Vec::with_capacity(seats + 1);
        for moved in std::iter::once(None).chain((0..seats).map(Some)) {
            let begin = self.keys.len();
            let mut last = None;
            for read in [false, true] {
                for (slot, (key, seat, its)) in plan.firsts.iter().enumerate() {
                    let changed = |of: usize| moved.is_none_or(|q| q == of);
                    if read != (keep && !changed(*seat)) {
                        continue;
                    }
                    let its = its.clone().map(|i| i as u32);
                    let mine: Vec<u32> = its
                        .filter(|&i| changed(*seat) || changed(plan.second_seats[i as usize]))
                        .collect();
                    // what the entries of a block have in common: the table, or none
                    let kind = Some((read, !read && key & 1 != 0));
                    if !mine.is_empty() && kind != last {
                        self.fill_up(begin);
                        last = kind;
                    }
                    for (i, some) in mine.chunks(PAIRS).enumerate() {
                        let first = if i == 0 { Self::WRITE } else { 0 };
                        let how = if read { Self::READ } else { first };
                        self.push(*key, slot as u32 | how, some);
                    }
                }
            }
            spans.push(begin..self.keys.len());
        }
        spans
    }

    /// The end of the last entry, once all the parts are in.
    fn finish(&mut self) {
        self.from.push(self.list.len() as u32);
    }

    fn push(&mut self, key: u32, slot: u32, pairs: &[u32]) {
        self.keys.push(key);
        self.slots.push(slot);
        self.from.push(self.list.len() as u32);
        self.list.extend(pairs);
    }

    /// The next entry of the list that starts at `begin` starts a block.
    fn fill_up(&mut self, begin: usize) {
        while !(self.keys.len() - begin).is_multiple_of(RANGES) {
            self.push(NONE, 0, &[]);
        }
    }
}

/// What `pf_icm_prepare` does at the terminals, step by step (`STEP_` in icm.cu).
///
/// Who can win which pot is the same at thousands of terminals, so the ways a
/// hand can end are gone through once here and not by every thread. The order
/// of the additions and multiplications is that of `icm_v` in preflop/icm.rs.
#[derive(Default)]
struct Steps {
    start: Vec<u32>,
    all: Vec<u32>,
}

/// Seats go by their place among the live ones. The pots by who is in them, and
/// the winners of every way they can fall (four bits a pot).
type Pots = (Vec<u32>, Vec<u32>);

impl Steps {
    const SECOND: u32 = 1 << 6;
    const SEAT: u32 = 1 << 7;
    const POT: u32 = 2 << 7;
    const WON: u32 = 3 << 7;
    const SURE: u32 = 4 << 7;
    const LAST: u32 = 1 << 6;
    const WAY: u32 = 1 << 21;
    const VALUE: u32 = 1 << 22;
    /// Of a program: it looks at pairs.
    const WEIGHED: u32 = 1 << 31;

    /// The program for a traverser that is `me` among the live seats (0: it has
    /// folded), as its number. `sides`: every pot it is in is worth something of
    /// its own. Without `weigh` all ways that fit are worth the same to it.
    fn add(
        &mut self,
        parts: &[Pots; 2],
        me: u32,
        live_seats: u32,
        sides: bool,
        weigh: bool,
    ) -> u32 {
        if self.start.is_empty() {
            self.start.push(0);
        }
        let begin = self.all.len();
        // Pots whose products are at hand: who can win it, and where they are
        // kept, their sum after the last one.
        let mut at_hand: Vec<(u32, usize)> = Vec::new();
        let mut free = 0;
        let mut way = 0;
        for (masks, ways) in parts {
            let j = masks.iter().take_while(|&mask| mask & me != 0).count();
            let first_wins = match j {
                _ if masks.is_empty() => vec![],
                _ if sides => (0..=j).collect(),
                0 => vec![0],
                _ => vec![0, j],
            };
            for t in first_wins {
                // When it wins nothing: which of its side pots go to a new winner.
                let later = sides && weigh && t == j;
                let mut last = Vec::new();
                let mut fits = false;
                for (w, &won) in ways.iter().enumerate() {
                    let Some(mut fallen) = fallen(masks, won, me, t, j) else {
                        continue;
                    };
                    if !weigh {
                        fallen.clear();
                    }
                    let same = fallen.iter().zip(&last).take_while(|(a, b)| a == b);
                    for (depth, &(k, who, winner)) in fallen.iter().enumerate().skip(same.count()) {
                        let ready = at_hand.iter().find(|hand| hand.0 == who).copied();
                        let (_, kept) = ready.unwrap_or_else(|| {
                            let room = |who: u32| who.count_ones() as usize + 1;
                            if free + room(who) > KEPT {
                                free = 0;
                            }
                            let end = free + room(who);
                            at_hand.retain(|&(other, at)| at + room(other) <= free || at >= end);
                            at_hand.push((who, free));
                            self.products(who, free, live_seats);
                            (who, std::mem::replace(&mut free, end))
                        });
                        let sum = kept as u32 + who.count_ones();
                        let kept = kept as u32 + places(who, winner).trailing_zeros();
                        let pot = if later && k < j { k as u32 } else { 0 };
                        self.all
                            .push(Self::WON | kept | sum << 10 | pot << 15 | (depth as u32) << 18);
                    }
                    if fallen.is_empty() {
                        self.all.push(Self::SURE);
                    }
                    // (with one other seat in it, nothing was weighed for the last one)
                    let alone = later && j > 1 && (masks[j - 1] & !me).count_ones() == 1;
                    let falls = alone && masks[j - 1] & (1 << (won >> (4 * (j - 2)) & 15)) == 0;
                    *self.all.last_mut().unwrap() |=
                        Self::WAY | (way + w as u32) << 23 | if falls { Self::LAST } else { 0 };
                    last = fallen;
                    fits = true;
                    if !weigh {
                        break;
                    }
                }
                if !fits {
                    self.all.push(Self::SURE);
                }
                *self.all.last_mut().unwrap() |= Self::VALUE;
            }
            way += ways.len() as u32;
        }
        self.start.push(self.all.len() as u32);
        let looks = self.all[begin..].iter().any(|step| step >> 7 & 7 < 3);
        (self.start.len() as u32 - 2) | if looks { Self::WEIGHED } else { 0 }
    }

    /// Every seat of `who` against the others, one after another, and the sum.
    fn products(&mut self, who: u32, kept: usize, live: u32) {
        let seats: Vec<u32> = (0..live).filter(|seat| who & (1 << seat) != 0).collect();
        for (i, &a) in seats.iter().enumerate() {
            for &b in seats.iter().filter(|&&b| b != a) {
                let (lo, hi) = (a.min(b), a.max(b));
                let pair = lo * (2 * live - lo - 1) / 2 + hi - lo - 1;
                self.all.push(pair | if a > b { Self::SECOND } else { 0 });
            }
            let last = i + 1 == seats.len();
            let kind = if last { Self::POT } else { Self::SEAT };
            *self.all.last_mut().unwrap() |= kind | ((kept + i) as u32) << 10;
        }
    }
}

/// Each pot that more than one seat could have won, who could, and who did, when
/// the pots fall to `won` and the traverser first wins pot `t` of the `j` it is in
/// (t = j: none of them). `None` when that does not go together (`icm_v`).
fn fallen(masks: &[u32], won: u32, me: u32, t: usize, j: usize) -> Option<Vec<(usize, u32, u32)>> {
    let mut out = Vec::new();
    let mut before = 0;
    for (k, &mask) in masks.iter().enumerate() {
        let winner = 1 << (won >> (4 * k) & 15);
        if mask & before != 0 {
            if winner != before {
                return None;
            }
            continue;
        }
        before = winner;
        if mask & me != 0 && k == t {
            if winner != me {
                return None;
            }
            continue;
        }
        let who = match mask & me {
            0 => mask,
            _ if t == j => mask & !me,
            _ if k < t => mask & !masks[t] & !me,
            _ => 0, // the traverser already won a larger pot it is in
        };
        if who & winner == 0 {
            return None;
        }
        if who.count_ones() > 1 {
            out.push((k, who, winner));
        }
    }
    Some(out)
}

/// The seats of `mask` by their place among the `live` ones.
fn places(live: u32, mask: u32) -> u32 {
    (0..32)
        .filter(|&seat| live & mask & (1 << seat) != 0)
        .fold(0, |out, seat| {
            out | 1 << (live & ((1 << seat) - 1)).count_ones()
        })
}

/// Which steps every traverser takes at every terminal.
///
/// That hangs on who is in which pot and on the traverser's own place there. A
/// warp's threads wait for each other wherever they take different steps, so
/// the longest programs go first and equal ones together.
struct Work {
    /// The terminals of each range, all of them for each traverser, and the
    /// program of each.
    order: Vec<u32>,
    program: Vec<u32>,
    steps: Steps,
}

impl Work {
    fn new(s: &PreflopSolver, flat: &IcmFlat, ranges: &[Range<usize>]) -> Result<Self, String> {
        let mut steps = Steps::default();
        let mut shapes = HashMap::new();
        let mut programs = HashMap::new();
        let (mut order, mut program) = (Vec::new(), Vec::new());
        for range in ranges {
            let mut work: Vec<Vec<(Reverse<u32>, u32, u32)>> = vec![Vec::new(); s.n];
            for t in range.clone() {
                let node = flat.nodes[t];
                let live = s.nodes[node as usize].live;
                let pots = |start: &[u32], masks: &[u32], ways: &[u32], winners: &[u32]| -> Pots {
                    let masks = &masks[start[t] as usize..start[t + 1] as usize];
                    let ways = &winners[ways[t] as usize..ways[t + 1] as usize];
                    let place = |won: u32, k: usize| {
                        let winner = 1 << (won >> (4 * k) & 15);
                        places(live, winner).trailing_zeros() << (4 * k)
                    };
                    let ways = ways
                        .iter()
                        .map(|&won| (0..masks.len()).fold(0, |out, k| out | place(won, k)));
                    (
                        masks.iter().map(|&m| places(live, m)).collect(),
                        ways.collect(),
                    )
                };
                let parts = [
                    pots(&flat.pot_start, &flat.masks, &flat.out_start, &flat.winners),
                    pots(
                        &flat.a_pot_start,
                        &flat.a_masks,
                        &flat.a_out_start,
                        &flat.a_winners,
                    ),
                ];
                if parts[0].1.len() + parts[1].1.len() > 512 {
                    return Err("an ICM terminal can end in more than 512 ways".into());
                }
                let next = shapes.len();
                let shape = *shapes.entry((flat.kinds[t], parts.clone())).or_insert(next);
                for (p, work) in work.iter_mut().enumerate() {
                    let me = places(live, live & (1 << p));
                    let sides = flat.kinds[t] == 2 && me != 0;
                    let weigh =
                        flat.needs_odds[t] & (1 << p) != 0 && (live & !(1 << p)).count_ones() >= 2;
                    let program = *programs
                        .entry((shape, me, weigh))
                        .or_insert_with(|| steps.add(&parts, me, live.count_ones(), sides, weigh));
                    let number = (program & !Steps::WEIGHED) as usize;
                    let length = steps.start[number + 1] - steps.start[number];
                    work.push((Reverse(length), program, t as u32));
                }
            }
            for work in &mut work {
                work.sort_unstable();
                order.extend(work.iter().map(|w| w.2));
                program.extend(work.iter().map(|w| w.1));
            }
        }
        Ok(Self {
            order,
            program,
            steps,
        })
    }
}

/// A 169 x 169 table in the kernels' rows: `at(row, column)`, summed over rows.
fn padded(at: impl Fn(usize, usize) -> f32) -> Vec<f32> {
    let mut table = vec![0f32; NUM_CLASSES * ROW];
    for (r, row) in table.as_chunks_mut::<ROW>().0.iter_mut().enumerate() {
        for (c, x) in row[..NUM_CLASSES].iter_mut().enumerate() {
            *x = at(r, c);
        }
    }
    table
}

/// Pack every terminal's main-pot and stack-off outcome prizes into one flat array.
fn pack_values(s: &PreflopSolver, flat: &IcmFlat) -> (Vec<u32>, Vec<f32>) {
    let count = flat.nodes.len();
    let (mut way_start, mut values) = (Vec::with_capacity(count), Vec::new());
    for t in 0..count {
        way_start.push((values.len() / s.n) as u32);
        for (starts, all) in [
            (&flat.out_start, &flat.values),
            (&flat.a_out_start, &flat.a_values),
        ] {
            values.extend_from_slice(&all[starts[t] as usize * s.n..starts[t + 1] as usize * s.n]);
        }
    }
    (way_start, values)
}

impl IcmGpu {
    /// Device bytes the tables need at most, for the VRAM estimate. The kept
    /// sums are not in it: they only take what is left ([`IcmGpu::room`]).
    pub(super) fn bytes(s: &PreflopSolver) -> usize {
        let Some(t) = s.icm.as_ref() else { return 0 };
        let terms = t.terminal_count();
        // Steps are for a line-up and not for a terminal, so big games have hardly
        // more: 1.8 MB at a final table of nine with nine different stacks.
        let steps = 4 << 20;
        let ways = t.outcomes() * 4 * s.n;
        // A pair is a number where it is asked for, its second range and its
        // odds, and has a place in three work lists, there with a first range
        // and a start of its own at worst; the lists have up to two gaps each.
        let pairs = t.pairs_asked() * (3 + 3 * (1 + 2)) * 4 + (s.n + 1) * 2 * RANGES * 2 * 4;
        let table = NUM_CLASSES * ROW * 4;
        let splits = if t.has_splits() {
            terms * 4 * (s.n + 2) + 2 * table
        } else if s.cfg.card_removal {
            table
        } else {
            0
        };
        terms * (9 * 4 + 4 * s.n * 4) + steps + ways + pairs + table + splits
    }

    /// Room for the inner sums of the plan's first ranges and the places of
    /// them, if it is there and leaves 256 MB of the `spare` bytes.
    fn room(
        stream: &Arc<CudaStream>,
        plan: &PairPlan,
        spare: usize,
        blockers: bool,
    ) -> Option<CudaSlice<f32>> {
        let sums = plan.firsts.len() * NUM_CLASSES * (1 + usize::from(blockers));
        let places = 3 * plan.seconds.len() + 2 * RANGES * (plan.seats + 1);
        if sums == 0 || (sums + places) * 4 > spare.checked_sub(256 << 20)? {
            return None;
        }
        stream.alloc_zeros(sums).ok()
    }

    /// What they take in fact.
    #[cfg(test)]
    pub(super) fn uploaded(&self) -> usize {
        let whole = [
            &self.d_order,
            &self.d_program,
            &self.d_step_start,
            &self.d_steps,
            &self.d_nodes,
            &self.d_sp_base,
            &self.d_way_start,
            &self.d_pair_start,
            &self.d_pairs,
            &self.d_tie,
            &self.d_seconds,
            &self.d_keys,
            &self.d_from,
            &self.d_list,
            &self.d_split_terms,
        ];
        let real = [
            &self.d_values,
            &self.d_weight,
            &self.d_pot,
            &self.d_gross,
            &self.d_commit,
            &self.d_wins,
            &self.d_odds,
            &self.d_split,
            &self.d_bal,
            &self.d_deals,
            &self.d_tied,
        ];
        let numbers = whole.iter().map(|d| d.len()).sum::<usize>()
            + real.iter().map(|d| d.len()).sum::<usize>()
            + self.d_kinds.len();
        numbers * 4
    }

    /// `sp` is the side-pot list as uploaded, so each side-pot terminal knows
    /// where its amounts start; `sources` has every node's reach blocks.
    pub(super) fn new(
        ctx: &Arc<CudaContext>,
        stream: &Arc<CudaStream>,
        s: &PreflopSolver,
        arch: &'static str,
        sp: &SidePots,
        sources: &[u32],
        cut: Cut,
    ) -> Result<Option<Self>, String> {
        let Some(tables) = s.icm.as_ref() else {
            return Ok(None);
        };
        let flat = tables
            .flat(s)
            .ok_or("an ICM terminal has more than eight pots")?;
        if sources.iter().any(|&block| block > NONE / 2) {
            return Err("too many ranges to number in 32 bits; solving on CPU".into());
        }
        let mut sp_pos = HashMap::new();
        for i in 0..sp.count {
            sp_pos.insert(sp.terms[i], sp.start[i]);
        }
        let mut sp_base = Vec::with_capacity(flat.nodes.len());
        for (t, &node) in flat.nodes.iter().enumerate() {
            sp_base.push(if flat.kinds[t] == 2 {
                *sp_pos
                    .get(&node)
                    .ok_or("side-pot terminal missing from the GPU side-pot list")?
            } else {
                0
            });
        }
        let count = flat.nodes.len();
        let (ranges, spare) = match cut {
            Cut::Whole { spare } => (std::iter::once(0..count).collect(), Some(spare)),
            Cut::Parts(ranges) => (ranges, None),
        };
        let next = |at: usize, r: &Range<usize>| (r.start == at).then_some(r.end);
        if ranges.iter().try_fold(0, next) != Some(count) || !flat.nodes.is_sorted() {
            return Err("ICM terminals are not in tree order".into());
        }
        let work = Work::new(s, &flat, &ranges)?;
        debug_assert!(
            (work.steps.all.len() + work.steps.start.len()) * 4 <= (4 << 20),
            "ICM steps table exceeded the 4 MB budget in IcmGpu::bytes"
        );
        let (way_start, values) = pack_values(s, &flat);
        let blockers = s.cfg.card_removal;
        let weights = blockers.then(crate::preflop::removal::weights_by_opponent);
        let deal = |j: usize, h: usize| weights.map_or(1.0, |w| w[j * NUM_CLASSES + h]);
        let mut deals = Vec::new();
        let mut tied = Vec::new();
        if blockers || !flat.split_terms.is_empty() {
            deals = padded(deal);
        }
        if !flat.split_terms.is_empty() {
            // Both tables are symmetric: the live and folded seats can share them.
            let chance = &crate::preflop::equity::TieTable::standard().t;
            tied = padded(|j, h| chance[j * NUM_CLASSES + h] * deal(j, h));
        }
        let (mut sums, mut lists, mut split_terms) = (None, Lists::default(), Vec::new());
        let (mut pair_start, mut pairs, mut tie) = (
            Vec::with_capacity(count),
            Vec::new(),
            Vec::with_capacity(count),
        );
        let (mut seconds, mut most_pairs) = (Vec::new(), 0);
        let mut parts = Vec::with_capacity(ranges.len());
        for range in ranges {
            let plan = PairPlan::new(s, &flat, sources, range.clone());
            if let Some(spare) = spare {
                sums = Self::room(stream, &plan, spare, blockers);
            }
            most_pairs = most_pairs.max(plan.seconds.len());
            let splits = |p: usize| {
                let start = split_terms.len();
                let its = flat
                    .split_terms
                    .partition_point(|&t| (t as usize) < range.start)
                    ..flat
                        .split_terms
                        .partition_point(|&t| (t as usize) < range.end);
                split_terms.extend(flat.split_terms[its].iter().copied().filter(|&t| {
                    let live = s.nodes[flat.nodes[t as usize] as usize].live;
                    live & (1 << p) != 0 && flat.split[t as usize * s.n + p] != 0.
                }));
                start..split_terms.len()
            };
            parts.push(Part {
                count: range.len() as u32,
                order: range.start * s.n,
                pairs: lists.add(&plan, sums.is_some(), spare.is_some()),
                seconds: seconds.len()..seconds.len() + plan.seconds.len(),
                splits: (0..s.n).map(splits).collect(),
            });
            let before = pairs.len() as u32;
            pair_start.extend(plan.start.iter().map(|at| before + at));
            pairs.extend(plan.pairs);
            tie.extend(plan.tie);
            seconds.extend(plan.seconds);
        }
        lists.finish();
        static PTX: [std::sync::OnceLock<Result<crate::device::nvrtc::Ptx, String>>; 2] =
            [const { std::sync::OnceLock::new() }; 2];
        let ptx = PTX[sums.is_some() as usize]
            .get_or_init(|| {
                crate::device::nvrtc::compile_ptx_with_opts(
                    kernels(sums.is_some()),
                    crate::device::nvrtc::CompileOptions {
                        arch: Some(arch),
                        ..Default::default()
                    },
                )
                .map_err(e)
            })
            .clone()?;
        let module = ctx.load_module(ptx).map_err(e)?;
        let nonempty = |v: &[u32]| if v.is_empty() { vec![0u32] } else { v.to_vec() };
        let nonempty_f = |v: &[f32]| if v.is_empty() { vec![0f32] } else { v.to_vec() };
        let upload = |v: &[u32]| stream.clone_htod(&nonempty(v)).map_err(e);
        let upload_f = |v: &[f32]| stream.clone_htod(&nonempty_f(v)).map_err(e);
        let kept = match sums {
            Some(sums) => Some((upload(&lists.slots)?, sums)),
            None => None,
        };
        Ok(Some(Self {
            f_project: module.load_function("pf_icm_project").map_err(e)?,
            #[cfg(test)]
            pair_count: seconds.len(),
            d_pair_start: upload(&pair_start)?,
            d_pairs: upload(&pairs)?,
            d_tie: upload(&tie)?,
            d_seconds: upload(&seconds)?,
            d_odds: stream.alloc_zeros(most_pairs.max(1)).map_err(e)?,
            d_keys: upload(&lists.keys)?,
            d_from: upload(&lists.from)?,
            d_list: upload(&lists.list)?,
            kept,
            f_split: module.load_function("pf_icm_split").map_err(e)?,
            split_count: flat.split_terms.len() as u32,
            d_split_terms: upload(&split_terms)?,
            d_split: upload_f(&flat.split)?,
            blockers,
            d_bal: upload_f(&padded(|h, j| flat.bal[j * NUM_CLASSES + h] * deal(j, h)))?,
            d_deals: upload_f(&deals)?,
            d_tied: upload_f(&tied)?,
            f_prepare: module.load_function("pf_icm_prepare").map_err(e)?,
            parts,
            d_order: upload(&work.order)?,
            d_program: upload(&work.program)?,
            d_step_start: upload(&work.steps.start)?,
            d_steps: upload(&work.steps.all)?,
            d_nodes: upload(&flat.nodes)?,
            d_kinds: stream
                .clone_htod(if flat.kinds.is_empty() {
                    &[0i32][..]
                } else {
                    &flat.kinds
                })
                .map_err(e)?,
            d_sp_base: upload(&sp_base)?,
            d_way_start: upload(&way_start)?,
            d_values: upload_f(&values)?,
            d_weight: upload_f(&flat.weight)?,
            d_pot: upload_f(&flat.pot)?,
            d_gross: upload_f(&flat.gross)?,
            d_commit: upload_f(&flat.commit)?,
            d_wins: upload_f(&flat.wins)?,
        }))
    }
}

impl PreflopGpu {
    /// Walk the kernel's actual seat masks, including branches that the
    /// current strategy never reaches. Each lookup must have the right
    /// owner, otherwise an alternating update can leave that row or pair stale.
    #[cfg(test)]
    pub(super) fn check_icm_lookups(&self, s: &PreflopSolver) {
        let icm = self.icm.as_ref().unwrap();
        assert!(
            icm.uploaded() <= IcmGpu::bytes(s),
            "the estimate is too low"
        );
        let get = |d: &CudaSlice<u32>| self.stream.clone_dtoh(d).unwrap();
        let src = get(&self.d_reach_src);
        let flat = s.icm.as_ref().unwrap().flat(s).unwrap();
        let (start, pairs, tie) = (get(&icm.d_pair_start), get(&icm.d_pairs), get(&icm.d_tie));
        let (seconds, keys) = (get(&icm.d_seconds), get(&icm.d_keys));
        let (from, list) = (get(&icm.d_from), get(&icm.d_list));
        let slots = icm.kept.as_ref().map(|(slots, _)| get(slots));
        // Whose ranges a reach block has, for those in the lists; and where the
        // sums of a first range are kept.
        let mut owner = HashMap::new();
        for (i, &block) in src.iter().enumerate() {
            owner.insert(block, i % s.n);
        }
        let mut place = HashMap::new();
        // what each list works out: first range, pair
        let work: Vec<std::collections::HashSet<(u32, u32)>> = icm.parts[0]
            .pairs
            .iter()
            .enumerate()
            .map(|(l, span)| {
                let mut done = std::collections::HashSet::new();
                let (mut written, mut fresh) = (Vec::new(), std::collections::HashSet::new());
                for block in span.clone().step_by(RANGES) {
                    let entries = block..span.end.min(block + RANGES);
                    let reads = slots.as_ref().is_some_and(|s| s[block] & Lists::READ != 0);
                    for at in entries {
                        let key = keys[at];
                        let mine = &list[from[at] as usize..from[at + 1] as usize];
                        assert!(mine.len() <= PAIRS && mine.is_empty() == (key == NONE));
                        if key == NONE {
                            continue;
                        }
                        assert!(reads || key & 1 == keys[block] & 1, "two tables");
                        for &pair in mine {
                            assert!(done.insert((key, pair)), "a pair twice");
                        }
                        let Some(slot) = slots.as_ref().map(|s| s[at]) else {
                            continue;
                        };
                        // Only sums that an earlier list has written are read, one
                        // entry writes them, and no two ranges share a place.
                        let moved = l == 0 || owner[&(key >> 1)] == l - 1;
                        assert_eq!(reads, !moved);
                        assert_eq!(reads, slot & Lists::READ != 0);
                        if !reads {
                            fresh.insert(key);
                        }
                        if slot & Lists::WRITE != 0 {
                            written.push(key);
                        }
                        let to = slot & !(Lists::READ | Lists::WRITE);
                        assert_eq!(*place.entry(key).or_insert(to), to);
                    }
                }
                written.sort_unstable();
                assert!(written.windows(2).all(|two| two[0] != two[1]));
                assert_eq!(written.len(), if slots.is_some() { fresh.len() } else { 0 });
                done
            })
            .collect();
        assert_eq!(work[0].len(), icm.pair_count);
        let places: std::collections::HashSet<u32> = place.values().copied().collect();
        assert!(places.len() == place.len() && places.len() == self.icm_rows());
        let (mut asked, mut folded) = (0, 0);
        for (t, &nd) in flat.nodes.iter().enumerate() {
            let live = s.nodes[nd as usize].live;
            let seats: Vec<usize> = (0..s.n).filter(|q| live & (1 << q) != 0).collect();
            for p in 0..s.n {
                let out = live & (1 << p) == 0;
                let others = live & !(1 << p);
                let win = flat.needs_odds[t] & (1 << p) != 0;
                let split = out
                    && others.count_ones() == 2
                    && !flat.split_terms.is_empty()
                    && flat.split[t * s.n + p] != 0.;
                let two = seats.iter().enumerate().flat_map(|(i, &a)| {
                    let later = seats[i + 1..].iter();
                    later.map(move |&b| (a, b))
                });
                for (number, (a, b)) in two.enumerate() {
                    if a == p || b == p {
                        continue;
                    }
                    for (i, need) in [win, split].into_iter().enumerate() {
                        if !need {
                            continue;
                        }
                        let key = 2 * src[nd as usize * s.n + a] + i as u32;
                        let pair = match i {
                            0 => pairs[start[t] as usize + number],
                            _ => tie[t],
                        };
                        assert_eq!(seconds[pair as usize], src[nd as usize * s.n + b]);
                        for list in [0, a + 1, b + 1] {
                            assert!(work[list].contains(&(key, pair)));
                        }
                        asked += 1;
                        folded += out as usize;
                    }
                }
            }
        }
        eprintln!(
            "ICM pairs asked for {asked} (folded {folded}), different {}, rows {}",
            seconds.len(),
            self.icm_rows()
        );
    }

    #[cfg(test)]
    pub(super) fn icm_rows(&self) -> usize {
        let Some(icm) = &self.icm else { return 0 };
        let stride = NUM_CLASSES * (1 + usize::from(icm.blockers));
        icm.kept.as_ref().map_or(0, |(_, sums)| sums.len() / stride)
    }

    /// Work out the odds of a part's ranges against each other. Checks and the
    /// first update of a round need every pair. Each later update only needs
    /// those with a range of the seat that learned before it.
    pub(super) fn icm_project(
        &mut self,
        part: usize,
        changed: Option<usize>,
    ) -> Result<(), String> {
        #[cfg(test)]
        if self.icm.is_some() {
            let kept = self.icm_rows() != 0;
            self.phase_mark(if kept { "icm_project" } else { "icm_prepare" }, -1)?;
        }
        let Some(icm) = &mut self.icm else {
            return Ok(());
        };
        let part = &icm.parts[part];
        let span = part.pairs[changed.map_or(0, |q| q + 1)].clone();
        if span.is_empty() {
            return Ok(());
        }
        let count = span.len() as i32;
        let keys = icm.d_keys.slice(span.clone());
        let from = icm.d_from.slice(span.start..span.end + 1);
        let seconds = icm.d_seconds.slice(part.seconds.clone());
        let blockers = i32::from(icm.blockers);
        let mut kept = (icm.kept.as_mut()).map(|(slots, sums)| (slots.slice(span.clone()), sums));
        unsafe {
            let mut project = self.stream.launch_builder(&icm.f_project);
            project
                .arg(&count)
                .arg(&keys)
                .arg(&from)
                .arg(&icm.d_list)
                .arg(&seconds)
                .arg(&icm.d_bal)
                .arg(&icm.d_tied)
                .arg(&icm.d_deals)
                .arg(&blockers);
            if let Some((slots, sums)) = &mut kept {
                project.arg(&*slots).arg(&mut **sums);
            }
            project
                .arg(&self.d_reach)
                .arg(&self.d_reach_mass)
                .arg(&mut icm.d_odds)
                .launch(LaunchConfig {
                    grid_dim: (span.len().div_ceil(RANGES) as u32, 1, 1),
                    block_dim: (192, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
        }
        Ok(())
    }

    /// Point traverser p's money at a part's terminals at its ICM coefficients.
    pub(super) fn icm_prepare(&mut self, p: i32, part: usize) -> Result<(), String> {
        let Some(icm) = &self.icm else { return Ok(()) };
        let part = &icm.parts[part];
        if part.count == 0 {
            return Ok(());
        }
        let count = part.count as i32;
        let first = part.order + p as usize * part.count as usize;
        let order = icm.d_order.slice(first..first + part.count as usize);
        let program = icm.d_program.slice(first..first + part.count as usize);
        let has_split = (icm.split_count > 0) as i32;
        unsafe {
            self.stream
                .launch_builder(&icm.f_prepare)
                .arg(&count)
                .arg(&p)
                .arg(&self.np)
                .arg(&order)
                .arg(&program)
                .arg(&icm.d_step_start)
                .arg(&icm.d_steps)
                .arg(&icm.d_nodes)
                .arg(&icm.d_kinds)
                .arg(&icm.d_sp_base)
                .arg(&icm.d_way_start)
                .arg(&icm.d_values)
                .arg(&self.d_live)
                .arg(&self.d_reach_src)
                .arg(&self.d_reach_mass)
                .arg(&icm.d_weight)
                .arg(&icm.d_pot)
                .arg(&icm.d_commit)
                .arg(&icm.d_wins)
                .arg(&has_split)
                .arg(&icm.d_split)
                .arg(&icm.d_gross)
                .arg(&icm.d_pair_start)
                .arg(&icm.d_pairs)
                .arg(&icm.d_tie)
                .arg(&icm.d_odds)
                .arg(&mut self.d_pots)
                .arg(&mut self.d_potg)
                .arg(&mut self.d_inv)
                .arg(&mut self.d_sp_amount)
                .launch(LaunchConfig {
                    grid_dim: (part.count.div_ceil(128), 1, 1),
                    block_dim: (128, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
        }
        Ok(())
    }

    /// Add what a part's split all-ins are worth to traverser p, when split-pot
    /// corrections are active. Runs after the showdown kernels, before
    /// blockers rescale.
    pub(super) fn icm_split(&mut self, p: i32, part: usize) -> Result<(), String> {
        let Some(icm) = &self.icm else { return Ok(()) };
        let span = icm.parts[part].splits[p as usize].clone();
        if span.is_empty() {
            return Ok(());
        }
        let count = span.len() as i32;
        let terms = icm.d_split_terms.slice(span.clone());
        unsafe {
            self.stream
                .launch_builder(&icm.f_split)
                .arg(&terms)
                .arg(&count)
                .arg(&p)
                .arg(&self.np)
                .arg(&icm.d_nodes)
                .arg(&icm.d_split)
                .arg(&self.d_live)
                .arg(&icm.d_deals)
                .arg(&icm.d_tied)
                .arg(&self.d_reach_src)
                .arg(&self.d_reach)
                .arg(&self.d_reach_mass)
                .arg(&self.d_val_slot)
                .arg(&mut self.d_val)
                .launch(LaunchConfig {
                    grid_dim: (span.len().div_ceil(RANGES) as u32, 1, 1),
                    block_dim: (192, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
        }
        Ok(())
    }
}

/// The kernels against the same formulas written out plainly: a number at a
/// time, every terminal for itself, in the order in which the card adds and
/// with the same products fused into a sum. Every bit has to agree.
#[cfg(test)]
mod same_bits {
    use super::*;
    use crate::preflop::{
        equity::{EquityTable, TieTable},
        gpu::icm_tests::configs,
        removal::weights_by_opponent,
        PreflopConfig,
    };

    /// Stands where the card has written nothing.
    const UNTOUCHED: f32 = 12345.678;

    struct Plain<'a> {
        s: &'a PreflopSolver,
        flat: &'a IcmFlat,
        /// The reach block of every node and seat, and all of them.
        src: Vec<u32>,
        reach: Vec<f32>,
        mass: Vec<f32>,
        known: HashMap<(bool, u32, u32), f32>,
    }

    /// The pots of a terminal and the ways they can fall, with every seat's prize.
    #[derive(Clone, Copy)]
    struct Ways<'a> {
        masks: &'a [u32],
        winners: &'a [u32],
        values: &'a [f32],
    }

    fn seats(mask: u32) -> impl Iterator<Item = usize> + Clone {
        (0..32).filter(move |&q| mask & (1 << q) != 0)
    }

    impl Plain<'_> {
        /// How often range `a` beats range `b`, or how often they split.
        fn pair(&mut self, split: bool, a: u32, b: u32) -> f32 {
            if let Some(&known) = self.known.get(&(split, a, b)) {
                return known;
            }
            let shares = |block: u32| -> Vec<f32> {
                let of = &self.reach[block as usize * NUM_CLASSES..][..NUM_CLASSES];
                of.iter().map(|x| x / self.mass[block as usize]).collect()
            };
            let (first, second) = (shares(a), shares(b));
            let table = match split {
                true => &TieTable::standard().t,
                false => &self.flat.bal,
            };
            let total = if self.s.cfg.card_removal {
                let w = weights_by_opponent();
                let weighted: Vec<_> = table.iter().zip(w).map(|(x, d)| x * d).collect();
                Self::project(&first, &second, &weighted) / Self::project(&first, &second, w)
            } else {
                Self::project(&first, &second, table)
            };
            self.known.insert((split, a, b), total);
            total
        }

        fn project(first: &[f32], second: &[f32], table: &[f32]) -> f32 {
            let inner = |j: usize| {
                let row = &table[j * NUM_CLASSES..][..NUM_CLASSES];
                let all = row.iter().zip(first);
                all.fold(0f32, |sum, (x, d)| x.mul_add(*d, sum))
            };
            // four warps, a class for each thread and another for the first 41
            let mut x: Vec<f32> = (0..128).map(|j| second[j] * inner(j)).collect();
            for j in 128..NUM_CLASSES {
                x[j - 128] = second[j].mul_add(inner(j), x[j - 128]);
            }
            x.chunks(32).fold(0f32, |total, warp| {
                let mut x = warp.to_vec();
                while x.len() > 1 {
                    let (low, high) = x.split_at(x.len() / 2);
                    x = low.iter().zip(high).map(|(a, b)| a + b).collect();
                }
                total + x[0]
            })
        }

        /// How often seat `a` beats seat `b` at the node.
        fn beats(&mut self, node: usize, a: usize, b: usize) -> f32 {
            let of = |q: usize| self.src[node * self.s.n + q];
            match a < b {
                true => self.pair(false, of(a), of(b)),
                false => 1.0 - self.pair(false, of(b), of(a)),
            }
        }

        /// Chance that seat `winner` holds the best hand among `who`.
        fn odds(&mut self, node: usize, who: u32, winner: usize) -> f32 {
            let (mut total, mut mine) = (0f32, 0f32);
            for a in seats(who) {
                let others = seats(who & !(1 << a));
                let v = others.fold(1f32, |v, b| v * self.beats(node, a, b));
                total += v;
                if a == winner {
                    mine = v;
                }
            }
            match total > 0.0 {
                true => mine / total,
                false => 1.0 / who.count_ones() as f32,
            }
        }

        /// Seat p's average prize when it first wins pot t of the j it is in
        /// (t = j: none), as `icm_v` in preflop/icm.rs; with `later` only over the
        /// ways in which that pot goes to a new winner, as `icm_lost_later`.
        fn average(
            &mut self,
            node: usize,
            ways: Ways,
            p: usize,
            t: usize,
            later: Option<usize>,
            weigh: bool,
        ) -> Option<f32> {
            let (n, me) = (self.s.n, 1u32 << p);
            let j = ways.masks.iter().take_while(|&&m| m & me != 0).count();
            let (mut num, mut den) = (0f32, 0f32);
            'ways: for (w, won) in ways.winners.iter().enumerate() {
                let winner = |k: usize| (won >> (4 * k) & 15) as usize;
                if later.is_some_and(|k| ways.masks[k] & (1 << winner(k - 1)) != 0) {
                    continue;
                }
                let mut q = 1f32;
                for (k, &mask) in ways.masks.iter().enumerate() {
                    if k > 0 && mask & (1 << winner(k - 1)) != 0 {
                        if winner(k) != winner(k - 1) {
                            continue 'ways;
                        }
                        continue;
                    }
                    let who = match mask & me != 0 {
                        false => mask,
                        true if k == t => me,
                        true if t == j => mask & !me,
                        true if k < t => mask & !ways.masks[t] & !me,
                        true => 0,
                    };
                    if who & (1 << winner(k)) == 0 {
                        continue 'ways;
                    }
                    if weigh && who.count_ones() > 1 {
                        q *= self.odds(node, who, winner(k));
                    }
                }
                let value = ways.values[w * n + p];
                if !weigh {
                    return Some(value);
                }
                if q > 0.0 {
                    num = q.mul_add(value, num);
                    den += q;
                }
            }
            (den > 0.0).then(|| num / den)
        }

        /// The product of the other seats' masses.
        fn others(&self, node: usize, p: usize) -> f32 {
            let rest = (0..self.s.n).filter(|&q| q != p);
            rest.fold(1f32, |x, q| {
                x * self.mass[self.src[node * self.s.n + q] as usize]
            })
        }

        /// What `pf_icm_prepare` leaves for traverser p: the pot, the pot for
        /// learned corrections, the investment and the amounts of side pots.
        fn prepared(&mut self, sides: &HashMap<u32, usize>, p: usize, out: &mut [Vec<f32>; 4]) {
            let (n, me) = (self.s.n, 1u32 << p);
            let flat = self.flat;
            let [pots, pots_raked, invested, amounts] = out;
            for (t, &nd) in flat.nodes.iter().enumerate() {
                let node = nd as usize;
                let cut = |starts: &[u32]| starts[t] as usize..starts[t + 1] as usize;
                let (main, all_in) = (cut(&flat.out_start), cut(&flat.a_out_start));
                let main = Ways {
                    masks: &flat.masks[cut(&flat.pot_start)],
                    winners: &flat.winners[main.clone()],
                    values: &flat.values[main.start * n..main.end * n],
                };
                let all_in = Ways {
                    masks: &flat.a_masks[cut(&flat.a_pot_start)],
                    winners: &flat.a_winners[all_in.clone()],
                    values: &flat.a_values[all_in.start * n..all_in.end * n],
                };
                let (tp, invested) = (t * n + p, &mut invested[node * n + p]);
                if flat.kinds[t] == 0 {
                    *invested = -main.values[p];
                    continue;
                }
                if self.others(node, p) <= 0.0 {
                    continue;
                }
                let live = self.s.nodes[node].live;
                let weigh = flat.needs_odds[t] & me != 0 && (live & !me).count_ones() > 1;
                let its = |ways: Ways| ways.masks.iter().take_while(|&&m| m & me != 0).count();
                let j = its(main);
                let mut first = |ways: Ways, t: usize| {
                    self.average(node, ways, p, t, None, weigh).unwrap_or(0.0)
                };
                let v: Vec<f32> = (0..=j).map(|t| first(main, t)).collect();
                if flat.kinds[t] == 2 && j > 0 {
                    let amounts = &mut amounts[sides[&nd]..];
                    for (k, v) in v.windows(2).enumerate() {
                        amounts[k] = v[0] - v[1];
                    }
                    for k in (1..j).filter(|_| weigh) {
                        if let Some(lost) = self.average(node, main, p, j, Some(k), weigh) {
                            amounts[k - 1] += lost - v[j];
                            amounts[k] -= lost - v[j];
                        }
                    }
                    *invested = -v[j];
                    continue;
                }
                let (mut base, mut c) = match j {
                    0 => (v[0], 0.0),
                    _ => (v[1], v[0] - v[1]),
                };
                if !all_in.masks.is_empty() {
                    let (w, last) = (flat.weight[t], its(all_in));
                    let win = first(all_in, 0);
                    let mut lose = win;
                    let mut end = win;
                    if last > 0 {
                        lose = first(all_in, last);
                        let part = flat.commit[tp] / flat.wins[tp];
                        end = part.mul_add(win - lose, lose);
                    }
                    base = (1.0 - w).mul_add(base, w * end);
                    c = (1.0 - w).mul_add(c, w * flat.pot[t] / flat.wins[tp] * (win - lose));
                }
                if j > 0 {
                    pots[node] = c.max(0.0);
                    pots_raked[node] = c.max(0.0) * flat.gross[t];
                } else if !flat.split_terms.is_empty() {
                    // the other two are all in: how often they split
                    let (extra, mut two) = (flat.split[tp], seats(live));
                    let tied = match (
                        extra != 0.0 && live.count_ones() == 2,
                        two.next(),
                        two.next(),
                    ) {
                        (true, Some(a), Some(b)) => {
                            self.pair(true, self.src[node * n + a], self.src[node * n + b])
                        }
                        _ => 0.0,
                    };
                    base = tied.mul_add(extra, base);
                }
                *invested = -base;
            }
        }

        /// What `pf_icm_split` adds to traverser p's values.
        fn split(&self, slots: &[u32], p: usize, val: &mut [f32]) {
            let (n, chance) = (self.s.n, &TieTable::standard().t);
            let blockers = self.s.cfg.card_removal.then(weights_by_opponent);
            for &t in &self.flat.split_terms {
                let node = self.flat.nodes[t as usize] as usize;
                let (live, extra) = (self.s.nodes[node].live, self.flat.split[t as usize * n + p]);
                let prob = self.others(node, p);
                if live & (1 << p) == 0 || extra == 0.0 || prob <= 0.0 {
                    continue;
                }
                let q = seats(live & !(1 << p)).next().unwrap();
                let block = self.src[node * n + q] as usize;
                let reach = &self.reach[block * NUM_CLASSES..][..NUM_CLASSES];
                for h in 0..NUM_CLASSES {
                    let (mut all, mut splits) = (0f32, 0f32);
                    for (j, r) in reach.iter().enumerate() {
                        let deal = blockers.map_or(1.0, |w| w[j * NUM_CLASSES + h]);
                        all = r.mul_add(deal, all);
                        splits = r.mul_add(chance[j * NUM_CLASSES + h] * deal, splits);
                    }
                    if all > 0.0 {
                        val[slots[node] as usize * NUM_CLASSES + h] += prob * extra * splits / all;
                    }
                }
            }
        }
    }

    fn agree(what: &str, p: usize, got: Vec<f32>, want: &[f32]) {
        assert_eq!(got.len(), want.len());
        for (i, (a, b)) in got.iter().zip(want).enumerate() {
            assert_eq!(
                a.to_bits(),
                b.to_bits(),
                "{what} {i}, seat {p}: {a}, not {b}"
            );
        }
    }

    /// Runs the kernels for traverser p on the ranges the card holds now and
    /// compares all they write, and that they write nothing else. Returns how
    /// many numbers they wrote.
    fn compare(g: &mut PreflopGpu, s: &PreflopSolver, p: usize) -> usize {
        let stream = g.stream.clone();
        let get = |d: &CudaSlice<f32>| stream.clone_dtoh(d).unwrap();
        let flat = s.icm.as_ref().unwrap().flat(s).unwrap();
        let mut plain = Plain {
            s,
            flat: &flat,
            src: stream.clone_dtoh(&g.d_reach_src).unwrap(),
            reach: get(&g.d_reach),
            mass: get(&g.d_reach_mass),
            known: HashMap::new(),
        };
        let sp = SidePots::build(s, g.use_multiway != 0);
        let sides = (0..sp.count).map(|i| (sp.terms[i], sp.start[i] as usize));
        let blank = |d: &CudaSlice<f32>| vec![UNTOUCHED; d.len()];
        let mut want = [&g.d_pots, &g.d_potg, &g.d_inv, &g.d_sp_amount].map(blank);
        for (to, from) in [
            (&mut g.d_pots, &want[0]),
            (&mut g.d_potg, &want[1]),
            (&mut g.d_inv, &want[2]),
            (&mut g.d_sp_amount, &want[3]),
        ] {
            stream.memcpy_htod(from, to).unwrap();
        }
        g.icm_prepare(p as i32, 0).unwrap();
        plain.prepared(&sides.collect(), p, &mut want);
        agree("pot", p, get(&g.d_pots), &want[0]);
        agree("pot before rake", p, get(&g.d_potg), &want[1]);
        agree("investment", p, get(&g.d_inv), &want[2]);
        agree("side pot", p, get(&g.d_sp_amount), &want[3]);
        let written = want.iter().flatten().filter(|&&x| x != UNTOUCHED).count();
        g.ordinary_terminals(p as i32).unwrap();
        let before = get(&g.d_val);
        let mut after = before.clone();
        plain.split(&stream.clone_dtoh(&g.d_val_slot).unwrap(), p, &mut after);
        g.icm_split(p as i32, 0).unwrap();
        agree("value", p, get(&g.d_val), &after);
        written + before.iter().zip(&after).filter(|(a, b)| a != b).count()
    }

    /// Seat q comes to every node with another range, and with ones that no solve
    /// would have: empty, a class or two, or weights down to the smallest there are.
    fn deal_anew(g: &mut PreflopGpu, s: &PreflopSolver, q: usize, dice: &mut impl FnMut() -> f32) {
        let stream = g.stream.clone();
        let get = |d: &CudaSlice<f32>| stream.clone_dtoh(d).unwrap();
        let (mut reach, mut mass) = (get(&g.d_reach), get(&g.d_reach_mass));
        let blocks = stream.clone_dtoh(&g.d_reach_src).unwrap();
        let mine: std::collections::BTreeSet<u32> =
            blocks.into_iter().skip(q).step_by(s.n).collect();
        for block in mine {
            let held = [0.0, 0.01, 0.4, 1.0][(dice() * 4.0) as usize];
            // the largest weight and how far down they go, as powers of ten
            let (top, depth) = [(0.0, 2.0), (0.0, 44.0), (-13.0, 2.0)][(dice() * 3.0) as usize];
            let range = &mut reach[block as usize * NUM_CLASSES..][..NUM_CLASSES];
            for x in range.iter_mut() {
                *x = match dice() < held {
                    true => 10f32.powf(top - depth * dice()),
                    false => 0.0,
                };
            }
            mass[block as usize] = range.iter().sum();
        }
        stream.memcpy_htod(&reach, &mut g.d_reach).unwrap();
        stream.memcpy_htod(&mass, &mut g.d_reach_mass).unwrap();
    }

    #[test]
    fn icm_over_matches_ieee_division() {
        // Mirrors `icm_over` in icm.cu verbatim, including its fallback guard.
        let over = |x: f32, by: f32| {
            let per = 1.0f32 / by;
            if by < 1e-12f32 || (x < 1e-30f32 && x != 0.0) {
                return x / by;
            }
            let q = x * per;
            let q = (-by).mul_add(q, x).mul_add(per, q);
            (-by).mul_add(q, x).mul_add(per, q)
        };
        let mut s = 0x517c_c1b7_2722_0a95u64;
        let mut next = || {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
            s
        };
        for &by in &[
            1e-14f32, 1e-12, 1e-8, 0.003, 0.7, 1.0, 2.0, 13.7, 84.5, 169.0, 1e6,
        ] {
            for &x in &[0.0f32, 1e-35, 1e-30, 1e-12, 0.01, 0.5, 1.0, 17.3, 169.0] {
                assert_eq!(over(x, by).to_bits(), (x / by).to_bits(), "x={x} by={by}");
            }
        }
        for _ in 0..20_000 {
            let by_exp = ((next() % 48) as i32) - 38; // ~2^-38 .. 2^9
            let x_exp = ((next() % 64) as i32) - 54;
            let by =
                f32::from_bits((((127 + by_exp) as u32) << 23) | ((next() as u32) & 0x007f_ffff));
            let x = if next() % 5 == 0 {
                0.0
            } else {
                f32::from_bits((((127 + x_exp) as u32) << 23) | ((next() as u32) & 0x007f_ffff))
            };
            assert_eq!(over(x, by).to_bits(), (x / by).to_bits(), "x={x} by={by}");
        }
    }

    #[test]
    fn the_kernels_give_what_the_plain_formulas_do() {
        // Side pots, flops that can end all-in, equal stacks with a field at
        // other tables, bounties; two of them for chips with a squid round; and
        // eight different stacks, all in or not at all, for up to seven pots.
        let mut games: Vec<PreflopConfig> = configs();
        for i in [1, 2] {
            let mut cash = games[i].clone();
            cash.icm = None;
            (cash.rake_pct, cash.rake_cap) = (5.0, 1.5);
            cash.side_game = Some(crate::side_game::SideGame::Squid {
                amount: 2.0,
                held: (0..cash.positions.len() as u32).map(|q| q % 3).collect(),
                raised_from: 0,
                raised_amount: 0.0,
                pots_left: None,
            });
            games.push(cash);
        }
        games[3].card_removal = true;
        games.push(
            serde_json::from_value(serde_json::json!({
                "positions": ["UTG", "UTG1", "LJ", "HJ", "CO", "BTN", "SB", "BB"],
                "posts": [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 1.0], "ante": 0.125, "stack": 12.0,
                "stacks": [9.0, 4.0, 11.0, 7.0, 12.0, 5.0, 8.0, 6.0], "open_raises": [],
                "raise_mults": [], "max_raises": 1, "add_allin": true, "realization": "raw",
                "icm": {"payouts": [30.0, 20.0, 14.0, 10.0, 8.0, 6.0],
                        "bounties": {"seats": [5.0, 2.0, 6.0, 8.0, 2.0, 4.0, 7.0, 3.0], "paid": 0.5}}
            }))
            .unwrap(),
        );
        let equities = Arc::new(EquityTable::build(300));
        for (i, cfg) in games.into_iter().enumerate() {
            for packed in [true, false] {
                let mut s = PreflopSolver::new(cfg.clone(), equities.clone()).unwrap();
                let mut g = match packed {
                    true => PreflopGpu::new_throughput(&s, 4000).unwrap().0,
                    false => PreflopGpu::new(&s, 4000).unwrap(),
                };
                g.check_icm_lookups(&s);
                for _ in 0..4 {
                    g.iterate(&mut s).unwrap();
                }
                // A round step by step, where only pairs of the seat that has
                // just learned are worked out again, and a check.
                let mut compared = 0;
                for p in 0..s.n {
                    g.down(0, p as i32).unwrap();
                    g.icm_project(0, p.checked_sub(1)).unwrap();
                    compared += compare(&mut g, &s, p);
                    g.terminals_prepared(p as i32, 1).unwrap();
                    g.up(p as i32, 0).unwrap();
                }
                g.down(1, -1).unwrap();
                g.icm_project(0, None).unwrap();
                for p in 0..s.n {
                    compared += compare(&mut g, &s, p);
                }
                // Then seats in any order, as when some do not learn.
                let mut state = 0x9e37_79b9_7f4a_7c15u64 + i as u64;
                let mut dice = || {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    (state >> 40) as f32 / (1u64 << 24) as f32
                };
                for _ in 0..s.n {
                    let [q, p] = [(); 2].map(|_| (dice() * s.n as f32) as usize);
                    deal_anew(&mut g, &s, q, &mut dice);
                    g.icm_project(0, Some(q)).unwrap();
                    compared += compare(&mut g, &s, p);
                }
                eprintln!("game {i}, rows kept {}: {compared} numbers", g.icm_rows());
                assert!(compared > 5000);
            }
        }
    }
}
