//! Size the single CUDA allocation from the *unexpanded* betting tree.
//! No CUDA calls, device allocations or expanded work lists in the estimate.
//! Keep this available in CPU builds too, for the Setup estimate.

use super::{payoff::Prizes, tree::Kind, Mw4Solver, Mw4Spot, NP};
use crate::{Algorithm, Storage};

/// Same layout as Node in kernels.cu. All offsets are in elements.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(super) struct Item {
    pub reach: [u32; NP],
    pub offset: u32,
    pub block: u32,
    pub board: u32,
    pub first: u32,
    pub count: u32,
    pub kind: u32,
    pub live: u32,
    pub price: u32,
    pub lock: u32,
    pub empty: u32,
    pub cost: f32,
    pub denom: f32,
}

#[derive(Default, Debug)]
pub(super) struct Counts {
    pub nodes: u64,
    pub deals: u64,
    pub prices: u64,
    pub work: u64,
}

// Each topology terminal has just one table, shared across every runout.
// Fold: four prices. Chips: net base, returned chips, layers and eligibility.
// ICM: winning mask or all possible 2-bit-per-seat order keys.
pub(super) fn price_len(spot: &Mw4Spot, idx: usize) -> u64 {
    match &spot.payoffs.tables[idx].as_ref().unwrap().prizes {
        None => 16,
        Some(_) if spot.tree.nodes[idx].kind == Kind::Fold => 4,
        Some(Prizes::Winners(_)) => 16 * 4,
        Some(Prizes::Ordered(_)) => 256 * 4,
    }
}

#[cfg(feature = "card")]
pub(super) fn skip_checks(spot: &Mw4Spot, mut idx: usize) -> usize {
    while let [(_, child)] = spot.tree.nodes[idx].actions.as_slice() {
        idx = *child;
    }
    idx
}

impl Counts {
    fn new(spot: &Mw4Spot, iso: bool) -> Self {
        let mut runs = [0; 3];
        let mut deals = [0; 3];
        for (i, b) in spot.boards.iter().enumerate() {
            if !iso || b.canonical.0 == i {
                let depth = b.dealt.len();
                runs[depth] += 1;
                deals[depth] += b.next.len() as u64;
            }
        }
        let cash = spot.config.tree.icm.is_none();
        let mut counts = Self::default();
        // A consecutive pair of chance nodes has one parent at the flop
        // and one showdown child. Count its unordered deals separately.
        let mut skip = None;
        let mut unordered = None;
        for (idx, n) in spot.tree.nodes.iter().enumerate() {
            if skip == Some(idx) || n.actions.len() == 1 {
                continue;
            }
            let depth = n.street as usize + 3 - spot.board.len();
            let copies = if let Some((id, len)) = unordered.filter(|&(id, _)| id == idx) {
                debug_assert_eq!(id, idx);
                len
            } else {
                runs[depth]
            };
            counts.nodes += copies;
            match n.kind {
                Kind::Chance(child) => {
                    if let Kind::Chance(river) = spot.tree.nodes[child].kind {
                        let (pairs, _) = spot.deals(0, true);
                        counts.deals += pairs.len() as u64;
                        let len = pairs
                            .iter()
                            .enumerate()
                            .filter(|(i, d)| !iso || d.rep == *i)
                            .count();
                        skip = Some(child);
                        unordered = Some((river, len as u64));
                    } else {
                        counts.deals += deals[depth];
                    }
                }
                Kind::Action(_) => {
                    // One mass row at this decision for its actor.
                    if cash {
                        counts.work += copies;
                    }
                }
                Kind::Fold | Kind::Showdown => {
                    counts.prices += price_len(spot, idx);
                    // A folded player in cash receives zero gross, but a
                    // tournament player still cares who takes the pot.
                    counts.work += copies
                        * if cash {
                            n.live.count_ones() as u64
                        } else {
                            NP as u64
                        };
                }
            }
        }
        counts
    }
}

