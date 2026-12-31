//! Level order makes the down and up kernels independent within a launch.
//! A reach pointer changes only when its owner acts. Deals filter hands by
//! the board's rank row, so no reach vectors are copied at chance nodes.

use std::{collections::HashMap, ops::Range};

use super::{Item, Layout, Mw4Solver, Mw4Spot, NP};
use crate::multiway4::{
    layout::{partial_bytes, price_len, share_pairs, skip_checks, PIVOT_HANDS},
    payoff::Prizes,
    tree::Kind,
};

pub(super) const CHANCE: u32 = 4;
pub(super) const FOLD: u32 = 5;
pub(super) const CHIPS: u32 = 6;
pub(super) const WINNERS: u32 = 7;
pub(super) const ORDERED: u32 = 8;
pub(super) const NONE: u32 = u32::MAX;

pub(super) const CASH_SHOWDOWN: usize = (CHIPS - FOLD) as usize;
pub(super) const PRIZE_SHOWDOWN: usize = (WINNERS - FOLD) as usize;
pub(super) const SHARED_PAIRS: usize = (ORDERED - FOLD) as usize + 1;
pub(super) const LISTS: usize = SHARED_PAIRS + 1;

// Keep the shared list even if the device has too little shared
// memory. The host can still dispatch it to the per-hand kernel.
pub(super) fn work_list(n: &Item, shared: bool) -> usize {
    let fixed = n.kind >= WINNERS && n.lock != NONE;
    let independent = n.kind < CHANCE || n.kind == FOLD || fixed;
    let heads_up = n.kind == CHIPS && n.live.count_ones() == 2;
    if shared && (independent || heads_up) {
        SHARED_PAIRS
    } else if fixed {
        0
    } else {
        n.kind.saturating_sub(FOLD) as usize
    }
}

#[derive(Clone, Copy)]
struct Visit {
    idx: usize,
    board: usize,
    reach: [u32; NP],
    cost: f64,
}

pub(super) struct Plan {
    #[cfg(test)]
    pub origins: Vec<(usize, usize)>,
    pub nodes: Vec<Item>,
    pub levels: Vec<Range<u32>>,
    pub deals: Vec<[u32; 2]>,
    pub work: Vec<u32>,
    // Mass, contested chip layers, ICM, nested pots and shared pair tables.
    pub jobs: [[Range<u32>; LISTS]; NP],
    pub prices: Vec<f32>,
    pub chip_unit: f64,
    pub locks: Vec<f32>,
    pub cards: Vec<u32>,
    pub lookup: Vec<u16>,
    pub neighbors: Vec<u64>,
    pub ranks: Vec<u32>,
    pub order: Vec<u16>,
    pub mirrors: Vec<u16>,
    pub perms: Vec<u16>,
}

// Number of strictly smaller values, two bits per seat. Keep ties intact.
fn order_key<T: PartialOrd>(values: &[T; NP]) -> u32 {
    values
        .iter()
        .enumerate()
        .map(|(i, v)| (values.iter().filter(|x| *x < v).count() as u32) << (2 * i))
        .sum()
}

// A power of two does not round any significands. Keep even extreme
// (but finite) ICM and chip prices below 2^24 on the card. The ordinary
// case uses a chip as its unit. Eligibility bitmasks aren't prices.
fn chip_unit(spot: &Mw4Spot) -> f64 {
    let tree = &spot.config.tree;
    let mut peak = tree.starting_pot + tree.stacks.iter().sum::<f64>();
    for table in spot.payoffs.tables.iter().flatten() {
        let biggest = |a: f64, b: &f64| a.max(b.abs());
        peak = match &table.prizes {
            None => peak,
            Some(Prizes::Winners(t)) => t.iter().flatten().fold(peak, biggest),
            Some(Prizes::Ordered(t)) => t.iter().flat_map(|(_, pay)| pay).fold(peak, biggest),
        };
    }
    if peak < 16_777_216. {
        1.
    } else {
        f64::from_bits(peak.to_bits() & (0x7ff << 52))
    }
}

