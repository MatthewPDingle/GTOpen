//! CPU-side restructuring of a Spot's tree into level-ordered flat arrays for
//! level-synchronous GPU traversal.
//!
//! Levels are node depths (every edge, action or chance, adds one). The GPU
//! processes one level at a time: a down sweep propagating reach vectors from
//! parents to children, then an up sweep accumulating counterfactual values
//! from children to parents and applying regret/strategy updates.
//!
//! Reach buffers use the "owner" trick: an action edge only changes the
//! actor's reach, so the child reads the other player's reach from the
//! nearest ancestor that wrote it (`reach_src`), halving down-sweep traffic.
//!
//! Suit isomorphism: with `use_iso`, only orbit-representative chance
//! branches enter the work lists. Each chance node carries a card table
//! (card, representative child, suit-perm index) so the up sweep can
//! synthesize non-representative branches by hand-index permutation,
//! mirroring the CPU's `chance_node` exactly. Without isomorphism the same
//! tables degenerate to identity orbits.

use rayon::prelude::*;

use crate::{
    clusters::{Branch, CardGroups, Clusters, Rivers},
    game::{Dealt, RiverBoardEval, Spot},
    tree::{KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, NO_DATA, SENTINEL},
};

/// How a solve in small numbers keeps the river's action nodes. Flop and turn
/// nodes are always i16 regrets and u16 strategy sums (the host's compressed
/// store as it is), reaches always u16.
///
/// To about 0.3% of the pot all of them take the rounds f32 takes. Below
/// that, any of them can need more on some spots: to 0.1%, i16 took 310
/// rounds on Td9d6h where f32 took 210 and i8 220, and none took more on
/// Ks7h2d. How far i8 gets is the least sure: after 300 rounds of
/// `small_numbers_converge` it is about three times as far off as f32.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RiverMode {
    /// i16 regrets, u16 strategy sums, as on the flop and turn.
    Exact16,
    /// Square-root scaled i8 regrets, u16 strategy sums.
    I8RegretU16Strat,
    /// Square-root scaled i8 regrets and u8 strategy sums.
    CompactU8Sqrt,
}

impl RiverMode {
    /// All of them, the most precise first.
    pub const ALL: [Self; 3] = [Self::Exact16, Self::I8RegretU16Strat, Self::CompactU8Sqrt];

    /// River nodes have numbers of their own, apart from the 16-bit ones.
    pub fn is_compact(self) -> bool {
        self != Self::Exact16
    }

    /// Bytes of a compact river's regret (`which` 0) or strategy sum (1).
    pub fn river_bytes(self, which: usize) -> usize {
        if which == 1 && self == Self::I8RegretU16Strat {
            2
        } else {
            1
        }
    }

    pub fn kernel_code(self) -> i32 {
        match self {
            Self::Exact16 => 0,
            Self::CompactU8Sqrt => 1,
            Self::I8RegretU16Strat => 2,
        }
    }
}

/// What a plan for small numbers has besides the normal plan.
#[derive(Clone, Debug)]
pub struct SmallPlan {
    pub river: RiverMode,
    /// River numbers per player in the river's own part of the arenas.
    pub river_elements: [usize; 2],
    pub node_street: Vec<u8>,
}

/// Plan layout options (see [`GpuPlan::build_with`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct PlanOptions {
    /// Give terminal (fold / showdown) nodes slots in the per-level parity
    /// scratch instead of one resident slot each. Terminal values then live
    /// only until their parent level consumes them, so an evaluation that
    /// reuses them (mode 1 after mode 0 under rake, "trust the read") must
    /// recompute them; `GpuSolver` does so whenever the plan has this set.
    pub terminal_scratch: bool,
    /// Plan for small-number arenas; None is the normal f32 plan.
    pub small: Option<RiverMode>,
    /// Solve one card of each group of similar turn and river cards (a first
    /// pass, `first_pass.rs`); None: every card.
    pub clusters: Option<Clusters>,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct LevelSpan {
    pub start: u32,
    pub count: u32,
}

/// Work-list spans of one level of one sweep.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct LevelSpans {
    pub action: LevelSpan,
    /// Chance edges whose parent is at this level (`chance_parents/children/cards`).
    pub edge: LevelSpan,
    /// Chance nodes (`chance_nodes`).
    pub chance: LevelSpan,
    pub fold: LevelSpan,
    pub show: LevelSpan,
}

/// One level-synchronous sweep: the whole tree (resident plan), or in a
/// grouped plan the root part or one group of first-layer subtrees. A group
/// is entered through its `entry` chance edges (parents in the root part).
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct SweepSpans {
    pub levels: Vec<LevelSpans>,
    pub entry: LevelSpan,
}

pub struct GpuPlan {
    pub num_levels: usize,
    pub nh: [usize; 2],
    pub nh_max: usize,
    pub num_nodes: usize,
    /// Whether orbit folding is active (use_iso && >1 suit perm).
    pub iso_active: bool,

    // Level-ordered work lists (flat arrays + one span per level).
    pub action_nodes: Vec<u32>,
    pub action_spans: Vec<LevelSpan>,
    pub chance_parents: Vec<u32>,
    pub chance_children: Vec<u32>,
    pub chance_cards: Vec<u32>,
    pub chance_spans: Vec<LevelSpan>,
    pub chance_nodes: Vec<u32>,
    pub chance_node_spans: Vec<LevelSpan>,
    pub fold_nodes: Vec<u32>,
    pub fold_spans: Vec<LevelSpan>,
    pub show_nodes: Vec<u32>,
    pub show_spans: Vec<LevelSpan>,

    // Per-chance-node card tables: span [cc_start[n], cc_start[n]+cc_count[n])
    // into the cc_* arrays.
    pub cc_start: Vec<u32>,
    pub cc_count: Vec<u32>,
    pub cc_card: Vec<u32>,
    /// Representative child traversed for this card's orbit.
    pub cc_child: Vec<u32>,
    /// suit_perms index mapping this card onto its representative.
    pub cc_perm: Vec<u32>,
    /// hand_perm[p] flattened: perm k occupies [k*nh_p, (k+1)*nh_p).
    pub hand_perm_flat: [Vec<u32>; 2],

    // Per-node arrays (length num_nodes).
    pub node_player: Vec<i32>,
    pub node_na: Vec<i32>,
    /// Arena offsets; compact plans use u64::MAX for inactive action nodes.
    /// River nodes of a compact river ([`RiverMode::is_compact`]) count in
    /// the river's own part, not in `arena_elements`.
    pub node_data_off: Vec<u64>,
    pub arena_elements: [usize; 2],
    pub small: Option<SmallPlan>,
    /// With `clusters`: the turn and river branches left out of the plan, and
    /// the branch each of them learns from.
    pub(crate) turn_branches: Vec<Branch>,
    pub(crate) river_branches: Vec<Branch>,
    pub(crate) cluster_rivers: Option<Rivers>,
    pub node_children_start: Vec<u32>,
    pub node_twin: Vec<f32>,
    pub node_tlose: Vec<f32>,
    pub node_ttie: Vec<f32>,
    /// Offset of player 1's terminal payoffs in node_twin/tlose/ttie: 0
    /// when both players share the chip payoffs, the node count under ICM.
    pub payoff_stride: usize,
    /// Chance nodes: 1 / (46 - street).
    pub node_cdiv: Vec<f32>,
    /// Showdown nodes: dense river slot; -1 elsewhere.
    pub node_river_slot: Vec<i32>,
    /// reach_src[p][n] = node whose reach buffer holds n's reach for player p.
    pub reach_src: [Vec<u32>; 2],
    /// Dense physical reach slots, sharing storage exactly when owners match.
    pub reach_slot: [Vec<u32>; 2],
    pub reach_blocks: [usize; 2],
    /// CFV slots: persistent terminals plus alternating-level action/chance scratch
    /// (with `terminal_scratch`, terminals share the scratch too).
    /// Unvisited nodes have no allocation.
    pub cfv_slot: Vec<u32>,
    pub cfv_blocks: usize,
    /// Terminal cfvs live in the per-level scratch (`PlanOptions::terminal_scratch`).
    pub terminal_scratch: bool,
    /// Length of the tree's child-slot array (uploaded as is).
    pub children_len: usize,
    /// Sweeps in traversal order. Resident plans: one sweep over the whole
    /// tree, whose levels are the per-level spans above. Grouped plans
    /// (`regroup`): the root part, then one sweep per group; the per-level
    /// span vectors above are empty there.
    pub sweeps: Vec<SweepSpans>,
    /// First-layer card groups of a grouped plan, in sweep order (empty when
    /// resident).
    pub groups: Vec<Vec<u8>>,

    // Per-hand arrays.
    pub hand_c1: [Vec<u32>; 2],
    pub hand_c2: [Vec<u32>; 2],
    pub hand_mask: [Vec<u64>; 2],
    pub same_combo: [Vec<u32>; 2],
    pub weights: [Vec<f32>; 2],

    // Flattened river evaluation tables, indexed by dense slot.
    pub num_slots: usize,
    pub riv_off: [Vec<u32>; 2],
    pub riv_cnt: [Vec<u32>; 2],
    pub riv_sorted_idx: [Vec<u32>; 2],
    pub riv_sorted_str: [Vec<u32>; 2],
    /// Opponent sorted-list boundaries for each entry in riv_sorted_idx[p]:
    /// `lower | (upper << 16)` where `lower` is the first opponent hand with
    /// strength >= ours and `upper` is the first with strength > ours.
    pub riv_rank_bounds: [Vec<u32>; 2],
    /// Per-card opponent boundaries packed as `l1 | (u1 << 8) | (l2 << 16) | (u2 << 24)`:
    /// for each of our two cards (c1, c2), the count of opponent combos holding
    /// that card with position < lower (`l`) and < upper (`u`). Lets `up_show`
    /// evaluate card removal in O(1) per hand from per-card prefix sums.
    pub riv_card_bounds: [Vec<u32>; 2],
    /// 53 entries per slot: span of card c is [slot*53+c, slot*53+c+1).
    pub riv_card_off: [Vec<u32>; 2],
    /// Positions (into the slot's sorted order) of hands containing the card.
    pub riv_card_pos: [Vec<u32>; 2],
    /// Max sorted-list length across slots, per player (shared-mem sizing).
    pub riv_max_cnt: [usize; 2],
}

/// The card solved for `c` among its suit twins, and the suit permutation that
/// maps `c` onto it.
fn representative(spot: &Spot, iso_active: bool, valid: &[usize], c: u8) -> (u8, usize) {
    let (mut rep, mut k_rep) = (c, 0);
    for &k in valid.iter().filter(|_| iso_active) {
        let pc = crate::cards::permute_card(c, &spot.suit_perms[k]);
        if pc < rep {
            (rep, k_rep) = (pc, k);
        }
    }
    (rep, k_rep)
}

// Count first, then turn the counts into starts and reuse each count as its
// write cursor. In particular empty spans keep their exact prefix, too.
#[derive(Default)]
struct ListSizes {
    action: usize,
    chance: usize,
    fold: usize,
    show: usize,
    edge: usize,
}