// Byte offsets in one aligned allocation. Using this layout for both the
// estimate and the upload includes padding and avoids many tiny allocations.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub(super) struct Offsets {
    pub nodes: u64,
    pub deals: u64,
    pub work: u64,
    pub prices: u64,
    pub cards: u64,
    pub lookup: u64,
    pub neighbors: u64,
    pub conflicts: u64,
    pub triangles: u64,
    pub incident: u64,
    pub links: u64,
    pub groups: u64,
    pub ranks: u64,
    pub order: u64,
    pub mirrors: u64,
    pub perms: u64,
    pub inv_mass: u64,
    pub locks: u64,
    pub reaches: u64,
    pub values: u64,
    pub partials: u64,
    pub regrets: u64,
    pub sums: u64,
    pub pred: u64,
    pub r_scale: u64,
    pub s_scale: u64,
    pub p_scale: u64,
}

fn uses_masks(spot: &Mw4Spot) -> bool {
    let width = if spot.config.tree.icm.is_some() {
        64
    } else {
        32
    };
    spot.hands.iter().all(|h| h.len() <= width)
}

// The pivot pass owns one temporary row per block. Each row has
// (prize, compatible mass, reference mass) for every hero hand. All
// tournament showdowns reuse these rows on a single stream.
pub(super) const PIVOTS: u32 = 768;
pub(super) const GROUP_HANDS: u32 = 128;
// Per-hand cuts win on narrower ranges. Above this crossover, share a
// blocker table across all opponent hands of one rank. The launch, tie
// flags and allocation must make the same choice.
pub(super) const PIVOT_HANDS: usize = 320;
// The zero slot follows three tiles of 128 in PivotPairs, even when
// the last tile isn't full.
#[cfg(any(test, feature = "card"))]
const NO_EDGE: usize = 384;
#[cfg(any(test, feature = "card"))]
const _: () = assert!(PIVOT_HANDS <= NO_EDGE);

pub(super) fn partial_bytes(spot: &Mw4Spot) -> u64 {
    let width = spot.hands.iter().map(Vec::len).max().unwrap() as u64;
    if spot.config.tree.icm.is_some() && width > 64 {
        (u64::from(PIVOTS) * width * 12).next_multiple_of(8)
    } else {
        0
    }
}

// Runouts amortize cash pair tables at smaller widths. Both the
// estimate and the device plan use this same dispatch rule.
pub(super) fn share_pairs(spot: &Mw4Spot) -> bool {
    let min = if spot.board.len() == 5 { 80 } else { 33 };
    if spot.config.tree.icm.is_some() {
        // Tournament showdowns need the rank order above 64 hands.
        // Folds at these widths also use the shared pair tables.
        partial_bytes(spot) != 0
    } else {
        spot.hands.iter().any(|h| h.len() >= min)
    }
}

// For short ranges a hand's conflicts with one seat fit in one word.
// Build these after the budget check, never during an estimate.
#[cfg(any(test, feature = "card"))]
pub(super) fn conflicts(spot: &Mw4Spot) -> Vec<u64> {
    let hands = &spot.hands;
    if !uses_masks(spot) {
        return Vec::new();
    }
    let mut result = Vec::with_capacity(hands.iter().map(Vec::len).sum::<usize>() * NP);
    for seat in hands {
        let mut cards = [0u64; 52];
        for (i, h) in seat.iter().enumerate() {
            cards[h.c1 as usize] |= 1 << i;
            cards[h.c2 as usize] |= 1 << i;
        }
        for h in hands.iter().flatten() {
            result.push(cards[h.c1 as usize] | cards[h.c2 as usize]);
        }
    }
    result
}