fn append_price(spot: &Mw4Spot, idx: usize, prices: &mut Vec<f32>, unit: f64) -> u32 {
    let n = &spot.tree.nodes[idx];
    let price = spot.payoffs.tables[idx].as_ref().unwrap();
    let start = prices.len();
    let scaled = |v: f64| (v / unit) as f32;
    match &price.prizes {
        None => {
            prices.extend(price.base.map(scaled));
            prices.extend((0..NP).map(|p| scaled(price.base[p] + n.put[p])));
            prices.resize(start + 16, 0.);
            for (i, pot) in price.pots.iter().enumerate() {
                prices[start + 8 + i] = scaled(pot.amount);
                prices[start + 12 + i] = f32::from(pot.eligible);
            }
        }
        Some(Prizes::Winners(t)) if n.kind == Kind::Fold => {
            prices.extend(t[n.live as usize].map(scaled))
        }
        Some(Prizes::Winners(t)) => prices.extend(t.iter().flatten().copied().map(scaled)),
        Some(Prizes::Ordered(t)) => {
            prices.resize(start + 256 * NP, 0.);
            for &(ranks, row) in t {
                let key = order_key(&ranks) as usize;
                prices[start + NP * key..start + NP * (key + 1)].copy_from_slice(&row.map(scaled));
            }
        }
    }
    debug_assert_eq!((prices.len() - start) as u64, price_len(spot, idx));
    start as u32
}

impl Plan {
    // A missing sort order would alias the next device region. Check
    // both the number of hand indices and the padded allocation before
    // creating the stream. Equal offsets are valid only with no users.
    pub(super) fn check_order(&self, layout: &Layout, needed: bool) -> Result<(), String> {
        let entries = if needed { self.ranks.len() } else { 0 };
        let bytes = (2 * entries as u64).next_multiple_of(8);
        if self.order.len() != entries
            || layout.at.mirrors.checked_sub(layout.at.order) != Some(bytes)
        {
            return Err("four-player rank order disagrees with the GPU memory estimate".into());
        }
        Ok(())
    }

    pub(super) fn check_partials(layout: &Layout, spot: &Mw4Spot) -> Result<(), String> {
        if layout.at.regrets.checked_sub(layout.at.partials) != Some(partial_bytes(spot)) {
            return Err("four-player prize scratch disagrees with the GPU memory estimate".into());
        }
        Ok(())
    }