impl LevelSpan {
    fn start_at(&mut self, end: &mut usize) {
        self.start = *end as u32;
        *end += std::mem::take(&mut self.count) as usize;
    }

    fn next_index(&mut self) -> usize {
        let i = self.start + self.count;
        self.count += 1;
        i as usize
    }
}

impl SweepSpans {
    fn edge_span(&mut self, level: Option<usize>) -> &mut LevelSpan {
        match level {
            Some(l) => &mut self.levels[l].edge,
            None => &mut self.entry,
        }
    }
}

impl LevelSpans {
    fn start_at(&mut self, end: &mut ListSizes) {
        self.action.start_at(&mut end.action);
        self.chance.start_at(&mut end.chance);
        self.fold.start_at(&mut end.fold);
        self.show.start_at(&mut end.show);
        self.edge.start_at(&mut end.edge);
    }

    fn width(&self, terminals: bool) -> usize {
        let mut width = self.action.count + self.chance.count;
        if terminals {
            width += self.fold.count + self.show.count;
        }
        width as usize
    }
}

// The original unstable sort also determines the order of ties. Keep the
// u32 elements and the exact same sequence of key comparisons, but avoid a
// random read of a node array on each comparison. Even a flop has at most
// C(49, 2) = 1176 runouts, leaving 21 bits for a level-local index.
fn sort_show_level(nodes: &mut [u32], key: &impl Fn(u32) -> u32) {
    const SHIFT: u32 = 21;
    const LIMIT: u32 = 1 << SHIFT;
    if nodes.len() < 256 || nodes.len() > LIMIT as usize {
        nodes.sort_unstable_by_key(|&n| key(n));
        return;
    }

    // Nodes arrive in increasing order. Usually their ids fit directly.
    // If they are too far apart, keep the ids only for this sort.
    let base = nodes[0];
    let ids = (nodes[nodes.len() - 1] - base >= LIMIT).then(|| nodes.to_vec());
    for (i, node) in nodes.iter_mut().enumerate() {
        let rank = key(*node);
        debug_assert!(rank < 1 << (32 - SHIFT));
        let index = if ids.is_some() {
            i as u32
        } else {
            *node - base
        };
        *node = rank << SHIFT | index;
    }
    nodes.sort_unstable_by_key(|&value| value >> SHIFT);
    for node in nodes {
        let index = *node & (LIMIT - 1);
        *node = match &ids {
            Some(ids) => ids[index as usize],
            None => base + index,
        };
    }
}

// Sort independent levels concurrently, never split a single unstable sort.
fn sort_shows(
    mut shows: &mut [u32],
    spans: impl Iterator<Item = LevelSpan>,
    key: impl Fn(u32) -> u32 + Sync,
) {
    let parallel = shows.len() >= 8192;
    let mut parts = Vec::new();
    for span in spans {
        let (part, tail) = shows.split_at_mut(span.count as usize);
        shows = tail;
        if parallel && part.len() >= 256 {
            parts.push(part);
        } else {
            sort_show_level(part, &key);
        }
    }
    debug_assert!(shows.is_empty());
    if !parts.is_empty() {
        parts.sort_unstable_by_key(|part| std::cmp::Reverse(part.len()));
        parts
            .into_par_iter()
            .for_each(|part| sort_show_level(part, &key));
    }
}

// River data for one player. Slots have different numbers of legal hands.
// Their prefixes let workers write straight into disjoint final slices.
struct RiverTables {
    off: Vec<u32>,
    cnt: Vec<u32>,
    idx: Vec<u32>,
    strength: Vec<u32>,
    rank_bounds: Vec<u32>,
    card_bounds: Vec<u32>,
    card_off: Vec<u32>,
    card_pos: Vec<u32>,
    max_cnt: usize,
}

impl RiverTables {
    fn build(spot: &Spot, slots: &[usize], p: usize) -> Self {
        let eval = |key: usize| spot.river.entries[key].as_deref().expect("river eval");
        let mut off = Vec::with_capacity(slots.len());
        let mut cnt = Vec::with_capacity(slots.len());
        let mut total = 0;
        let mut max_cnt = 0;
        for &key in slots {
            let n = eval(key).sorted[p].len();
            off.push(total as u32);
            cnt.push(n as u32);
            total += n;
            max_cnt = max_cnt.max(n);
        }

        let mut idx = vec![0; total];
        let mut strength = vec![0; total];
        let mut rank_bounds = vec![0; total];
        let mut card_bounds = vec![0; total];
        let mut card_off = vec![0; slots.len() * 53];
        let mut card_pos = vec![0; 2 * total];
        let mut columns = [
            idx.as_mut_slice(),
            strength.as_mut_slice(),
            rank_bounds.as_mut_slice(),
            card_bounds.as_mut_slice(),
        ];
        let mut positions = card_pos.as_mut_slice();
        let jobs = slots
            .iter()
            .zip(&off)
            .zip(card_off.as_chunks_mut::<53>().0)
            .map(|((&key, &offset), offsets)| {
                let board = eval(key);
                let n = board.sorted[p].len();
                let rows = columns
                    .each_mut()
                    .map(|col| col.split_off_mut(..n).unwrap());
                let pos = positions.split_off_mut(..2 * n).unwrap();
                (board, offset, rows, offsets, pos)
            });
        let fill = |(board, offset, rows, offsets, pos)| {
            Self::fill_slot(spot, p, board, offset, rows, offsets, pos);
        };
        if slots.len() >= 16 && total >= 4096 {
            jobs.collect::<Vec<_>>().into_par_iter().for_each(fill);
        } else {
            jobs.for_each(fill);
        }
        Self {
            off,
            cnt,
            idx,
            strength,
            rank_bounds,
            card_bounds,
            card_off,
            card_pos,
            max_cnt,
        }
    }

    fn fill_slot(
        spot: &Spot,
        p: usize,
        board: &RiverBoardEval,
        offset: u32,
        [idx, strength, rank_bounds, card_bounds]: [&mut [u32]; 4],
        card_off: &mut [u32; 53],
        card_pos: &mut [u32],
    ) {
        let sorted = &board.sorted[p];
        let opponent = &board.sorted[1 - p];
        let hands = &spot.hands[p];
        let opp_hands = &spot.hands[1 - p];
        let (mut lower, mut upper) = (0, 0);
        let mut below = [0u8; 52];
        let mut through = [0u8; 52];
        let mut counts = [0u32; 52];
        for (i, &(stren, hand)) in sorted.iter().enumerate() {
            while lower < opponent.len() && opponent[lower].0 < stren {
                let h = &opp_hands[opponent[lower].1 as usize];
                below[h.c1 as usize] += 1;
                below[h.c2 as usize] += 1;
                lower += 1;
            }
            while upper < opponent.len() && opponent[upper].0 <= stren {
                let h = &opp_hands[opponent[upper].1 as usize];
                through[h.c1 as usize] += 1;
                through[h.c2 as usize] += 1;
                upper += 1;
            }
            debug_assert!(lower <= upper && upper <= u16::MAX as usize);
            let h = &hands[hand as usize];
            let (a, b) = (h.c1 as usize, h.c2 as usize);
            idx[i] = hand as u32;
            strength[i] = stren;
            rank_bounds[i] = (lower as u32) | ((upper as u32) << 16);
            card_bounds[i] = u32::from_le_bytes([below[a], through[a], below[b], through[b]]);
            counts[a] += 1;
            counts[b] += 1;
        }

        // Offsets are absolute in card_pos. Scatter in strength order so a
        // card's positions are increasing and relative to this slot.
        let mut next = 0;
        for (out, count) in card_off.iter_mut().zip(&mut counts) {
            *out = 2 * offset + next;
            next += std::mem::replace(count, next);
        }
        card_off[52] = 2 * offset + next;
        for (i, &(_, hand)) in sorted.iter().enumerate() {
            let h = &hands[hand as usize];
            for c in [h.c1, h.c2] {
                let cursor = &mut counts[c as usize];
                card_pos[*cursor as usize] = i as u32;
                *cursor += 1;
            }
        }
    }
}

// All chance nodes after the same turn use the same suit swaps. A runout
// after an all-in still deals every suit representative, even with clusters.
struct DealCard {
    card: u8,
    rep: u8,
    perm: u8,
    blocked: u8,
    copy: bool,
}

fn deal_cards(
    spot: &Spot,
    iso_active: bool,
    dealt: &Dealt,
    groups: Option<&CardGroups>,
) -> Vec<DealCard> {
    let valid = if iso_active {
        spot.perms_fixing(dealt)
    } else {
        Vec::new()
    };
    let groups = groups.map(|g| g.after(dealt));
    let mut cards = Vec::with_capacity(52);
    for card in 0..52u8 {
        if spot.board_mask >> card & 1 != 0 || dealt.contains(card) {
            continue;
        }
        let (twin, k) = representative(spot, iso_active, &valid, card);
        let rep = groups.map_or(twin, |g| g[twin as usize]);
        // The kernel filters the representative's blockers before the swap.
        let blocked = if rep == twin {
            card
        } else {
            let swap = &spot.suit_perms[k];
            (0..52u8)
                .find(|&b| crate::cards::permute_card(b, swap) == rep)
                .expect("a suit swap moves every card")
        };
        cards.push(DealCard {
            card,
            rep,
            perm: k as u8,
            blocked,
            copy: card == twin && card != rep,
        });
    }
    cards
}

// Independent columns are worth dispatching to separate workers on large trees.
fn join_large<A: Send, B: Send>(
    n: usize,
    a: impl FnOnce() -> A + Send,
    b: impl FnOnce() -> B + Send,
) -> (A, B) {
    if n >= 32_768 {
        rayon::join(a, b)
    } else {
        (a(), b())
    }
}

// Each player numbers their owners independently. Parents come first, so a
// non-owner can read its ancestor's final slot. Unvisited nodes point at 0.
fn assign_reaches(
    sources: &[Vec<u32>; 2],
    slots: &mut [Vec<u32>; 2],
    root: [usize; 2],
    sweep: impl Fn(usize) -> usize + Sync,
) -> [usize; 2] {
    let assign = |p: usize, out: &mut [u32]| {
        // Sweep 0 owns the prefix, then each group reuses the same space.
        let mut next = [root[p]; 53];
        next[0] = 0;
        for (ni, &owner) in sources[p].iter().enumerate() {
            let owner = owner as usize;
            debug_assert!(owner <= ni);
            out[ni] = if owner == ni {
                let slot = &mut next[sweep(ni)];
                *slot += 1;
                (*slot - 1) as u32
            } else {
                out[owner]
            };
        }
        next.into_iter().max().unwrap()
    };
    let [a, b] = slots;
    let (oop, ip) = join_large(a.len(), || assign(0, a), || assign(1, b));
    [oop, ip]
}