fn neighbors_of(spot: &Mw4Spot) -> [[u64; 52]; NP] {
    spot.hands.each_ref().map(|hands| {
        let mut adj = [0u64; 52];
        for h in hands {
            adj[h.c1 as usize] |= 1 << h.c2;
            adj[h.c2 as usize] |= 1 << h.c1;
        }
        adj
    })
}

// A three-way card conflict either has a common card, or is a
// triangle (ab, ac, bc). The latter depends only on the private hand
// lists. Count the bits here so even the estimate needs no table.
fn triangles(spot: &Mw4Spot, mut visit: impl FnMut(usize, usize, usize, usize, u64)) {
    let graph = neighbors_of(spot);
    for p in 0..NP {
        let (x, y, z) = ((p + 1) % NP, (p + 2) % NP, (p + 3) % NP);
        for (i, h) in spot.hands[x].iter().enumerate() {
            for (a, b) in [(h.c1, h.c2), (h.c2, h.c1)] {
                let (a, b) = (a as usize, b as usize);
                visit(p, i, a, b, graph[y][a] & graph[z][b]);
            }
        }
    }
}

fn edge_count(spot: &Mw4Spot) -> u64 {
    if spot.hands.iter().all(|hs| hs.len() <= 32) {
        return 0;
    }
    let mut count = NP as u64 + 1;
    triangles(spot, |_, _, _, _, bits| {
        count += u64::from(bits.count_ones())
    });
    count
}

// Prefixes point at each traverser's contiguous triangle list. Incidence
// lists are transposed, so adjacent card lanes load adjacent indices.
#[cfg(any(test, feature = "card"))]
pub(super) fn edge_tables(spot: &Mw4Spot, lookup: &[u16]) -> (Vec<u64>, Vec<u16>) {
    if spot.hands.iter().all(|hs| hs.len() <= 32) {
        return (Vec::new(), Vec::new());
    }
    let mut edges = vec![0; NP + 1];
    let mut next = 0;
    triangles(spot, |p, i, a, b, mut bits| {
        while next <= p {
            edges[next] = edges.len() as u64;
            next += 1;
        }
        while bits != 0 {
            let c = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let y = lookup[(((p + 2) % NP) * 52 + a) * 52 + c];
            let z = lookup[(((p + 3) % NP) * 52 + b) * 52 + c];
            edges.push(i as u64 | (u64::from(y) << 16) | (u64::from(z) << 32));
        }
    });
    let end = edges.len() as u64;
    edges[next..=NP].fill(end);
    let mut incident = vec![0u16; NP * 52 * 52];
    for (col, row) in lookup.as_chunks::<52>().0.iter().enumerate() {
        let mut n = 0;
        for &idx in row {
            if idx != u16::MAX {
                n += 1;
                incident[n * NP * 52 + col] = idx;
            }
        }
        incident[col] = n as u16;
    }
    (edges, incident)
}

// Two ranges X,Y give the cross term sum_c X(ac)Y(bc) + X(bc)Y(ac).
// Upload the participating index pairs in columns of 32. Consecutive
// lanes then read consecutive words even when row lengths differ. A
// tournament pivot only needs the rows ab that hero can hold. Cash
// tables can be queried with any pair ab (including a pair of blockers).
// Pad one unordered seat pair to 42 whole warps. Widen neither
// the descriptor nor the tables in shared memory on the device.
const CASH_STRIDE: usize = 1326usize.next_multiple_of(32);
const CROSS_ROWS: usize = 6 * CASH_STRIDE;
const INCIDENCE: usize = NP * NP * 52 * 52;