    pub fn new(
        s: &Mw4Solver,
        layout: &Layout,
        base: [u32; NP],
        total: u32,
    ) -> Result<Self, String> {
        let spot = s.spot();
        let iso = s.uses_isomorphism() && spot.group.len() > 1;
        let cash = spot.config.tree.icm.is_none();
        let c = &layout.counts;
        if [
            c.nodes,
            c.deals,
            c.work,
            c.prices,
            spot.tree.entries + u64::from(total),
        ]
        .iter()
        .any(|&n| n >= u64::from(NONE))
        {
            return Err("This spot is too large for the four-player GPU solver.".into());
        }
        let mut locks = Vec::new();
        let mut offsets = HashMap::new();
        for (&id, sigma) in &s.locks {
            offsets.insert(id, locks.len() as u32);
            locks.extend_from_slice(sigma);
        }
        let mut nodes = Vec::with_capacity(c.nodes as usize);
        #[cfg(test)]
        let mut origins = Vec::with_capacity(c.nodes as usize);
        let mut deals = Vec::with_capacity(c.deals as usize);
        let chip_unit = chip_unit(spot);
        let mut prices = Vec::with_capacity(c.prices as usize);
        let mut price_offsets = vec![None; spot.tree.nodes.len()];
        let mut levels = Vec::new();
        let shared = share_pairs(spot);
        let mut lists: [[Vec<u32>; LISTS]; NP] = Default::default();
        let mut visits = vec![Visit {
            idx: skip_checks(spot, 0),
            board: 0,
            reach: base,
            cost: 0.,
        }];
        while !visits.is_empty() {
            let from = nodes.len() as u32;
            let to = from + visits.len() as u32;
            let mut next = Vec::new();
            let mut branches = false;
            for v in visits {
                #[cfg(test)]
                origins.push((v.idx, v.board));
                let id = nodes.len() as u32;
                let n = &spot.tree.nodes[v.idx];
                let mut item = Item {
                    reach: v.reach,
                    board: v.board as u32,
                    cost: (v.cost / chip_unit) as f32,
                    live: n.live.into(),
                    lock: NONE,
                    ..Item::default()
                };
                match n.kind {
                    Kind::Action(p) => {
                        let ordinal = spot.boards[v.board].ordinal;
                        let nh = spot.hands[p].len() as u32;
                        item.kind = p as u32;
                        item.count = n.actions.len() as u32;
                        item.first = to + next.len() as u32;
                        item.block = n.block + ordinal;
                        item.offset = n.offset as u32 + ordinal * nh * item.count;
                        item.lock = offsets.get(&item.block).copied().unwrap_or(NONE);
                        if cash {
                            lists[p][work_list(&item, shared)].push(id);
                        }
                        for (a, &(_, child)) in n.actions.iter().enumerate() {
                            let mut reach = v.reach;
                            reach[p] = total + item.offset + nh * a as u32;
                            next.push(Visit {
                                idx: skip_checks(spot, child),
                                board: v.board,
                                reach,
                                cost: spot.tree.nodes[child].put[p] - n.put[p],
                            });
                        }
                        branches = true;
                    }
                    Kind::Chance(child) => {
                        let (child, all_in) = match spot.tree.nodes[child].kind {
                            Kind::Chance(river) => (river, true),
                            _ => (skip_checks(spot, child), false),
                        };
                        let (ds, denom) = spot.deals(v.board, all_in);
                        item.kind = CHANCE;
                        item.first = deals.len() as u32;
                        item.count = ds.len() as u32;
                        item.denom = denom as f32;
                        for (i, d) in ds.iter().enumerate() {
                            if iso && i != d.rep {
                                let rep: [u32; 2] = deals[item.first as usize + d.rep];
                                deals.push([rep[0], d.perm as u32]);
                            } else {
                                deals.push([to + next.len() as u32, 0]);
                                next.push(Visit {
                                    idx: child,
                                    board: d.board,
                                    reach: v.reach,
                                    cost: 0.,
                                });
                            }
                        }
                        branches = true;
                    }
                    Kind::Fold | Kind::Showdown => {
                        item.price = *price_offsets[v.idx].get_or_insert_with(|| {
                            append_price(spot, v.idx, &mut prices, chip_unit)
                        });
                        let price = spot.payoffs.tables[v.idx].as_ref().unwrap();
                        item.kind = match &price.prizes {
                            _ if n.kind == Kind::Fold => FOLD,
                            None => CHIPS,
                            Some(Prizes::Winners(_)) => {
                                // At a tournament showdown count is the mask
                                // contesting the deepest multi-player pot.
                                item.count = item.live;
                                WINNERS
                            }
                            Some(Prizes::Ordered(_)) => {
                                // Terminals have no first child. The subset
                                // kernel needs the order of the contributions.
                                item.first = order_key(&n.put);
                                let deep = price
                                    .pots
                                    .iter()
                                    .rev()
                                    .find(|pot| pot.eligible.count_ones() > 1)
                                    .ok_or("missing contested four-player pot")?
                                    .eligible;
                                // With two shorter seats, two different
                                // winners can sit above the deep winners.
                                // Use the ordered pair sweep in that case.
                                if (n.live ^ deep).count_ones() <= 1 {
                                    item.count = deep.into();
                                }
                                ORDERED
                            }
                        };
                        // If the board plays for everyone, even a side pot is a
                        // fixed price. Reuse the guarded unranked mass calculation.
                        // Terminals have no lock. Use its slot to mark this case.
                        if item.kind >= WINNERS {
                            let hs = &spot.boards[v.board].hands;
                            if let Some(first) = hs[0].first() {
                                if hs.iter().all(|h| {
                                    h.first().zip(h.last()).is_some_and(|(lo, hi)| {
                                        lo.rank == first.rank && hi.rank == first.rank
                                    })
                                }) {
                                    if item.kind == WINNERS {
                                        item.price += NP as u32 * item.live;
                                    }
                                    item.lock = 0;
                                }
                            }
                        }
                        for (p, list) in lists.iter_mut().enumerate() {
                            if !cash || n.live & (1 << p) != 0 {
                                list[work_list(&item, shared)].push(id);
                            }
                        }
                    }
                }
                nodes.push(item);
            }
            if branches {
                levels.push(from..to);
            }
            visits = next;
        }
        let mut work = Vec::with_capacity(c.work as usize);
        let jobs = lists.map(|group| {
            group.map(|ids| {
                let start = work.len() as u32;
                work.extend(ids);
                start..work.len() as u32
            })
        });
        if (
            nodes.len() as u64,
            deals.len() as u64,
            prices.len() as u64,
            work.len() as u64,
        ) != (c.nodes, c.deals, c.prices, c.work)
        {
            return Err("four-player GPU tree disagrees with its allocation plan".into());
        }
        let mut cards = Vec::with_capacity(total as usize);
        let mut lookup = vec![u16::MAX; NP * 52 * 52];
        let mut neighbors = vec![0u64; NP * 52];
        for (p, hs) in spot.hands.iter().enumerate() {
            for (i, h) in hs.iter().enumerate() {
                cards.push(u32::from(h.c1) | u32::from(h.c2) << 8);
                for (a, b) in [(h.c1, h.c2), (h.c2, h.c1)] {
                    let row = p * 52 + a as usize;
                    lookup[row * 52 + b as usize] = i as u16;
                    neighbors[row] |= 1 << b;
                }
            }
        }
        let mut ranks = vec![NONE; total as usize * spot.boards.len()];
        let mut order = if shared {
            vec![u16::MAX; ranks.len()]
        } else {
            Vec::new()
        };
        // The large-range kernel elects one pivot for an entire rank.
        // Only a per-hand pivot can use the holes in its own tie mask.
        let per_hand_pivot =
            !cash && !order.is_empty() && spot.hands.iter().all(|hs| hs.len() <= PIVOT_HANDS);
        let mut mirrors = Vec::new();
        let mut perms = Vec::new();
        for (b, board) in spot.boards.iter().enumerate() {
            // evaluate7 uses 24 bits. Cache the potential ties and seats
            // whose entire legal range has that rank in the high byte.
            let mut ties = HashMap::<u32, u32>::new();
            for (p, hs) in board.hands.iter().enumerate() {
                let constant = hs.first().map(|h| h.rank) == hs.last().map(|h| h.rank);
                for h in hs {
                    *ties.entry(h.rank).or_default() |=
                        (1 << (24 + p)) | ((constant as u32) << (28 + p));
                }
            }
            for (p, hs) in board.hands.iter().enumerate() {
                let offset = b * total as usize + base[p] as usize;
                for (j, h) in hs.iter().enumerate() {
                    let mut flags = ties[&h.rank];
                    if per_hand_pivot {
                        // This hand can only share a winning mask with a
                        // disjoint hand of the same rank. Flushes and rare
                        // kickers otherwise launch many empty tie cuts.
                        for (q, other) in board.hands.iter().enumerate() {
                            let bit = 1 << (24 + q);
                            if p == q || flags & bit == 0 {
                                continue;
                            }
                            let k = other.partition_point(|x| x.rank < h.rank);
                            if !other[k..]
                                .iter()
                                .take_while(|x| x.rank == h.rank)
                                .any(|x| x.mask & h.mask == 0)
                            {
                                flags &= !bit;
                            }
                        }
                    }
                    ranks[offset + h.index as usize] = h.rank | flags;
                    if !order.is_empty() {
                        order[offset + j] = h.index;
                    }
                }
                if iso {
                    mirrors.extend(
                        (0..spot.hands[p].len())
                            .map(|i| board.mirrors.as_ref().map_or(i, |m| m[p][i]) as u16),
                    );
                }
            }
        }
        if iso {
            for g in &spot.group {
                perms.extend(g.hands.iter().flatten().map(|&i| i as u16));
            }
        }
        Ok(Self {
            #[cfg(test)]
            origins,
            nodes,
            levels,
            deals,
            work,
            jobs,
            prices,
            chip_unit,
            locks,
            cards,
            lookup,
            neighbors,
            ranks,
            order,
            mirrors,
            perms,
        })
    }
}