// Count all four node lists in one pass over the tree. Each worker has a
// flat block of counters for the sweep levels and keeps one byte per node
// for placement. Only the caller's local spans change before validation.
fn count_grouped_nodes(
    spot: &Spot,
    layout: &HuLayout,
    sweep_of: &[usize; 53],
    sweeps: &mut [SweepSpans],
) -> Result<Vec<u8>, &'static str> {
    let n = layout.level.len();
    let mut kinds = vec![0u8; n];
    let mut starts = [0usize; 53];
    let mut total_levels = 0;
    for (s, sweep) in sweeps.iter().enumerate() {
        starts[s] = total_levels;
        total_levels += sweep.levels.len();
    }
    let workers = (n / 8192).clamp(1, rayon::current_num_threads());
    let chunk = n.div_ceil(workers);
    let mut counts = vec![[0u32; 4]; total_levels * workers];
    kinds
        .par_chunks_mut(chunk)
        .zip(spot.tree.nodes.par_chunks(chunk))
        .zip(counts.par_chunks_mut(total_levels))
        .enumerate()
        .try_for_each(|(part, ((kinds, nodes), counts))| {
            for (offset, (kind, node)) in kinds.iter_mut().zip(nodes).enumerate() {
                let ni = part * chunk + offset;
                let level = layout.level[ni];
                if level == u32::MAX {
                    continue;
                }
                let s = sweep_of[layout.seg[ni] as usize];
                let bucket = &mut counts[starts[s] + level as usize];
                *bucket
                    .get_mut(node.kind as usize)
                    .ok_or("unknown node kind")? += 1;
                *kind = node.kind;
            }
            Ok::<_, &'static str>(())
        })?;
    for strip in counts.chunks_exact(total_levels) {
        for (spans, count) in sweeps.iter_mut().flat_map(|sw| &mut sw.levels).zip(strip) {
            spans.action.count += count[KIND_ACTION as usize];
            spans.chance.count += count[KIND_CHANCE as usize];
            spans.fold.count += count[KIND_TERM_FOLD as usize];
            spans.show.count += count[KIND_TERM_SHOWDOWN as usize];
        }
    }

    Ok(kinds)
}

impl GpuPlan {
    /// The upstream layout: one resident cfv slot per terminal.
    pub fn build(spot: &Spot, use_iso: bool) -> GpuPlan {
        GpuPlan::build_with(spot, use_iso, &PlanOptions::default())
    }

    pub fn build_with(spot: &Spot, use_iso: bool, opts: &PlanOptions) -> GpuPlan {
        let n = spot.tree.nodes.len();
        let nh = [spot.hands[0].len(), spot.hands[1].len()];
        let iso_active = use_iso && spot.suit_perms.len() > 1;

        let groups = opts.clusters.map(|size| {
            let cards = |dealt: &Dealt| {
                let valid = spot.perms_fixing(dealt);
                let mut stands_for = [0u32; 52];
                for c in (0..52u8).filter(|&c| spot.board_mask >> c & 1 == 0) {
                    if !dealt.contains(c) {
                        stands_for[representative(spot, iso_active, &valid, c).0 as usize] += 1;
                    }
                }
                (0..52u8)
                    .map(|c| (c, stands_for[c as usize]))
                    .filter(|&(_, n)| n > 0)
                    .collect()
            };
            CardGroups::new(spot, spot.tree.root_street == 0, size, cards)
        });

        // Read the large tree nodes once. All nodes, including skipped
        // subtrees, supply scalar columns. Only kind and (unless small)
        // street are temporary, one byte each per node. ICM stores both
        // players' payoffs, player 0 first, in place of the chip payoffs.
        let payoff_stride = if spot.icm.is_some() { n } else { 0 };
        let mut node_kind = vec![0; n];
        let mut node_player = vec![0; n];
        let mut node_na = vec![0; n];
        let mut node_children_start = vec![0; n];
        let mut node_data_off = vec![0; n];
        let mut node_cdiv = vec![0.; n];
        let mut street = vec![0; n];
        let (mut node_twin, mut node_tlose, mut node_ttie) = if let Some(icm) = &spot.icm {
            (icm.win.concat(), icm.lose.concat(), icm.tie.concat())
        } else {
            (vec![0.; n], vec![0.; n], vec![0.; n])
        };
        (
            &spot.tree.nodes,
            &mut node_kind,
            &mut node_player,
            &mut node_na,
            &mut node_children_start,
            &mut node_data_off,
            &mut node_cdiv,
            &mut street,
            &mut node_twin,
            &mut node_tlose,
            &mut node_ttie,
        )
            .into_par_iter()
            .with_min_len(8192)
            .for_each(
                |(node, kind, player, na, children, data, cdiv, st, win, lose, tie)| {
                    *kind = node.kind;
                    *player = node.player as i32;
                    *na = node.num_children as i32;
                    *children = node.children_start;
                    *data = node.data_offset;
                    *st = node.street;
                    if node.kind == KIND_CHANCE {
                        *cdiv = 1.0 / (46 - node.street as i32) as f32;
                    }
                    if payoff_stride == 0 {
                        *win = node.t_win as f32;
                        *lose = node.t_lose as f32;
                        *tie = node.t_tie as f32;
                    }
                },
            );

        // Count spans and keep the depth in cfv_slot until placement.
        // Unreached entries keep their sentinels throughout.
        let mut levels = Vec::<LevelSpans>::new();
        let mut cfv_slot = vec![u32::MAX; n];
        let mut node_river_slot = vec![-1i32; n];
        let mut reach_src = [vec![0u32; n], vec![0u32; n]];
        let mut cc_start = vec![0u32; n];
        let mut cc_count = vec![0u32; n];
        let mut num_cards = 0usize;
        let mut branch_counts = [0; 2];
        let mut chance_order = Vec::new();
        // No earlier card, or one of 52 turns, with and without clustering.
        let mut deals: [Vec<DealCard>; 2 * 53] = std::array::from_fn(|_| Vec::new());
        let mut packed_elements = 0u64;

        // Node ids are in depth-first order with parents first. Propagate
        // depths, reach owners and the current board straight to the child
        // slots. Until a showdown the board value is either the first dealt
        // card or the river key of this entire subtree.
        cfv_slot[0] = 0;
        node_river_slot[0] = 0;
        let mut pending_parent = None;
        for (ni, &kind) in node_kind.iter().enumerate() {
            let l = cfv_slot[ni];
            if l == u32::MAX {
                continue;
            }
            if l as usize == levels.len() {
                levels.push(LevelSpans::default());
            }
            let spans = &mut levels[l as usize];
            let board = node_river_slot[ni];
            if kind != KIND_TERM_SHOWDOWN {
                node_river_slot[ni] = -1;
            }
            match kind {
                KIND_ACTION => {
                    spans.action.count += 1;
                    let actor = node_player[ni] as usize;
                    let count = node_na[ni] as usize;
                    if node_data_off[ni] != NO_DATA {
                        packed_elements += (count * nh[actor]) as u64;
                    }
                    let other = reach_src[1 - actor][ni];
                    for &child in &spot.tree.children[node_children_start[ni] as usize..][..count] {
                        let c = child as usize;
                        cfv_slot[c] = l + 1;
                        node_river_slot[c] = board;
                        reach_src[actor][c] = child;
                        reach_src[1 - actor][c] = other;
                    }
                }
                KIND_CHANCE => {
                    spans.chance.count += 1;
                    let children = &spot.tree.children[node_children_start[ni] as usize..][..52];
                    let clusters = groups.as_ref().filter(|_| {
                        children
                            .iter()
                            .any(|&c| c != SENTINEL && node_kind[c as usize] == KIND_ACTION)
                    });
                    let first = street[ni] == spot.tree.root_street + 1;
                    let dealt = if first {
                        Dealt::default()
                    } else {
                        Dealt::default().push(board as u8)
                    };
                    let deal = if first { 0 } else { 1 + board as usize }
                        + 53 * usize::from(clusters.is_some());
                    if deals[deal].is_empty() {
                        deals[deal] = deal_cards(spot, iso_active, &dealt, clusters);
                    }
                    // To reproduce the reverse-sibling DFS for cc and branch
                    // records, read chances in reverse postorder. At most two
                    // cards can be dealt, so defer just the first-layer parent.
                    let visit = (ni as u32, deal as u8, dealt);
                    if first {
                        if let Some(previous) = pending_parent.replace(visit) {
                            chance_order.push(previous);
                        }
                    } else {
                        chance_order.push(visit);
                    }
                    let start = num_cards;
                    for d in &deals[deal] {
                        let child = children[d.card as usize];
                        if child == SENTINEL {
                            continue;
                        }
                        num_cards += 1;
                        if d.card == d.rep {
                            spans.edge.count += 1;
                            let c = child as usize;
                            cfv_slot[c] = l + 1;
                            node_river_slot[c] = if street[ni] == 1 {
                                d.card as i32
                            } else {
                                spot.river.key(&dealt.push(d.card)) as i32
                            };
                            reach_src[0][c] = child;
                            reach_src[1][c] = child;
                        } else if d.copy {
                            branch_counts[usize::from(street[ni] != 1)] += 1;
                        }
                    }
                    cc_count[ni] = (num_cards - start) as u32;
                }
                KIND_TERM_FOLD => spans.fold.count += 1,
                KIND_TERM_SHOWDOWN => spans.show.count += 1,
                _ => unreachable!(),
            }
        }
        chance_order.extend(pending_parent);

        // Scratch slots alternate between even and odd levels. Persistent
        // terminals follow both halves, in node order.
        let num_levels = levels.len();
        let mut end = ListSizes::default();
        let mut parity = [0; 2];
        for (l, spans) in levels.iter_mut().enumerate() {
            parity[l % 2] = parity[l % 2].max(spans.width(opts.terminal_scratch));
            spans.start_at(&mut end);
        }
        let mut cfv_blocks = parity[0] + parity[1];
        let mut next_cfv: Vec<_> = (0..num_levels)
            .map(|l| (l % 2 * parity[0]) as u32)
            .collect();
        let mut cc_card = Vec::with_capacity(num_cards);
        let mut cc_child = Vec::with_capacity(num_cards);
        let mut cc_perm = Vec::with_capacity(num_cards);
        let mut turn_branches = Vec::with_capacity(branch_counts[0]);
        let mut river_branches = Vec::with_capacity(branch_counts[1]);
        let mut chance_parents = vec![0; end.edge];
        let mut chance_children = vec![0; end.edge];
        let mut chance_cards = vec![0; end.edge];
        for (parent, deal, dealt) in chance_order.into_iter().rev() {
            let ni = parent as usize;
            cc_start[ni] = cc_card.len() as u32;
            let children = &spot.tree.children[node_children_start[ni] as usize..][..52];
            let edge = &mut levels[cfv_slot[ni] as usize].edge;
            for d in &deals[deal as usize] {
                let child = children[d.card as usize];
                if child == SENTINEL {
                    continue;
                }
                let rep_child = children[d.rep as usize];
                cc_card.push(d.blocked as u32);
                cc_child.push(rep_child);
                cc_perm.push(d.perm as u32);
                if d.card == d.rep {
                    let i = edge.next_index();
                    chance_parents[i] = parent;
                    chance_children[i] = child;
                    chance_cards[i] = d.card as u32;
                } else if d.copy {
                    let branches = if street[ni] == 1 {
                        &mut turn_branches
                    } else {
                        &mut river_branches
                    };
                    branches.push(Branch {
                        from: rep_child,
                        to: child,
                        from_dealt: dealt.push(d.rep),
                        to_dealt: dealt.push(d.card),
                    });
                }
            }
        }
        drop(deals);

        // Packing adds host copy/restore work. Keep direct whole-arena DMA
        // when unreachable blocks save less than 5% of action storage.
        let own_river = opts.small.is_some_and(RiverMode::is_compact);
        let full_elements = spot.tree.data_size[0] + spot.tree.data_size[1];
        let direct = !own_river && full_elements - packed_elements < full_elements / 20;
        let mut arena_elements = if direct {
            spot.tree.data_size.map(|size| size as usize)
        } else {
            [0; 2]
        };
        let mut river_elements = [0usize; 2];
        let mut action_nodes = vec![0; end.action];
        let mut chance_nodes = vec![0; end.chance];
        let mut fold_nodes = vec![0; end.fold];
        let mut show_nodes = vec![0; end.show];
        let mut reach_slot = [vec![0; n], vec![0; n]];

        let mut slot_of_key = vec![u32::MAX; spot.river.entries.len()];
        let mut slots = Vec::with_capacity(slot_of_key.len().min(end.show));

        // Within each span keep node order. Only packed plans overwrite the
        // tree's original data offsets (including those of unvisited nodes).
        let place = || {
            for (ni, &kind) in node_kind.iter().enumerate() {
                let mut offset = NO_DATA;
                let level = cfv_slot[ni];
                if level != u32::MAX {
                    let spans = &mut levels[level as usize];
                    match kind {
                        KIND_ACTION => {
                            action_nodes[spans.action.next_index()] = ni as u32;
                            if !direct && node_data_off[ni] != NO_DATA {
                                let p = node_player[ni] as usize;
                                let used = if own_river && street[ni] >= 2 {
                                    &mut river_elements[p]
                                } else {
                                    &mut arena_elements[p]
                                };
                                offset = *used as u64;
                                *used += node_na[ni] as usize * nh[p];
                            }
                        }
                        KIND_CHANCE => chance_nodes[spans.chance.next_index()] = ni as u32,
                        KIND_TERM_FOLD => fold_nodes[spans.fold.next_index()] = ni as u32,
                        KIND_TERM_SHOWDOWN => {
                            show_nodes[spans.show.next_index()] = ni as u32;
                            let key = node_river_slot[ni] as usize;
                            let slot = &mut slot_of_key[key];
                            if *slot == u32::MAX {
                                *slot = slots.len() as u32;
                                slots.push(key);
                            }
                            node_river_slot[ni] = *slot as i32;
                        }
                        _ => unreachable!(),
                    }
                    cfv_slot[ni] =
                        if opts.terminal_scratch || matches!(kind, KIND_ACTION | KIND_CHANCE) {
                            let next = &mut next_cfv[level as usize];
                            *next += 1;
                            *next - 1
                        } else {
                            cfv_blocks += 1;
                            (cfv_blocks - 1) as u32
                        };
                }
                if !direct {
                    node_data_off[ni] = offset;
                }
            }
        };
        let ((), reach_blocks) = join_large(n, place, || {
            assign_reaches(&reach_src, &mut reach_slot, [0; 2], |_| 0)
        });
        drop(node_kind);
        let small = opts.small.map(|river| SmallPlan {
            river,
            river_elements,
            node_street: street,
        });
        let num_slots = slots.len();
        // Resident work is sorted by original river key. Rank the slots
        // in that order, regardless of the order they first appeared in.
        let mut rank = vec![0; num_slots];
        for (i, slot) in slot_of_key
            .into_iter()
            .filter(|&s| s != u32::MAX)
            .enumerate()
        {
            rank[slot as usize] = i as u32;
        }
        sort_shows(&mut show_nodes, levels.iter().map(|l| l.show), |ni| {
            rank[node_river_slot[ni as usize] as usize]
        });
        drop(rank);
        let [oop, ip] = [0, 1].map(|p| RiverTables::build(spot, &slots, p));

        let action_spans = levels.iter().map(|l| l.action).collect();
        let chance_spans = levels.iter().map(|l| l.edge).collect();
        let chance_node_spans = levels.iter().map(|l| l.chance).collect();
        let fold_spans = levels.iter().map(|l| l.fold).collect();
        let show_spans = levels.iter().map(|l| l.show).collect();

        let mut hand_c1 = nh.map(Vec::with_capacity);
        let mut hand_c2 = nh.map(Vec::with_capacity);
        let mut hand_mask = nh.map(Vec::with_capacity);
        let mut hand_perm_flat = nh.map(|count| Vec::with_capacity(count * spot.suit_perms.len()));
        for p in 0..2 {
            for h in &spot.hands[p] {
                hand_c1[p].push(h.c1 as u32);
                hand_c2[p].push(h.c2 as u32);
                hand_mask[p].push(h.mask);
            }
            for tbl in &spot.hand_perm[p] {
                hand_perm_flat[p].extend(tbl.iter().map(|&i| i as u32));
            }
        }

        // Batch cached terminals before the deepest parent reads them.
        // Scratch slots, small numbers and flop trees keep level order.
        if !opts.terminal_scratch && opts.small.is_none() && spot.tree.root_street != 0 {
            for level in &mut levels {
                level.fold = LevelSpan::default();
                level.show = LevelSpan::default();
            }
            let last = &mut levels[num_levels - 1];
            last.fold.count = fold_nodes.len() as u32;
            last.show.count = show_nodes.len() as u32;
        }
        let sweeps = vec![SweepSpans {
            levels,
            entry: LevelSpan::default(),
        }];

        GpuPlan {
            num_levels,
            nh,
            nh_max: nh[0].max(nh[1]),
            num_nodes: n,
            iso_active,
            action_nodes,
            action_spans,
            chance_parents,
            chance_children,
            chance_cards,
            chance_spans,
            chance_nodes,
            chance_node_spans,
            fold_nodes,
            fold_spans,
            show_nodes,
            show_spans,
            cc_start,
            cc_count,
            cc_card,
            cc_child,
            cc_perm,
            hand_perm_flat,
            node_player,
            node_na,
            node_data_off,
            arena_elements,
            small,
            turn_branches,
            river_branches,
            cluster_rivers: groups.map(CardGroups::into_rivers),
            node_children_start,
            node_twin,
            node_tlose,
            node_ttie,
            payoff_stride,
            node_cdiv,
            node_river_slot,
            reach_src,
            reach_slot,
            reach_blocks,
            cfv_slot,
            cfv_blocks,
            terminal_scratch: opts.terminal_scratch,
            children_len: spot.tree.children.len(),
            sweeps,
            groups: Vec::new(),
            hand_c1,
            hand_c2,
            hand_mask,
            same_combo: [spot.same_combo[0].clone(), spot.same_combo[1].clone()],
            weights: [spot.weights[0].clone(), spot.weights[1].clone()],
            num_slots,
            riv_off: [oop.off, ip.off],
            riv_cnt: [oop.cnt, ip.cnt],
            riv_sorted_idx: [oop.idx, ip.idx],
            riv_sorted_str: [oop.strength, ip.strength],
            riv_rank_bounds: [oop.rank_bounds, ip.rank_bounds],
            riv_card_bounds: [oop.card_bounds, ip.card_bounds],
            riv_card_off: [oop.card_off, ip.card_off],
            riv_card_pos: [oop.card_pos, ip.card_pos],
            riv_max_cnt: [oop.max_cnt, ip.max_cnt],
        }
    }