fn link_rows(
    spot: &Mw4Spot,
    mut visit: impl FnMut(usize, usize, usize, usize, usize, [u64; 2]),
) -> usize {
    let width = spot.hands.iter().map(Vec::len).max().unwrap();
    let tournament = spot.config.tree.icm.is_some();
    let enabled = if tournament {
        (65..=PIVOT_HANDS).contains(&width)
    } else {
        share_pairs(spot) && width <= 640
    };
    if !enabled {
        return 0;
    }
    let graph = neighbors_of(spot);
    let terms = |r: usize, s: usize, a: usize, b: usize| {
        [graph[r][a] & graph[s][b], graph[r][b] & graph[s][a]]
    };
    if tournament {
        let total: usize = spot.hands.iter().map(Vec::len).sum();
        for q in 0..NP {
            let mut j = q * total;
            for (p, hs) in spot.hands.iter().enumerate() {
                if q == p {
                    j += hs.len();
                    continue;
                }
                let mut r = (q + 1) % NP;
                if p == r {
                    r = (r + 1) % NP;
                }
                let s = 6 - p - q - r;
                for h in hs {
                    let (a, b) = (h.c1 as usize, h.c2 as usize);
                    visit(j, r, s, a, b, terms(r, s, a, b));
                    j += 1;
                }
            }
        }
        INCIDENCE + 2 * NP * total
    } else {
        let mut rows = Vec::with_capacity(1326);
        let mut offset = 0;
        for y in 1..NP {
            for x in 0..y {
                rows.clear();
                for a in 1..52 {
                    for b in 0..a {
                        rows.push((a, b, terms(x, y, a, b)));
                    }
                }
                // A warp runs until the longest dot product is done.
                // Keep similar lengths together, even on sparse ranges.
                rows.sort_unstable_by_key(|(_, _, [ab, ba])| {
                    std::cmp::Reverse(ab.count_ones() + ba.count_ones())
                });
                for (j, &(a, b, values)) in rows.iter().enumerate() {
                    visit(offset + j, x, y, a, b, values);
                }
                offset += CASH_STRIDE;
            }
        }
        2 * CROSS_ROWS
    }
}

fn link_words(spot: &Mw4Spot) -> u64 {
    let mut last = 0;
    let mut rows = 0;
    let mut words = 0;
    let meta = link_rows(spot, |j, _, _, _, _, terms| {
        if j / 32 != last {
            words += 32 * rows;
            last = j / 32;
            rows = 0;
        }
        rows = rows.max(terms[0].count_ones() + terms[1].count_ones());
    });
    meta.next_multiple_of(32) as u64 + u64::from(words + rows * 32)
}

#[cfg(any(test, feature = "card"))]
pub(super) fn links(spot: &Mw4Spot, lookup: &[u16], total: u32) -> Vec<u32> {
    let words = link_words(spot) as usize;
    if words == 0 {
        return Vec::new();
    }
    let tournament = spot.config.tree.icm.is_some();
    let mut out = vec![0; words];
    let at = |p: usize, a: usize, b: usize| u32::from(lookup[(52 * p + a) * 52 + b]);
    let index = |p, a, b| at(p, a, b).min(NO_EDGE as u32);
    if tournament {
        for r in 0..NP {
            for s in 0..NP {
                if s == r {
                    continue;
                }
                for a in 0..52 {
                    let col = ((NP * r + s) * 52) * 52 + a;
                    let mut k = 0;
                    for b in 0..52 {
                        let i = index(r, a, b);
                        if i == NO_EDGE as u32 {
                            continue;
                        }
                        k += 1;
                        out[col + 52 * k] = i | (index(s, a, b) << 10) | ((b as u32) << 20);
                    }
                    out[col] = k as u32;
                }
            }
        }
    }
    let meta = NP * total as usize;
    let mut offset = if tournament {
        INCIDENCE + 2 * meta
    } else {
        2 * CROSS_ROWS
    }
    .next_multiple_of(32);
    let mut last = 0;
    let mut rows = 0;
    link_rows(spot, |j, x, y, a, b, terms| {
        if j / 32 != last {
            offset += 32 * rows;
            last = j / 32;
            rows = 0;
        }
        let begin = offset + j % 32;
        let mut count = 0;
        for ((u, v), mut adj) in [(a, b), (b, a)].into_iter().zip(terms) {
            while adj != 0 {
                let c = adj.trailing_zeros() as usize;
                adj &= adj - 1;
                out[begin + count * 32] = at(x, u, c) | (at(y, v, c) << 16);
                count += 1;
            }
        }
        if tournament {
            out[INCIDENCE + j] = index(x, a, b) | (index(y, a, b) << 10) | ((count as u32) << 20);
            out[INCIDENCE + j + meta] = begin as u32;
        } else {
            out[j] = begin as u32 | ((count as u32) << 24);
            // Ten bits per edge, twelve for the destination in the
            // dense triangle. 1023 is missing (at most 640 hands).
            let k = (a * (a - 1) / 2 + b) as u32;
            out[j + CROSS_ROWS] = at(x, a, b).min(1023) | (at(y, a, b).min(1023) << 10) | (k << 20);
        }
        rows = rows.max(count);
    });
    debug_assert_eq!(offset + rows * 32, words);
    out
}