    /// Turn the resident plan into a grouped one (multiway `Plan::build`,
    /// heads-up form): the subtrees below the first chance layer (turn cards
    /// for a flop root, river cards for a turn root) are swept one group of
    /// cards at a time, sharing one reach and cfv scratch region. Only the
    /// root part's reaches and the group roots' cfvs stay resident; terminals
    /// always live in the per-level scratch. Arena offsets, river tables and
    /// per-node scalars do not depend on the grouping and stay as built.
    ///
    /// `groups` must partition `layout.cards` (the layout of this plan). The
    /// per-level span vectors are cleared: the kernels walk `sweeps`.
    pub fn regroup(
        &mut self,
        spot: &Spot,
        layout: &HuLayout,
        groups: &[Vec<u8>],
    ) -> Result<(), String> {
        if !self.groups.is_empty() || self.sweeps.len() != 1 {
            return Err("regroup needs a resident plan".into());
        }
        // Segment 0 stays in the root sweep. A card's segment is 1 + card.
        let mut sweep_of = [0usize; 53];
        for (g, cards) in groups.iter().enumerate() {
            if cards.is_empty() {
                return Err("empty card group".into());
            }
            for &c in cards {
                if c >= 52 || sweep_of[1 + c as usize] != 0 {
                    return Err(format!("card {c} is in two groups or out of range"));
                }
                sweep_of[1 + c as usize] = g + 1;
            }
        }
        let grouped = (0..52u8).filter(|&c| sweep_of[1 + c as usize] != 0);
        if grouped.ne(layout.cards.iter().copied()) {
            return Err(format!(
                "groups {groups:?} do not partition the first-layer cards {:?}",
                layout.cards
            ));
        }

        // Level zero of a card is resident, so a group containing only
        // terminal roots has one level even though its widths are empty.
        let sweep = |depth| SweepSpans {
            levels: vec![LevelSpans::default(); depth],
            entry: LevelSpan::default(),
        };
        let mut sweeps = Vec::with_capacity(1 + groups.len());
        sweeps.push(sweep(layout.root_width.len()));
        for group in groups {
            let depth = group
                .iter()
                .map(|&c| layout.card_width[c as usize].len())
                .max()
                .unwrap();
            sweeps.push(sweep(depth.max(1)));
        }

        let kinds = count_grouped_nodes(spot, layout, &sweep_of, &mut sweeps)?;
        // An edge from the root part enters the child's sweep. All other
        // edges belong to the parent's level in its own sweep.
        let edge_span = |parent: u32, child: u32| {
            let p = parent as usize;
            let s = sweep_of[layout.seg[p] as usize];
            if s == 0 {
                (sweep_of[layout.seg[child as usize] as usize], None)
            } else {
                (s, Some(layout.level[p] as usize))
            }
        };
        for (&parent, &child) in self.chance_parents.iter().zip(&self.chance_children) {
            let (s, l) = edge_span(parent, child);
            sweeps[s].edge_span(l).count += 1;
        }

        // The parity halves are shared by all sweeps. Group roots stay
        // resident above both halves, in ascending node order across groups.
        let mut end = ListSizes::default();
        let mut parity = [0; 2];
        for (s, sw) in sweeps.iter_mut().enumerate() {
            sw.entry.start_at(&mut end.edge);
            for (l, spans) in sw.levels.iter_mut().enumerate() {
                if s == 0 || l != 0 {
                    parity[l % 2] = parity[l % 2].max(spans.width(true));
                }
                spans.start_at(&mut end);
            }
        }
        debug_assert_eq!(end.action, self.action_nodes.len());
        debug_assert_eq!(end.chance, self.chance_nodes.len());
        debug_assert_eq!(end.fold, self.fold_nodes.len());
        debug_assert_eq!(end.show, self.show_nodes.len());
        debug_assert_eq!(end.edge, self.chance_parents.len());

        // Reuse the resident plan's node lists and slots in place. A group's
        // entry rewrites both reaches, so owner lookups stay in its sweep.
        let base = [0, parity[0]];
        let mut cfv_blocks = parity[0] + parity[1];
        let place = || {
            for (ni, &level) in layout.level.iter().enumerate() {
                if level == u32::MAX {
                    continue;
                }
                let s = sweep_of[layout.seg[ni] as usize];
                let l = level as usize;
                let spans = &mut sweeps[s].levels[l];
                self.cfv_slot[ni] = if s != 0 && l == 0 {
                    cfv_blocks += 1;
                    (cfv_blocks - 1) as u32
                } else {
                    (base[l % 2] + spans.width(true)) as u32
                };

                let idx = ni as u32;
                match kinds[ni] {
                    KIND_ACTION => self.action_nodes[spans.action.next_index()] = idx,
                    KIND_CHANCE => self.chance_nodes[spans.chance.next_index()] = idx,
                    KIND_TERM_FOLD => self.fold_nodes[spans.fold.next_index()] = idx,
                    KIND_TERM_SHOWDOWN => self.show_nodes[spans.show.next_index()] = idx,
                    _ => unreachable!(),
                }
            }
        };
        let ((), reach_blocks) = join_large(self.num_nodes, place, || {
            assign_reaches(
                &self.reach_src,
                &mut self.reach_slot,
                layout.root_owners,
                |ni| sweep_of[layout.seg[ni] as usize],
            )
        });
        debug_assert_eq!(cfv_blocks, parity[0] + parity[1] + layout.num_roots);
        self.cfv_blocks = cfv_blocks;
        self.reach_blocks = reach_blocks;
        drop(kinds);

        let mut parents = vec![0; end.edge];
        let mut children = vec![0; end.edge];
        let mut cards = vec![0; end.edge];
        for i in 0..end.edge {
            let (parent, child) = (self.chance_parents[i], self.chance_children[i]);
            let (s, l) = edge_span(parent, child);
            let j = sweeps[s].edge_span(l).next_index();
            parents[j] = parent;
            children[j] = child;
            cards[j] = self.chance_cards[i];
        }
        self.chance_parents = parents;
        self.chance_children = children;
        self.chance_cards = cards;
        sort_shows(
            &mut self.show_nodes,
            sweeps.iter().flat_map(|s| s.levels.iter().map(|l| l.show)),
            |ni| self.node_river_slot[ni as usize] as u32,
        );
        self.action_spans.clear();
        self.chance_spans.clear();
        self.chance_node_spans.clear();
        self.fold_spans.clear();
        self.show_spans.clear();
        self.num_levels = sweeps.iter().map(|s| s.levels.len()).max().unwrap();
        self.terminal_scratch = true;
        self.sweeps = sweeps;
        self.groups = groups.to_vec();
        Ok(())
    }

    /// `build_with` + `regroup` with the plan's own layout.
    pub fn build_grouped(
        spot: &Spot,
        use_iso: bool,
        opts: &PlanOptions,
        groups: &[Vec<u8>],
    ) -> Result<GpuPlan, String> {
        let mut plan = GpuPlan::build_with(spot, use_iso, opts);
        let layout = HuLayout::from_plan(spot, &plan);
        plan.regroup(spot, &layout, groups)?;
        Ok(plan)
    }

    /// Direct whole-arena transfers avoid host snapshots when VRAM is ample.
    pub(crate) fn use_full_action_arenas(&mut self, spot: &Spot) {
        self.arena_elements = [
            spot.tree.data_size[0] as usize,
            spot.tree.data_size[1] as usize,
        ];
        for (i, node) in spot.tree.nodes.iter().enumerate() {
            self.node_data_off[i] = node.data_offset;
        }
    }

    /// Total bytes of GPU staging (reach + cfv) this plan needs.
    pub fn staging_bytes(&self) -> u64 {
        (self.reach_words(0) as u64
            + self.reach_words(1) as u64
            + self.cfv_blocks as u64 * self.nh_max as u64)
            * 4
    }

    /// Length in f32 words of player `p`'s reach buffer. Small numbers pack
    /// two reaches in a word.
    pub fn reach_words(&self, p: usize) -> usize {
        reach_words(self.reach_blocks[p] * self.nh[p], self.small.is_some())
    }

    /// Length in f32 words of player `p`'s regrets (`which` 0) or strategy
    /// sums (1). A small-number arena packs three parts into one buffer: a
    /// scale per node, the 16-bit numbers, the river's own numbers.
    pub fn arena_words(&self, p: usize, which: usize) -> usize {
        match &self.small {
            None => self.arena_elements[p],
            Some(s) => {
                let [_, river] = self.small_parts(p);
                river + (s.river_elements[p] * s.river.river_bytes(which)).div_ceil(4)
            }
        }
    }

    /// Where the 16-bit and the river part of player `p`'s small-number
    /// arenas start, in f32 words.
    pub fn small_parts(&self, p: usize) -> [usize; 2] {
        let sixteen = self.num_nodes;
        [sixteen, sixteen + self.arena_elements[p].div_ceil(2)]
    }

    /// Device bytes of the read-only tables `GpuSolver` uploads for this plan
    /// (everything except arenas, reach and cfv), without locks and fits:
    /// per-node arrays (76 B/node, payoffs ×2 under ICM), work lists, child
    /// slots, chance card tables, hand tables, river tables, scalars.
    pub fn table_bytes(&self) -> u64 {
        let n = self.num_nodes as u64;
        let w = |len: usize| len as u64 * 4;
        // player, na, data offset (8), children start, cdiv, river slot,
        // cc span (2), reach slot (2), cfv slot, lock offsets (2 × 8)
        let per_node = n * (4 + 4 + 8 + 4 + 4 + 4 + 8 + 8 + 4 + 16)
            + w(self.node_twin.len() + self.node_tlose.len() + self.node_ttie.len());
        let lists = w(self.action_nodes.len()
            + self.chance_parents.len()
            + self.chance_children.len()
            + self.chance_cards.len()
            + self.chance_nodes.len()
            + self.fold_nodes.len()
            + self.show_nodes.len()
            + self.children_len
            + self.cc_card.len()
            + self.cc_child.len()
            + self.cc_perm.len()
            + self.hand_perm_flat[0].len()
            + self.hand_perm_flat[1].len());
        let mut hands = 0;
        let mut river = 0;
        for p in 0..2 {
            // c1, c2, mask (8), same combo, weight; fold index: 53 offsets + 2 per hand
            hands += self.nh[p] as u64 * 24 + w(53 + 2 * self.nh[p]);
            river += w(self.riv_off[p].len()
                + self.riv_cnt[p].len()
                + self.riv_sorted_idx[p].len()
                + self.riv_rank_bounds[p].len()
                + self.riv_card_bounds[p].len()
                + self.riv_card_off[p].len()
                + self.riv_card_pos[p].len());
        }
        // lock sigma placeholder, fit stride + 2 index words, discounts, eval roots
        let scalars = w(1 + 48 + 2 + 3 + 4 * self.nh_max);
        // small numbers: streets, iteration counter
        let small = self.small.as_ref();
        let small = small.map_or(0, |s| s.node_street.len() as u64 + 4);
        per_node + lists + hands + river + scalars + small
    }
}

/// Segments of a resident plan's reached nodes for first-layer grouping
/// (multiway `Layout`, heads-up form): the root part (segment 0) and the
/// subtrees below each first-layer card c (segment 1 + c): turn cards under
/// a flop root, river cards under a turn root. With suit isomorphism only
/// representative cards have subtrees (the others are synthesized from them
/// at the first-layer chance nodes, which belong to the root part).
pub struct HuLayout {
    /// 0 = root part, 1 + c = below first-layer card c.
    pub seg: Vec<u8>,
    /// Level within the node's segment (group roots, the children of the
    /// first chance layer, are level 0); u32::MAX for unreached nodes.
    pub level: Vec<u32>,
    /// First-layer cards with subtrees, ascending.
    pub cards: Vec<u8>,
    /// Reach owners (= reach slots) of the root part, per player.
    pub root_owners: [usize; 2],
    /// Scratch cfv width of each root-part level.
    pub root_width: Vec<usize>,
    /// Per card 0..52: reach owners per player, and the scratch cfv width of
    /// each level of its subtrees (level 0, the group roots, is resident).
    pub card_owners: Vec<[usize; 2]>,
    pub card_width: Vec<Vec<usize>>,
    /// Group roots: one resident cfv slot each.
    pub num_roots: usize,
    pub nh: [usize; 2],
    /// Laid out for small numbers (reaches take half the room).
    pub small: bool,
}

/// f32 words that `n` reaches take.
fn reach_words(n: usize, small: bool) -> usize {
    if small {
        n.div_ceil(2)
    } else {
        n
    }
}

fn parity_max(widths: &[usize]) -> [usize; 2] {
    let mut m = [0usize; 2];
    for (l, &w) in widths.iter().enumerate() {
        m[l % 2] = m[l % 2].max(w);
    }
    m
}

// Within one group widths and owners add. Across groups each reach buffer
// and each parity half keeps its own maximum, possibly from different groups.
#[derive(Default)]
struct CardGroup {
    owners: [usize; 2],
    widths: Vec<usize>,
}

impl CardGroup {
    fn add(&mut self, layout: &HuLayout, card: u8) {
        let c = card as usize;
        for p in 0..2 {
            self.owners[p] += layout.card_owners[c][p];
        }
        let widths = &layout.card_width[c];
        if self.widths.len() < widths.len() {
            self.widths.resize(widths.len(), 0);
        }
        for (sum, w) in self.widths.iter_mut().zip(widths) {
            *sum += w;
        }
    }

    fn clear(&mut self) {
        self.owners = [0; 2];
        self.widths.clear();
    }
}

#[derive(Clone, Copy)]
struct GroupMax {
    owners: [usize; 2],
    parity: [usize; 2],
}

impl GroupMax {
    fn root(layout: &HuLayout) -> Self {
        Self {
            owners: [0; 2],
            parity: parity_max(&layout.root_width),
        }
    }

    fn including(self, group: &CardGroup) -> Self {
        let parity = parity_max(&group.widths);
        Self {
            owners: [0, 1].map(|p| self.owners[p].max(group.owners[p])),
            parity: [0, 1].map(|p| self.parity[p].max(parity[p])),
        }
    }

    fn blocks(self, layout: &HuLayout) -> ([usize; 2], usize) {
        (
            [0, 1].map(|p| layout.root_owners[p] + self.owners[p]),
            self.parity[0] + self.parity[1] + layout.num_roots,
        )
    }
}