#[cfg(feature = "card")]
pub(super) fn rank_groups(
    spot: &Mw4Spot,
    ranks: &[u32],
    base: [u32; NP],
    total: u32,
) -> (Vec<u32>, [u32; NP]) {
    let mut groups = vec![0u32; 2 * ranks.len()];
    let mut counts = [0u32; NP];
    let mut order = Vec::new();
    for b in 0..spot.boards.len() {
        for p in 0..NP {
            let from = b * total as usize + base[p] as usize;
            let n = spot.hands[p].len();
            let row = &ranks[from..from + n];
            order.clear();
            order.extend(0..n);
            order.sort_unstable_by_key(|&i| (row[i], i));
            let out = &mut groups[from * 2..(from + n) * 2];
            let mut k = 0;
            let mut j = 0;
            while j < n {
                let first = j;
                while j < n && row[order[j]] == row[order[first]] {
                    out[n + j] = order[j] as u32;
                    j += 1;
                }
                out[k] = first as u32 | ((j as u32) << 16);
                k += 1;
            }
            counts[p] = counts[p].max(k as u32);
        }
    }
    (groups, counts)
}

pub(super) struct Layout {
    #[cfg(feature = "card")]
    pub counts: Counts,
    #[cfg(feature = "card")]
    pub at: Offsets,
    pub bytes: u64,
}

impl Layout {
    pub fn new(spot: &Mw4Spot, storage: Storage, algo: Algorithm, iso: bool, locks: u64) -> Self {
        // A trivial group has no twins or nonidentity hand mappings.
        let iso = iso && spot.group.len() > 1;
        let counts = Counts::new(spot, iso);
        let hands = spot.hands.each_ref().map(|x| x.len() as u64);
        let total: u64 = hands.iter().sum();
        let boards = total * spot.boards.len() as u64;
        let entries = spot.tree.entries;
        let data = entries * if storage == Storage::F32 { 4 } else { 2 };
        let scales = if storage == Storage::Compressed {
            4 * u64::from(spot.tree.blocks)
        } else {
            0
        };
        let pcfr = u64::from(algo == Algorithm::PcfrPlus);
        let edges = edge_count(spot);
        let mut bytes = 0u64;
        let mut reserve = |n: u64| {
            let at = bytes;
            bytes = bytes.saturating_add(n).saturating_add(7) & !7;
            at
        };
        let at = Offsets {
            nodes: reserve(counts.nodes.saturating_mul(size_of::<Item>() as u64)),
            deals: reserve(counts.deals * 8),
            work: reserve(counts.work * 4),
            prices: reserve(counts.prices * 4),
            cards: reserve(total * 4),
            lookup: reserve(4 * 52 * 52 * 2),
            neighbors: reserve(4 * 52 * 8),
            conflicts: reserve(if uses_masks(spot) {
                total * NP as u64 * 8
            } else {
                0
            }),
            triangles: reserve(edges * 8),
            incident: reserve(if edges > 0 { 4 * 52 * 52 * 2 } else { 0 }),
            links: reserve(4 * link_words(spot)),
            groups: reserve(
                if spot.config.tree.icm.is_none()
                    && *hands.iter().max().unwrap() >= u64::from(GROUP_HANDS)
                {
                    8 * boards
                } else {
                    0
                },
            ),
            ranks: reserve(boards * 4),
            order: reserve(if share_pairs(spot) { boards * 2 } else { 0 }),
            mirrors: reserve(if iso { boards * 2 } else { 0 }),
            perms: reserve(if iso {
                total * spot.group.len() as u64 * 2
            } else {
                0
            }),
            inv_mass: reserve(total * 4),
            locks: reserve(locks * 4),
            reaches: reserve((entries + total).saturating_mul(4)),
            // Average profile and best response share one sweep.
            values: reserve(
                counts
                    .nodes
                    .saturating_mul(8 * *hands.iter().max().unwrap()),
            ),
            partials: reserve(partial_bytes(spot)),
            regrets: reserve(data),
            sums: reserve(data),
            pred: reserve(data * pcfr),
            r_scale: reserve(scales),
            s_scale: reserve(scales),
            p_scale: reserve(scales * pcfr),
        };
        #[cfg(not(feature = "card"))]
        let _ = at;
        Self {
            #[cfg(feature = "card")]
            counts,
            #[cfg(feature = "card")]
            at,
            bytes,
        }
    }