impl HuLayout {
    /// Layout of a resident plan (`build` / `build_with`) of `spot`.
    pub fn from_plan(spot: &Spot, plan: &GpuPlan) -> HuLayout {
        let n = plan.num_nodes;
        let mut seg = vec![0u8; n];
        let mut level = vec![u32::MAX; n];
        // Index by segment, including the root at 0. Count an entire
        // decision's children together. Each action rewrites one reach and
        // each representative deal rewrites both, including group roots.
        let mut owners = [[0usize; 2]; 53];
        let mut widths: [Vec<usize>; 53] = std::array::from_fn(|_| Vec::new());
        let mut num_roots = 0usize;
        level[0] = 0;
        owners[0] = [1, 1];
        widths[0].push(1);
        // In tree order the first card usually has its full width vector
        // before the next card begins. Reserve the depth observed so far.
        let mut card_depth = 0;
        // Parents precede their children. Terminal and unvisited nodes have
        // no work here, and the flat plan already has the parent metadata.
        for ni in 0..n {
            if level[ni] == u32::MAX {
                continue;
            }
            let count = plan.node_na[ni];
            if count == 0 {
                continue;
            }
            let s = seg[ni] as usize;
            let l = level[ni] + 1;
            let children =
                &spot.tree.children[plan.node_children_start[ni] as usize..][..count as usize];
            let mut added = 0;
            // Even 52 children can be a decision. Only a deal has cards.
            if count != 52 || plan.cc_count[ni] == 0 {
                for &child in children {
                    seg[child as usize] = s as u8;
                    level[child as usize] = l;
                }
                added = children.len();
                owners[s][plan.node_player[ni] as usize] += added;
            } else {
                for (card, &child) in children.iter().enumerate() {
                    if child == SENTINEL || plan.cfv_slot[child as usize] == u32::MAX {
                        continue;
                    }
                    let child = child as usize;
                    if s == 0 {
                        // These cfvs stay resident, outside the level widths.
                        seg[child] = (1 + card) as u8;
                        level[child] = 0;
                        owners[1 + card][0] += 1;
                        owners[1 + card][1] += 1;
                        num_roots += 1;
                    } else {
                        seg[child] = s as u8;
                        level[child] = l;
                        added += 1;
                    }
                }
                if s == 0 {
                    continue;
                }
                owners[s][0] += added;
                owners[s][1] += added;
            }
            let w = &mut widths[s];
            if w.len() <= l as usize {
                if w.is_empty() {
                    w.reserve(card_depth);
                }
                w.resize(l as usize + 1, 0);
                if s != 0 {
                    card_depth = card_depth.max(w.len());
                }
            }
            w[l as usize] += added;
        }
        let [root_owners, owners @ ..] = owners;
        let [root_width, widths @ ..] = widths;
        let cards = (0..52u8)
            .filter(|&c| owners[c as usize] != [0, 0])
            .collect();
        HuLayout {
            seg,
            level,
            cards,
            root_owners,
            root_width,
            card_owners: owners.into(),
            card_width: widths.into(),
            num_roots,
            nh: plan.nh,
            small: plan.small.is_some(),
        }
    }

    /// Reach slots per player and cfv slots of the plan `regroup` builds
    /// for `groups`.
    pub fn grouped_blocks(&self, groups: &[Vec<u8>]) -> ([usize; 2], usize) {
        let mut peak = GroupMax::root(self);
        let mut group = CardGroup::default();
        for cards in groups {
            group.clear();
            for &c in cards {
                group.add(self, c);
            }
            peak = peak.including(&group);
        }
        peak.blocks(self)
    }

    /// Device bytes of reach and cfv under `groups` (f32).
    pub fn grouped_staging(&self, groups: &[Vec<u8>]) -> (u64, u64) {
        self.staging(self.grouped_blocks(groups))
    }

    fn staging(&self, (r, c): ([usize; 2], usize)) -> (u64, u64) {
        let nh_max = self.nh[0].max(self.nh[1]) as u64;
        (
            (0..2)
                .map(|p| reach_words(r[p] * self.nh[p], self.small) as u64 * 4)
                .sum(),
            c as u64 * nh_max * 4,
        )
    }

    /// Groups of at most `k` cards, in card order.
    pub fn chunks(&self, k: usize) -> Vec<Vec<u8>> {
        self.cards.chunks(k.max(1)).map(|c| c.to_vec()).collect()
    }

    /// Fewest groups the greedy pass (cards in order, a new group whenever
    /// the next card would overflow) finds whose reach + cfv fit `scratch`
    /// bytes; None when not even single cards do (multiway `group_cards`).
    pub fn group_cards(&self, scratch: u64) -> Option<Vec<Vec<u8>>> {
        if self.cards.is_empty() {
            return Some(Vec::new());
        }
        let fits = |peak: GroupMax| {
            let (r, c) = self.staging(peak.blocks(self));
            r + c <= scratch
        };
        let mut groups = Vec::new();
        let mut start = 0;
        let mut group = CardGroup::default();
        let mut peak = GroupMax::root(self);
        for (i, &c) in self.cards.iter().enumerate() {
            group.add(self, c);
            // Growing a group can only increase each of its widths and
            // owner counts. The last accepted peak is still a lower bound.
            let trial = peak.including(&group);
            if fits(trial) {
                peak = trial;
                continue;
            }
            if i == start {
                return None;
            }
            // Close the last fitting prefix and retry this card on its own.
            groups.push(self.cards[start..i].to_vec());
            start = i;
            group.clear();
            group.add(self, c);
            peak = peak.including(&group);
            if !fits(peak) {
                return None;
            }
        }
        groups.push(self.cards[start..].to_vec());
        Some(groups)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_sizes, SpotConfig, StreetSizing, TreeConfig};

    fn group_spot(board: &str, stack: f64) -> Spot {
        let sizing = || StreetSizing {
            bet: parse_sizes("50").unwrap(),
            raise: parse_sizes("2.5x").unwrap(),
            donk: vec![],
        };
        Spot::new(SpotConfig {
            board: board.into(),
            range_oop: "AA,KK,QQ,JJ,TT,99,AKs,AQs,JTs,87s,AKo".into(),
            range_ip: "AA,QQ,TT,77,55,AQs,KQs,QJs,98s,AQo".into(),
            tree: TreeConfig {
                starting_pot: 10.0,
                effective_stack: stack,
                oop: [sizing(), sizing(), sizing()],
                ip: [sizing(), sizing(), sizing()],
                ..Default::default()
            },
        })
        .unwrap()
    }

    /// Turn-grouped plans (no device): slot invariants of every sweep, the
    /// layout's byte account equals the plan's, and everything except the
    /// reach/cfv slots and work-list order matches the resident plan.
    #[test]
    fn plan_groups_hu_slots() {
        // flop with flop all-in runouts (stack 40), a deeper flop, a turn root
        for (board, stack) in [("KsQs2d", 40.0), ("Td9d6h", 90.0), ("Qs7h2dKh", 40.0)] {
            let spot = group_spot(board, stack);
            for iso in [false, true] {
                let resident = GpuPlan::build_with(
                    &spot,
                    iso,
                    &PlanOptions {
                        terminal_scratch: true,
                        ..Default::default()
                    },
                );
                let layout = HuLayout::from_plan(&spot, &resident);
                assert!(!layout.cards.is_empty());
                if !iso {
                    assert_eq!(layout.cards.len(), 52 - spot.board.len());
                }
                for p in 0..2 {
                    let owners: usize = layout.root_owners[p]
                        + layout.card_owners.iter().map(|o| o[p]).sum::<usize>();
                    assert_eq!(
                        owners, resident.reach_blocks[p],
                        "{board} iso={iso}: owners partition"
                    );
                }
                let all = layout.chunks(52);
                for groups in [layout.chunks(1), layout.chunks(3), all.clone()] {
                    let label = format!("{board} iso={iso} {} groups", groups.len());
                    let plan = GpuPlan::build_grouped(
                        &spot,
                        iso,
                        &PlanOptions {
                            terminal_scratch: true,
                            ..Default::default()
                        },
                        &groups,
                    )
                    .unwrap();
                    assert_eq!(plan.groups, groups);
                    assert_eq!(plan.sweeps.len(), 1 + groups.len(), "{label}");
                    assert!(plan.terminal_scratch);
                    assert_eq!(
                        layout.grouped_blocks(&groups),
                        (plan.reach_blocks, plan.cfv_blocks),
                        "{label}"
                    );
                    let (r, c) = layout.grouped_staging(&groups);
                    assert_eq!(r + c, plan.staging_bytes(), "{label}");
                    assert_eq!(plan.arena_elements, resident.arena_elements);
                    assert_eq!(plan.node_data_off, resident.node_data_off);
                    assert_eq!(plan.table_bytes(), resident.table_bytes());
                    assert!(
                        plan.reach_blocks[0] <= resident.reach_blocks[0]
                            && plan.reach_blocks[1] <= resident.reach_blocks[1]
                    );
                    assert_eq!(plan.cfv_slot[0], 0);
                    for slots in &plan.reach_slot {
                        assert_eq!(slots[0], 0);
                    }
                    let sweep_of = |n: usize| match layout.seg[n] {
                        0 => 0,
                        sg => 1 + groups.iter().position(|g| g.contains(&(sg - 1))).unwrap(),
                    };
                    let scratch_end = plan.cfv_blocks - layout.num_roots;
                    // every reached node is listed once, in its sweep at its level
                    let mut seen = vec![false; plan.num_nodes];
                    let mut roots = std::collections::HashSet::new();
                    for (s, sw) in plan.sweeps.iter().enumerate() {
                        let mut prev: std::collections::HashSet<usize> = Default::default();
                        for (l, ls) in sw.levels.iter().enumerate() {
                            let mut live = std::collections::HashSet::new();
                            for (nodes, sp) in [
                                (&plan.action_nodes, ls.action),
                                (&plan.chance_nodes, ls.chance),
                                (&plan.fold_nodes, ls.fold),
                                (&plan.show_nodes, ls.show),
                            ] {
                                for &n in &nodes[sp.start as usize..(sp.start + sp.count) as usize]
                                {
                                    let n = n as usize;
                                    assert!(
                                        !std::mem::replace(&mut seen[n], true),
                                        "{label}: node {n} listed twice"
                                    );
                                    assert_eq!(
                                        (sweep_of(n), layout.level[n] as usize),
                                        (s, l),
                                        "{label}: node {n}"
                                    );
                                    let slot = plan.cfv_slot[n] as usize;
                                    if s > 0 && l == 0 {
                                        assert!(
                                            slot >= scratch_end && slot < plan.cfv_blocks,
                                            "{label}: group root resident"
                                        );
                                        assert!(
                                            roots.insert(slot),
                                            "{label}: group roots distinct"
                                        );
                                    } else {
                                        assert!(
                                            slot < scratch_end,
                                            "{label}: scratch below the resident roots"
                                        );
                                        assert!(
                                            live.insert(slot),
                                            "{label}: same-level outputs cannot alias"
                                        );
                                    }
                                }
                            }
                            assert!(
                                live.is_disjoint(&prev),
                                "{label}: a parent cannot overwrite child input storage"
                            );
                            prev = live;
                            for (&par, &child) in plan.chance_parents
                                [ls.edge.start as usize..(ls.edge.start + ls.edge.count) as usize]
                                .iter()
                                .zip(
                                    &plan.chance_children[ls.edge.start as usize
                                        ..(ls.edge.start + ls.edge.count) as usize],
                                )
                            {
                                assert_eq!(
                                    (sweep_of(par as usize), layout.level[par as usize] as usize),
                                    (s, l),
                                    "{label}: edge level"
                                );
                                assert_eq!(sweep_of(child as usize), s);
                            }
                        }
                        let e = sw.entry;
                        assert_eq!(
                            e.count == 0,
                            s == 0,
                            "{label}: groups and only groups are entered"
                        );
                        for i in e.start as usize..(e.start + e.count) as usize {
                            let (par, child) = (
                                plan.chance_parents[i] as usize,
                                plan.chance_children[i] as usize,
                            );
                            assert_eq!(sweep_of(par), 0);
                            assert_eq!(
                                (sweep_of(child), layout.level[child]),
                                (s, 0),
                                "{label}: entry child is a group root"
                            );
                        }
                    }
                    assert_eq!(roots.len(), layout.num_roots);
                    for n in 0..plan.num_nodes {
                        assert_eq!(
                            seen[n],
                            resident.cfv_slot[n] != u32::MAX,
                            "{label}: node {n} reached"
                        );
                    }
                    for &child in &plan.cc_child {
                        assert_ne!(plan.cfv_slot[child as usize], u32::MAX);
                    }
                    // reach: owners inside the node's sweep; one owner per slot and sweep
                    for p in 0..2 {
                        let mut owner_of: std::collections::HashMap<(usize, u32), u32> =
                            Default::default();
                        for n in 0..plan.num_nodes {
                            if !seen[n] {
                                continue;
                            }
                            let owner = plan.reach_src[p][n];
                            assert_eq!(
                                sweep_of(owner as usize),
                                sweep_of(n),
                                "{label}: owner in the node's sweep"
                            );
                            let slot = plan.reach_slot[p][n];
                            assert!((slot as usize) < plan.reach_blocks[p]);
                            assert_eq!(slot, plan.reach_slot[p][owner as usize]);
                            let prev = owner_of.insert((sweep_of(n), slot), owner);
                            assert!(
                                prev.is_none_or(|o| o == owner),
                                "{label}: slot {slot} has two owners"
                            );
                            if sweep_of(n) > 0 {
                                assert!(
                                    slot as usize >= layout.root_owners[p],
                                    "{label}: groups above the root part"
                                );
                            }
                        }
                    }
                }
                // a partition is required
                let mut bad = layout.chunks(1);
                bad.pop();
                assert!(GpuPlan::build_grouped(
                    &spot,
                    iso,
                    &PlanOptions {
                        terminal_scratch: true,
                        ..Default::default()
                    },
                    &bad
                )
                .is_err());
                // the greedy grouping honours its budget and is never worse than single cards
                let single = {
                    let (r, c) = layout.grouped_staging(&layout.chunks(1));
                    r + c
                };
                let whole = {
                    let (r, c) = layout.grouped_staging(&all);
                    r + c
                };
                assert!(layout.group_cards(single - 1).is_none_or(|g| {
                    let (r, c) = layout.grouped_staging(&g);
                    r + c < single
                }));
                assert_eq!(layout.group_cards(whole).map(|g| g.len()), Some(1));
                let mid = (single + whole) / 2;
                if let Some(g) = layout.group_cards(mid) {
                    let (r, c) = layout.grouped_staging(&g);
                    assert!(r + c <= mid);
                    let mut cards: Vec<u8> = g.concat();
                    cards.sort_unstable();
                    assert_eq!(cards, layout.cards);
                }
            }
        }
    }

    #[test]
    fn showdown_sort_preserves_tie_order() {
        // Small, packed ids, widely separated ids, and a level too large
        // for packed indices. Give the comparison sort plenty of ties.
        for (len, step) in [
            (255u32, 1),
            (256, 1),
            (8192, 1),
            (8192, 1009),
            ((1 << 21) + 1, 1),
        ] {
            let base = u32::MAX - len * step;
            let mut nodes: Vec<_> = (0..len).map(|i| base + i * step).collect();
            let mut expected = nodes.clone();
            let key = |n: u32| if len > 8192 { (n % 2) * 1175 } else { n % 1176 };
            expected.sort_unstable_by_key(|&n| key(n));
            sort_show_level(&mut nodes, &key);
            assert_eq!(nodes, expected, "len={len} step={step}");
        }
    }

    #[test]
    fn cluster_copies_follow_the_chance_tables() {
        let spot = group_spot("Td9d6h", 40.0);
        let opts = PlanOptions {
            clusters: Some(Clusters {
                turns: 5,
                rivers: 4,
            }),
            ..Default::default()
        };
        for iso in [false, true] {
            let plan = GpuPlan::build_with(&spot, iso, &opts);
            let layout = HuLayout::from_plan(&spot, &plan);
            assert!(plan.cluster_rivers.is_some());
            assert!(!plan.turn_branches.is_empty() && !plan.river_branches.is_empty());
            let mut turns = plan.turn_branches.iter();
            let mut rivers = plan.river_branches.iter();

            // Only the extra cluster representatives need copies. Suit
            // twins have their own permutation and all-ins deal every card.
            let mut chances = plan.chance_nodes.clone();
            chances.sort_unstable_by_key(|&n| plan.cc_start[n as usize]);
            for ni in chances {
                let ni = ni as usize;
                let mut dealt = Dealt::default();
                if layout.seg[ni] != 0 {
                    dealt = dealt.push(layout.seg[ni] - 1);
                }
                let start = plan.node_children_start[ni] as usize;
                let mut i = plan.cc_start[ni] as usize;
                for c in 0..52u8 {
                    let child = spot.tree.children[start + c as usize];
                    if child == SENTINEL || dealt.contains(c) {
                        continue;
                    }
                    if plan.cc_perm[i] == 0 && child != plan.cc_child[i] {
                        let branch = if dealt.len == 0 {
                            turns.next()
                        } else {
                            rivers.next()
                        }
                        .unwrap();
                        let rep = plan.cc_card[i] as u8;
                        assert_eq!((branch.from, branch.to), (plan.cc_child[i], child));
                        assert_eq!(branch.from, spot.tree.children[start + rep as usize]);
                        assert_eq!(branch.from_dealt.cards, dealt.push(rep).cards);
                        assert_eq!(branch.to_dealt.cards, dealt.push(c).cards);
                        assert_eq!(branch.from_dealt.len, dealt.len + 1);
                        assert_eq!(branch.to_dealt.len, dealt.len + 1);
                    }
                    i += 1;
                }
                assert_eq!(i, (plan.cc_start[ni] + plan.cc_count[ni]) as usize);
            }
            assert!(turns.next().is_none() && rivers.next().is_none());
        }
    }