    pub fn of(s: &Mw4Solver, algo: Algorithm) -> Self {
        let locks = s.locks.values().map(|v| v.len() as u64).sum();
        Self::new(&s.spot, s.storage, algo, s.uses_isomorphism(), locks)
    }
}

/// Exact CUDA allocation for a new four-player solve (suit reduction on).
/// Excludes the driver/module reserve, which is deducted from free memory.
pub fn gpu_bytes(spot: &Mw4Spot, storage: Storage, algo: Algorithm) -> u64 {
    Layout::new(spot, storage, algo, true, 0).bytes
}

/// Includes any locks and the actual isomorphism mode of a live solver.
pub fn solver_gpu_bytes(s: &Mw4Solver, algo: Algorithm) -> u64 {
    Layout::of(s, algo).bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multiway4::{Mw4SpotConfig, Mw4TreeConfig};

    #[test]
    fn exact_graph_and_memory_quote_without_a_driver() {
        let cfg = Mw4SpotConfig::new(
            "Ks9d4c2h8d",
            ["AA,76s,JJ", "QQ,JTs,AA", "JJ,87s,AA", "TT,65s,AA"],
            Mw4TreeConfig::uniform(20., 10., &crate::parse_sizes("a").unwrap(), &[]),
        );
        let spot = Mw4Spot::new(cfg).unwrap();
        let graph = conflicts(&spot);
        let total = spot.hands.iter().map(Vec::len).sum::<usize>();
        for p in 0..NP {
            for (i, h) in spot.hands.iter().flatten().enumerate() {
                let mask = graph[p * total + i];
                for (j, other) in spot.hands[p].iter().enumerate() {
                    assert_eq!((mask >> j) & 1 != 0, h.mask & other.mask != 0);
                }
            }
        }
        let bytes = |storage, algo| gpu_bytes(&spot, storage, algo);
        assert!(bytes(Storage::F32, Algorithm::Dcfr) > bytes(Storage::Compressed, Algorithm::Dcfr));
        assert!(bytes(Storage::F32, Algorithm::PcfrPlus) > bytes(Storage::F32, Algorithm::Dcfr));
    }
    fn indices(spot: &Mw4Spot) -> Vec<u16> {
        let mut lookup = vec![u16::MAX; 4 * 52 * 52];
        for (p, hs) in spot.hands.iter().enumerate() {
            for (i, h) in hs.iter().enumerate() {
                for (a, b) in [(h.c1, h.c2), (h.c2, h.c1)] {
                    lookup[(p * 52 + a as usize) * 52 + b as usize] = i as u16;
                }
            }
        }
        lookup
    }

    #[test]
    fn packed_cross_terms_cover_each_shared_card_once() {
        let cfg = Mw4SpotConfig::new(
            "Ks9d4c2h8d",
            [
                "22+,AK,AQ,ATs",
                "44+,AJ,AT,A9s",
                "55+,AK,AQ,KQ",
                "66+,AT+,KJ,QJ",
            ],
            Mw4TreeConfig::uniform(20., 10., &crate::parse_sizes("a").unwrap(), &[]),
        );
        let spot = Mw4Spot::new(cfg).unwrap();
        let data = links(&spot, &indices(&spot), 0);
        assert_eq!(data.len() as u64, link_words(&spot));
        // Build an independent list by checking every pair of actual
        // hands. If they share exactly one card, the symmetric difference
        // gives the two endpoints of their row in the cross table.
        let mut row = 0;
        for y in 1..NP {
            for x in 0..y {
                let mut expected = vec![vec![]; 1326];
                for (i, u) in spot.hands[x].iter().enumerate() {
                    for (j, v) in spot.hands[y].iter().enumerate() {
                        if (u.mask & v.mask).count_ones() != 1 {
                            continue;
                        }
                        let mask = u.mask ^ v.mask;
                        let a = 63 - mask.leading_zeros() as usize;
                        let b = mask.trailing_zeros() as usize;
                        expected[a * (a - 1) / 2 + b].push((i, j));
                    }
                }
                let mut seen = [false; 1326];
                for k in row..row + 1326 {
                    let meta = data[k] as usize;
                    let dest = (data[k + CROSS_ROWS] >> 20) as usize;
                    assert!(!std::mem::replace(&mut seen[dest], true));
                    let mut actual = (0..meta >> 24)
                        .map(|i| {
                            let pair = data[(meta & 0xffffff) + 32 * i] as usize;
                            (pair & 65535, pair >> 16)
                        })
                        .collect::<Vec<_>>();
                    actual.sort_unstable();
                    assert_eq!(actual, expected[dest]);
                }
                assert!(seen.into_iter().all(|v| v));
                row += CASH_STRIDE;
            }
        }
        assert_eq!(row, CROSS_ROWS);
    }

    #[test]
    fn tournament_links_match_direct_removal_for_every_pivot_and_hero() {
        let mut cfg = Mw4SpotConfig::new(
            "Ks9d4c2h8d",
            [
                "22+,AK,AQ,ATs",
                "44+,AJ,AT,A9s",
                "55+,AK,AQ,KQ",
                "66+,AT+,KJ,QJ",
            ],
            Mw4TreeConfig::uniform(20., 10., &crate::parse_sizes("a").unwrap(), &[]),
        );
        cfg.tree.icm = Some(crate::icm::postflop::PostflopIcm {
            before_hand: None,
            payouts: vec![3., 2., 1.],
            others: vec![],
            behind: None,
            field_groups: vec![],
            bounties: None,
        });
        let spot = Mw4Spot::new(cfg).unwrap();
        let hands = &spot.hands;
        let total: usize = hands.iter().map(Vec::len).sum();
        let data = links(&spot, &indices(&spot), total as u32);
        assert_eq!(data.len() as u64, link_words(&spot));
        let find = |p: usize, mask| {
            hands[p]
                .iter()
                .position(|h| h.mask == mask)
                .unwrap_or(NO_EDGE)
        };
        for (r, range) in hands.iter().enumerate() {
            for s in 0..NP {
                if r == s {
                    continue;
                }
                for a in 0..52 {
                    let col = (r * NP + s) * 52 * 52 + a;
                    let mut actual = Vec::new();
                    for k in 1..=data[col] as usize {
                        let term = data[col + 52 * k] as usize;
                        let i = term & 1023;
                        let mask = range[i].mask;
                        assert_eq!(find(s, mask), (term >> 10) & 1023);
                        assert_eq!(mask, (1 << a) | (1 << (term >> 20)));
                        actual.push(i);
                    }
                    actual.sort_unstable();
                    let expected: Vec<_> = range
                        .iter()
                        .enumerate()
                        .filter_map(|(i, h)| (h.mask & (1 << a) != 0).then_some(i))
                        .collect();
                    assert_eq!(actual, expected);
                }
            }
        }
        for q in 0..NP {
            let mut j = INCIDENCE + q * total;
            for (p, heroes) in hands.iter().enumerate() {
                if p == q {
                    j += heroes.len();
                    continue;
                }
                let mut other = (1..NP).map(|k| (q + k) % NP).filter(|&i| i != p);
                let (r, s) = (other.next().unwrap(), other.next().unwrap());
                for hero in heroes {
                    let desc = data[j] as usize;
                    assert_eq!(desc & 1023, find(r, hero.mask));
                    assert_eq!((desc >> 10) & 1023, find(s, hero.mask));
                    let offset = data[j + NP * total] as usize;
                    let mut actual: Vec<_> =
                        (0..desc >> 20).map(|k| data[offset + 32 * k]).collect();
                    actual.sort_unstable();
                    let mut expected = Vec::new();
                    for (b, y) in hands[s].iter().enumerate() {
                        for (a, x) in hands[r].iter().enumerate() {
                            if x.mask ^ y.mask == hero.mask {
                                expected.push(a as u32 | ((b as u32) << 16));
                            }
                        }
                    }
                    assert_eq!(actual, expected);
                    j += 1;
                }
            }
        }
    }

    #[test]
    fn precomputed_blockers_match_direct_card_intersections() {
        let cfg = Mw4SpotConfig::new(
            "Ks9d4c2h8d",
            [
                "AA,QQ,JJ,TT,77,66,AQs",
                "QQ,AQs,QJs,55",
                "AJs,JJ,77",
                "AQs,QJs,TT,ATs",
            ],
            Mw4TreeConfig::uniform(20., 10., &crate::parse_sizes("a").unwrap(), &[]),
        );
        let spot = Mw4Spot::new(cfg).unwrap();
        let lookup = indices(&spot);
        let (edges, incident) = edge_tables(&spot, &lookup);
        assert!(edges.len() > NP + 1);
        assert_eq!(edge_count(&spot) as usize, edges.len());
        for p in 0..NP {
            for card in 0..52 {
                let col = p * 52 + card;
                let mut actual: Vec<_> = (1..=incident[col] as usize)
                    .map(|k| incident[k * NP * 52 + col] as usize)
                    .collect();
                actual.sort_unstable();
                let expected: Vec<_> = spot.hands[p]
                    .iter()
                    .enumerate()
                    .filter(|(_, h)| h.mask & (1 << card) != 0)
                    .map(|(i, _)| i)
                    .collect();
                assert_eq!(actual, expected);
            }
            let mut actual = edges[edges[p] as usize..edges[p + 1] as usize].to_vec();
            actual.sort_unstable();
            let mut expected = Vec::new();
            for (i, a) in spot.hands[(p + 1) % NP].iter().enumerate() {
                for (j, b) in spot.hands[(p + 2) % NP].iter().enumerate() {
                    for (k, c) in spot.hands[(p + 3) % NP].iter().enumerate() {
                        if a.mask & b.mask != 0
                            && b.mask & c.mask != 0
                            && c.mask & a.mask != 0
                            && a.mask & b.mask & c.mask == 0
                        {
                            expected.push(i as u64 | (j as u64) << 16 | (k as u64) << 32);
                        }
                    }
                }
            }
            expected.sort_unstable();
            assert_eq!(actual, expected);
        }
    }
}