    #[test]
    fn river_bounds_match_strength_comparisons() {
        for board in ["KsQs2d", "Qs7h2dKh", "AsKsQsJsTs"] {
            let sizing = || StreetSizing {
                bet: parse_sizes("50").unwrap(),
                raise: vec![],
                donk: vec![],
            };
            let spot = Spot::new(SpotConfig {
                board: board.into(),
                range_oop: "AA,KK,QQ,JJ,TT,99,AKs,AQs,JTs,87s,AKo".into(),
                range_ip: "AA,QQ,TT,77,55,AQs,KQs,QJs,98s,AQo".into(),
                tree: TreeConfig {
                    starting_pot: 10.0,
                    effective_stack: 20.0,
                    oop: [sizing(), sizing(), sizing()],
                    ip: [sizing(), sizing(), sizing()],
                    ..Default::default()
                },
            })
            .unwrap();
            for (iso, terminal_scratch) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                let plan = GpuPlan::build_with(
                    &spot,
                    iso,
                    &PlanOptions {
                        terminal_scratch,
                        ..Default::default()
                    },
                );
                assert_eq!(plan.terminal_scratch, terminal_scratch);
                assert_eq!(plan.cfv_slot[0], 0);
                let mut used = vec![false; plan.cfv_blocks];
                let mut terminals = std::collections::HashSet::new();
                if !terminal_scratch {
                    for &node in plan.fold_nodes.iter().chain(&plan.show_nodes) {
                        let slot = plan.cfv_slot[node as usize] as usize;
                        assert!(
                            terminals.insert(slot),
                            "terminal caches must remain distinct"
                        );
                        used[slot] = true;
                    }
                }
                let mut live = vec![std::collections::HashSet::new(); plan.num_levels];
                for l in 0..plan.num_levels {
                    let mut lists = vec![
                        (&plan.action_nodes, &plan.action_spans),
                        (&plan.chance_nodes, &plan.chance_node_spans),
                    ];
                    if terminal_scratch {
                        // terminals are scratch outputs of their level like everything else
                        lists.push((&plan.fold_nodes, &plan.fold_spans));
                        lists.push((&plan.show_nodes, &plan.show_spans));
                    }
                    for (nodes, spans) in lists {
                        let span = spans[l];
                        for &node in &nodes[span.start as usize..(span.start + span.count) as usize]
                        {
                            let slot = plan.cfv_slot[node as usize] as usize;
                            assert!(live[l].insert(slot), "same-level outputs cannot alias");
                            assert!(
                                !terminals.contains(&slot),
                                "scratch cannot overwrite cached terminals"
                            );
                            used[slot] = true;
                        }
                    }
                    if l > 0 {
                        assert!(
                            live[l].is_disjoint(&live[l - 1]),
                            "a parent cannot overwrite child input storage"
                        );
                    }
                }
                let resident = GpuPlan::build(&spot, iso);
                if terminal_scratch {
                    assert!(plan.cfv_blocks <= resident.cfv_blocks);
                    // only the cfv layout differs
                    assert_eq!(plan.reach_blocks, resident.reach_blocks);
                    assert_eq!(plan.arena_elements, resident.arena_elements);
                    assert_eq!(plan.table_bytes(), resident.table_bytes());
                }
                assert!(used.iter().all(|&used| used));
                for &child in &plan.cc_child {
                    assert_ne!(plan.cfv_slot[child as usize], u32::MAX);
                }
                for p in 0..2 {
                    assert_eq!(plan.reach_slot[p][0], 0);
                    let mut owner_for_slot = vec![u32::MAX; plan.reach_blocks[p]];
                    let mut slot_for_owner = vec![u32::MAX; plan.num_nodes];
                    for (&owner, &slot) in plan.reach_src[p].iter().zip(&plan.reach_slot[p]) {
                        let previous = &mut owner_for_slot[slot as usize];
                        assert!(*previous == u32::MAX || *previous == owner);
                        *previous = owner;
                        let previous = &mut slot_for_owner[owner as usize];
                        assert!(*previous == u32::MAX || *previous == slot);
                        *previous = slot;
                    }
                    assert!(owner_for_slot.iter().all(|&owner| owner != u32::MAX));
                    for slot in 0..plan.num_slots {
                        let start = plan.riv_off[p][slot] as usize;
                        let end = start + plan.riv_cnt[p][slot] as usize;
                        let ob = plan.riv_off[1 - p][slot] as usize;
                        let oe = ob + plan.riv_cnt[1 - p][slot] as usize;
                        let opponents = &plan.riv_sorted_str[1 - p][ob..oe];
                        for i in start..end {
                            let strength = plan.riv_sorted_str[p][i];
                            let rb = plan.riv_rank_bounds[p][i];
                            let lower = (rb & 0xffff) as usize;
                            let upper = (rb >> 16) as usize;
                            assert_eq!(lower, opponents.iter().filter(|&&s| s < strength).count());
                            assert_eq!(upper, opponents.iter().filter(|&&s| s <= strength).count());
                            for (pos, &other) in opponents.iter().enumerate() {
                                assert_eq!(pos < lower, other < strength);
                                assert_eq!(pos >= upper, other > strength);
                            }
                            let hand_idx = plan.riv_sorted_idx[p][i] as usize;
                            let c1 = plan.hand_c1[p][hand_idx] as usize;
                            let c2 = plan.hand_c2[p][hand_idx] as usize;
                            let cb = plan.riv_card_bounds[p][i];
                            let bounds = [
                                (c1, (cb & 0xff) as usize, ((cb >> 8) & 0xff) as usize),
                                (c2, ((cb >> 16) & 0xff) as usize, (cb >> 24) as usize),
                            ];
                            for (card, l_got, u_got) in bounds {
                                let c0 = plan.riv_card_off[1 - p][slot * 53 + card] as usize;
                                let c1_off =
                                    plan.riv_card_off[1 - p][slot * 53 + card + 1] as usize;
                                let positions = &plan.riv_card_pos[1 - p][c0..c1_off];
                                assert!(positions.windows(2).all(|w| w[0] < w[1]));
                                assert_eq!(
                                    l_got,
                                    positions
                                        .iter()
                                        .filter(|&&pos| (pos as usize) < lower)
                                        .count()
                                );
                                assert_eq!(
                                    u_got,
                                    positions
                                        .iter()
                                        .filter(|&&pos| (pos as usize) < upper)
                                        .count()
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn up_show_prefix_matches_brute_force() {
        let spots = [
            // Unpaired river with ties, overlapping combos, and wide/narrow asymmetry.
            (
                "AsKsQh7d2c",
                "AA,KK,QQ,AK,AQ,KQ,A7s,K7s,JTs,T9s,98s,76s,22",
                "AA,KK,QQ,JJ,TT,AK,AQ,AJ,KQ,KJ,QJ,A7s,87s,65s",
            ),
            // Paired turn (many ties & card-removal edge cases across all 48 rivers).
            (
                "KsKd7h2c",
                "AA,KK,QQ,JJ,AK,AQ,KQ,K7s,A7s,98s,76s,65s",
                "AA,KK,QQ,TT,AK,AJ,KJ,K9s,77,87s,54s,22",
            ),
        ];
        let (win, lose, tie) = (137.5f32, -62.5f32, 37.5f32);
        for (board, roop, rip) in spots {
            let sizing = || StreetSizing {
                bet: parse_sizes("75").unwrap(),
                raise: parse_sizes("100").unwrap(),
                donk: vec![],
            };
            let spot = Spot::new(SpotConfig {
                board: board.into(),
                range_oop: roop.into(),
                range_ip: rip.into(),
                tree: TreeConfig {
                    starting_pot: 100.0,
                    effective_stack: 150.0,
                    oop: [sizing(), sizing(), sizing()],
                    ip: [sizing(), sizing(), sizing()],
                    ..Default::default()
                },
            })
            .unwrap();
            let plan = GpuPlan::build(&spot, true);
            for p in 0..2 {
                let opp = 1 - p;
                let nh_p = plan.nh[p];
                let nh_o = plan.nh[opp];
                // Deterministic non-uniform reaches (some zeros, wide dynamic range).
                let ro: Vec<f32> = (0..nh_o)
                    .map(|j| {
                        if j % 11 == 0 {
                            0.0
                        } else {
                            let h = ((j as u32).wrapping_mul(2654435761) >> 20) as f32;
                            0.01 + h / 4096.0
                        }
                    })
                    .collect();
                for slot in 0..plan.num_slots {
                    let m_o = plan.riv_cnt[opp][slot] as usize;
                    let ob = plan.riv_off[opp][slot] as usize;
                    let m_p = plan.riv_cnt[p][slot] as usize;
                    let pb = plan.riv_off[p][slot] as usize;

                    // Mirror up_show's blocked-128 scan + per-card prefix scan.
                    let reach_sh: Vec<f32> = (0..m_o)
                        .map(|k| ro[plan.riv_sorted_idx[opp][ob + k] as usize])
                        .collect();
                    let block = 128usize;
                    let chunk = m_o.div_ceil(block);
                    let mut prefix = vec![0.0f32; m_o];
                    let mut chunk_sum = vec![0.0f32; block + 1];
                    for tid in 0..block {
                        let lo_k = tid * chunk;
                        let hi_k = (lo_k + chunk).min(m_o);
                        let mut acc = 0.0f32;
                        for k in lo_k..hi_k {
                            acc += reach_sh[k];
                            prefix[k] = acc;
                        }
                        chunk_sum[tid + 1] = acc;
                    }
                    // Warp-0 4-per-lane scan mirror.
                    let mut lane_totals = [0.0f32; 32];
                    let mut lane_v = [[0.0f32; 4]; 32];
                    for lane in 0..32 {
                        let b4 = lane * 4 + 1;
                        let v0 = chunk_sum[b4];
                        let v1 = v0 + chunk_sum[b4 + 1];
                        let v2 = v1 + chunk_sum[b4 + 2];
                        let v3 = v2 + chunk_sum[b4 + 3];
                        lane_v[lane] = [v0, v1, v2, v3];
                        lane_totals[lane] = v3;
                    }
                    for off in [1, 2, 4, 8, 16] {
                        let prev = lane_totals;
                        for lane in off..32 {
                            lane_totals[lane] += prev[lane - off];
                        }
                    }
                    chunk_sum[0] = 0.0;
                    for lane in 0..32 {
                        let prev = if lane == 0 {
                            0.0
                        } else {
                            lane_totals[lane - 1]
                        };
                        let b4 = lane * 4 + 1;
                        for j in 0..4 {
                            chunk_sum[b4 + j] = prev + lane_v[lane][j];
                        }
                    }
                    for (tid, &base) in chunk_sum.iter().take(block).enumerate() {
                        let lo_k = (tid * chunk).min(m_o);
                        let hi_k = (lo_k + chunk).min(m_o);
                        for pval in &mut prefix[lo_k..hi_k] {
                            *pval += base;
                        }
                    }
                    let total = if m_o > 0 { prefix[m_o - 1] } else { 0.0 };

                    let card_base = plan.riv_card_off[opp][slot * 53] as usize;
                    let mut card_rel = [0usize; 53];
                    for (c, slot_rel) in card_rel.iter_mut().enumerate() {
                        *slot_rel = plan.riv_card_off[opp][slot * 53 + c] as usize - card_base;
                    }
                    let mut card_sh: Vec<u32> =
                        plan.riv_card_pos[opp][card_base..card_base + 2 * m_o].to_vec();
                    let mut card_tot = [0.0f32; 52];
                    for (c, tot_out) in card_tot.iter_mut().enumerate() {
                        let mut cacc = 0.0f32;
                        for entry in &mut card_sh[card_rel[c]..card_rel[c + 1]] {
                            cacc += reach_sh[*entry as usize];
                            *entry = cacc.to_bits();
                        }
                        *tot_out = cacc;
                    }

                    let mut got = vec![0.0f32; nh_p];
                    for k in 0..m_p {
                        let i = plan.riv_sorted_idx[p][pb + k] as usize;
                        let rb = plan.riv_rank_bounds[p][pb + k];
                        let lb = (rb & 0xffff) as usize;
                        let ub = (rb >> 16) as usize;
                        let mut lower = if lb > 0 { prefix[lb - 1] } else { 0.0 };
                        let mut higher = total - if ub > 0 { prefix[ub - 1] } else { 0.0 };
                        let cb = plan.riv_card_bounds[p][pb + k];
                        let l1 = (cb & 0xff) as usize;
                        let u1 = ((cb >> 8) & 0xff) as usize;
                        let l2 = ((cb >> 16) & 0xff) as usize;
                        let u2 = (cb >> 24) as usize;
                        let c1 = plan.hand_c1[p][i] as usize;
                        let c2 = plan.hand_c2[p][i] as usize;
                        let o1 = card_rel[c1];
                        let o2 = card_rel[c2];
                        let tot1 = card_tot[c1];
                        let low1 = if l1 > 0 {
                            f32::from_bits(card_sh[o1 + l1 - 1])
                        } else {
                            0.0
                        };
                        let high1 = tot1
                            - if u1 > 0 {
                                f32::from_bits(card_sh[o1 + u1 - 1])
                            } else {
                                0.0
                            };
                        let tot2 = card_tot[c2];
                        let low2 = if l2 > 0 {
                            f32::from_bits(card_sh[o2 + l2 - 1])
                        } else {
                            0.0
                        };
                        let high2 = tot2
                            - if u2 > 0 {
                                f32::from_bits(card_sh[o2 + u2 - 1])
                            } else {
                                0.0
                            };
                        let sc = plan.same_combo[p][i];
                        let same_r = if sc != SENTINEL { ro[sc as usize] } else { 0.0 };
                        let valid = total - (tot1 + tot2) + same_r;
                        lower -= low1 + low2;
                        higher -= high1 + high2;
                        let tied = valid - lower - higher;
                        got[i] = win * lower + lose * higher + tie * tied;
                    }

                    // Brute-force pairwise showdown in f64 (exact ground truth).
                    for k in 0..m_p {
                        let i = plan.riv_sorted_idx[p][pb + k] as usize;
                        let my_str = plan.riv_sorted_str[p][pb + k];
                        let my_mask = plan.hand_mask[p][i];
                        let mut expected = 0.0f64;
                        for j in 0..m_o {
                            let oi = plan.riv_sorted_idx[opp][ob + j] as usize;
                            if (my_mask & plan.hand_mask[opp][oi]) != 0 {
                                continue;
                            }
                            let opp_str = plan.riv_sorted_str[opp][ob + j];
                            let payoff = if my_str > opp_str {
                                win as f64
                            } else if my_str < opp_str {
                                lose as f64
                            } else {
                                tie as f64
                            };
                            expected += payoff * ro[oi] as f64;
                        }
                        let diff = (got[i] as f64 - expected).abs();
                        assert!(
                            diff < 1e-2 && diff <= 1e-4 * expected.abs().max(1.0),
                            "board {board} p={p} slot={slot} hand={i}: got={} expected={expected} diff={diff}",
                            got[i]
                        );
                    }
                }
            }
        }
    }
}
