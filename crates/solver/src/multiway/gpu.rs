//! Three-player CFR on the graphics card (`crate::device`): level-synchronous
//! sweeps over the public tree with the arenas resident in VRAM.
//!
//! Suit isomorphism: when a suit swap leaves the board and all three ranges
//! as they are, only one card of every group of equivalent turn or river
//! cards is swept (as the CPU solver does). The branches left out are not in
//! the arenas, reaches or work lists; chance nodes read their values from the
//! twin card's branch with the hands' suits swapped (`mw_up_chance_iso`), and
//! `MwSolver::ensure_symmetric` fills them in after a download. Boards without
//! such a swap run exactly the full tree.
//!
//! The card is told only of the nodes that are swept, numbered without gaps
//! (`Layout::nodes`), so its tables and per-node scales have no room for the
//! rest. With every node swept a node has the same number as in the tree.
//!
//! One iteration is three traversals. Before traversal p only the player
//! updated last, (p + 2) % 3, needs its reach recomputed; the up sweep then
//! evaluates terminals, chance averages and action nodes level by level.
//! Each traversal is captured into a CUDA graph after the first iteration.
//!
//! Large trees: the arenas can be stored compressed on the device (i16
//! regrets, u16 strategy sums, per-node scales, as in `Storage::Compressed`),
//! and the subtrees below the first chance layer (turn cards for a flop
//! root, river cards for a turn root) can be swept in groups that share one
//! scratch region for reaches and values. Only the root part's reaches and
//! the group roots' values stay resident.
//!
//! Spots too large even for that: with [`SmallNumbers`] the reaches take 16
//! bits instead of 32 and the river's numbers 8 or 16 (kernels.cu compiled
//! with `SMALL_NUMBERS`). Only the app asks for it, and it runs only when
//! nothing above fits.

use std::{collections::HashMap, sync::Arc};

use rayon::prelude::*;

use super::{
    game::MwSpot,
    solver::{Dealt, MwProgress, MwSolver},
    tree::{
        others, MwNode, MwTree, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, NP,
    },
};
use crate::{
    cfr::{Algorithm, Discounts},
    clusters::{self, Branch, CardGroups, Clusters},
    device::driver::{
        sys, CudaContext, CudaFunction, CudaGraph, CudaModule, CudaSlice, CudaStream, DevicePtr,
        DeviceRepr, LaunchConfig, PushKernelArg, ValidAsZeroBits,
    },
    gpu::e,
    gpu::{small, RiverMode},
    store::{Storage, Store},
    tree::SENTINEL,
};

const BLOCK: u32 = 128;
/// VRAM left free for the driver, graphs and fragmentation.
const HEADROOM: u64 = 512 << 20;
/// Most actions a node may have on compressed arenas (kernel register array).
const MAX_ACTIONS_Q: usize = 16;

pub(crate) const KERNELS: &str = concat!(include_str!("kernels.cu"), "\n", include_str!("ends.cu"));
/// The same for solves in small numbers.
pub(crate) const SMALL_KERNELS: &str = concat!(
    "#define SMALL_NUMBERS 1\n",
    include_str!("kernels.cu"),
    "\n",
    include_str!("ends.cu")
);

/// Pushes every argument (bound to a local so it outlives the launch) and
/// launches `$f` on `$stream`.
macro_rules! launch {
    ($stream:expr, $f:expr, $cfg:expr, [$($a:expr),* $(,)?]) => {
        launch!($stream, $f, $cfg, [$($a),*], &[])
    };
    // `$more`: 64-bit arguments after those, for a solve in small numbers.
    ($stream:expr, $f:expr, $cfg:expr, [$($a:expr),* $(,)?], $more:expr) => {{
        let mut b = $stream.launch_builder($f);
        $( let v = $a; b.arg(&v); )*
        let more: &[u64] = $more;
        for v in more { b.arg(v); }
        unsafe { b.launch($cfg) }.map(|_| ()).map_err(e)
    }};
}

#[derive(Clone, Copy, Default, Debug)]
struct Span {
    start: i32,
    count: i32,
}

#[derive(Clone, Copy, Default, Debug)]
struct LevelSpans {
    action: Span,
    chance: Span,
    edge: Span,
    fold: Span,
    show: Span,
}

/// One level-synchronous sweep: the root part, or one group of subtrees
/// below the first chance layer (entered through `entry` chance edges).
#[derive(Clone, Default, Debug)]
struct Sweep {
    levels: Vec<LevelSpans>,
    entry: Span,
}

/// Tree structure shared by every grouping choice.
struct Layout {
    order: Vec<u32>,
    /// 0 = root part, 1 + c = below first-layer card c.
    seg: Vec<u8>,
    /// Level within the node's segment (group roots are level 0).
    level: Vec<u32>,
    dealt: Vec<Dealt>,
    /// Reach slots per player and level widths of the root part.
    root_slots: [usize; NP],
    root_width: Vec<u32>,
    /// Per first-layer card: reach slots per player and level widths
    /// (level 0, the group roots, excluded: their values are resident).
    card_slots: Vec<[usize; NP]>,
    card_width: Vec<Vec<u32>>,
    num_roots: usize,
    /// Suit isomorphism (None when every branch is swept, or with `folded`).
    twins: Option<Twins>,
    /// One card solved for each group of similar ones (a first pass).
    folded: Option<Folded>,
    /// Arena offset of every swept action node, and entries per player: the
    /// tree's own offsets with the branches left out squeezed out.
    data_offset: Vec<u64>,
    data_size: [u64; NP],
    /// The swept nodes in the tree's order: the card knows a node by its
    /// place here (its own number in the tree when every node is swept).
    nodes: Vec<u32>,
    /// Entries of the card's children table: those of the swept nodes.
    num_children: usize,
}

/// Chance children under suit isomorphism, parallel to `MwTree::children`.
struct Twins {
    /// The tree's children, with a card's twin branch in place of its own
    /// where that is not swept.
    children: Vec<u32>,
    /// Suit permutation taking the card onto its twin (0 = itself).
    perm: Vec<u8>,
}

/// Chance children when only one card of each group of similar ones is solved
/// (`clusters.rs`), parallel to `MwTree::children`. Suit twins fall into the
/// same group by themselves.
struct Folded {
    /// The tree's children without the branches left out.
    children: Vec<u32>,
    /// How many cards each branch counts for (0 = left out).
    count: Vec<u8>,
    /// The turn and river branches left out, and what each learns from.
    turns: Vec<Branch>,
    rivers: Vec<Branch>,
    /// Precomputed river equity tables from `CardGroups`, reused in `hand_over`.
    rivers_cache: Option<clusters::Rivers>,
}

/// A stretch of a player's arena that lies in one piece both on the device
/// and in the full tree.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    dev: usize,
    host: usize,
    len: usize,
}

/// Entries of a node in `MwTree::children`.
fn children_of(node: &MwNode) -> usize {
    match node.kind {
        KIND_ACTION => node.num_children as usize,
        KIND_CHANCE => 52,
        _ => 0,
    }
}

impl Layout {
    fn build(spot: &MwSpot, use_iso: bool, clusters: Option<Clusters>) -> Result<Layout, String> {
        let tree = &spot.tree;
        let nn = tree.nodes.len();
        let mut twins =
            (use_iso && clusters.is_none() && spot.suit_perms.len() > 1).then(|| Twins {
                children: tree.children.clone(),
                perm: vec![0u8; tree.children.len()],
            });
        let groups = clusters.map(|size| {
            let left = |dealt: &crate::game::Dealt| {
                (0..52u8)
                    .filter(|&c| spot.board_mask >> c & 1 == 0 && !dealt.contains(c))
                    .map(|c| (c, 1))
                    .collect()
            };
            CardGroups::new(spot, tree.root_street == 0, size, left)
        });
        let mut folded = groups.as_ref().map(|_| Folded {
            children: tree.children.clone(),
            count: tree
                .children
                .iter()
                .map(|&c| (c != SENTINEL) as u8)
                .collect(),
            turns: Vec::new(),
            rivers: Vec::new(),
            rivers_cache: None,
        });
        let mut seg = vec![0u8; nn];
        let mut level = vec![u32::MAX; nn];
        let mut dealt = vec![Dealt::default(); nn];
        let mut order: Vec<u32> = Vec::with_capacity(nn);
        level[0] = 0;
        order.push(0);
        let mut head = 0;
        let mut root_slots = [1usize; NP];
        let mut card_slots = vec![[0usize; NP]; 52];
        let mut num_roots = 0;
        let mut kids: Vec<(usize, Option<u8>)> = Vec::new();
        while head < order.len() {
            let n = order[head] as usize;
            head += 1;
            let node = &tree.nodes[n];
            kids.clear();
            match node.kind {
                KIND_ACTION => kids.extend(
                    (0..node.num_children as usize).map(|a| (tree.child(node, a) as usize, None)),
                ),
                KIND_CHANCE => {
                    let cs = node.children_start as usize;
                    let children = &tree.children[cs..cs + 52];
                    let valid = match use_iso {
                        true => spot.perms_fixing(dealt[n].as_slice()),
                        false => Vec::new(),
                    };
                    // runouts after an all-in have no decisions: every card is dealt
                    let decides =
                        |&c: &u32| c != SENTINEL && tree.nodes[c as usize].kind == KIND_ACTION;
                    let solved = (groups.as_ref())
                        .filter(|_| children.iter().any(decides))
                        .map(|g| g.after(&dealt[n].into()));
                    for c in 0..52u8 {
                        let ch = children[c as usize];
                        if ch == SENTINEL {
                            continue;
                        }
                        let (twin, k) = spot.card_rep(c, &valid);
                        if let (Some(f), Some(solved)) = (&mut folded, solved) {
                            let rep = solved[c as usize];
                            if rep == c {
                                let group = solved.iter().zip(children);
                                let group = group.filter(|g| *g.0 == c && *g.1 != SENTINEL);
                                f.count[cs + c as usize] = group.count() as u8;
                                kids.push((ch as usize, Some(c)));
                                continue;
                            }
                            f.children[cs + c as usize] = SENTINEL;
                            f.count[cs + c as usize] = 0;
                            // (the real solve fills suit twins itself)
                            if twin == c {
                                let branches = match node.street {
                                    1 => &mut f.turns,
                                    _ => &mut f.rivers,
                                };
                                branches.push(Branch {
                                    from: children[rep as usize],
                                    to: ch,
                                    from_dealt: dealt[n].push(rep).into(),
                                    to_dealt: dealt[n].push(c).into(),
                                });
                            }
                        } else if let (Some(t), true) = (&mut twins, twin != c) {
                            t.children[cs + c as usize] = children[twin as usize];
                            t.perm[cs + c as usize] = k as u8;
                        } else {
                            kids.push((ch as usize, Some(c)));
                        }
                    }
                }
                _ => {}
            }
            for &(c, card) in &kids {
                if level[c] != u32::MAX {
                    return Err("tree node reached twice".into());
                }
                if let (Some(k), 0) = (card, seg[n]) {
                    seg[c] = 1 + k;
                    level[c] = 0;
                    num_roots += 1;
                } else {
                    seg[c] = seg[n];
                    level[c] = level[n] + 1;
                }
                dealt[c] = match card {
                    Some(k) => dealt[n].push(k),
                    None => dealt[n],
                };
                let slots = if seg[c] == 0 {
                    &mut root_slots
                } else {
                    &mut card_slots[seg[c] as usize - 1]
                };
                for (k, s) in slots.iter_mut().enumerate() {
                    if card.is_some() || (node.kind == KIND_ACTION && node.player as usize == k) {
                        *s += 1;
                    }
                }
                order.push(c as u32);
            }
        }
        if twins.is_none() && folded.is_none() && order.len() != nn {
            return Err("tree has unreachable nodes".into());
        }
        if order.len() == nn {
            twins = None; // nothing left out: no card is dealt below the root
        }
        // The tree hands out arena offsets in node order.
        let mut data_offset = vec![0u64; nn];
        let mut data_size = [0u64; NP];
        let mut nodes = Vec::with_capacity(order.len());
        let mut num_children = 0;
        for (n, node) in tree.nodes.iter().enumerate() {
            if level[n] == u32::MAX {
                continue;
            }
            nodes.push(n as u32);
            num_children += children_of(node);
            if node.kind == KIND_ACTION {
                let p = node.player as usize;
                data_offset[n] = data_size[p];
                data_size[p] += node.num_children as u64 * spot.hands[p].len() as u64;
            }
        }
        let mut root_width = Vec::new();
        let mut card_width: Vec<Vec<u32>> = vec![Vec::new(); 52];
        for &n in &order {
            let (l, s) = (level[n as usize] as usize, seg[n as usize]);
            let w = if s == 0 {
                &mut root_width
            } else {
                &mut card_width[s as usize - 1]
            };
            if w.len() <= l {
                w.resize(l + 1, 0);
            }
            if s == 0 || l > 0 {
                w[l] += 1;
            }
        }
        if let (Some(f), Some(g)) = (&mut folded, groups) {
            f.rivers_cache = Some(g.into_rivers());
        }
        Ok(Layout {
            order,
            seg,
            level,
            dealt,
            root_slots,
            root_width,
            card_slots,
            card_width,
            num_roots,
            twins,
            folded,
            data_offset,
            data_size,
            nodes,
            num_children,
        })
    }

    /// Whether the node is swept (false: its branch is another one's twin, or
    /// left out by a first pass).
    fn swept(&self, n: usize) -> bool {
        self.level[n] != u32::MAX
    }

    /// Children table of the kernels.
    fn children<'a>(&'a self, spot: &'a MwSpot) -> &'a [u32] {
        match (&self.twins, &self.folded) {
            (Some(t), _) => &t.children,
            (_, Some(f)) => &f.children,
            _ => &spot.tree.children,
        }
    }

    /// The swept nodes' part of a table parallel to `MwTree::children`.
    fn of_swept<T: Copy>(&self, tree: &MwTree, table: &[T]) -> Vec<T> {
        if self.nodes.len() == tree.nodes.len() {
            return table.to_vec();
        }
        let mut part = Vec::with_capacity(self.num_children);
        for &n in &self.nodes {
            let node = &tree.nodes[n as usize];
            let start = node.children_start as usize;
            part.extend_from_slice(&table[start..start + children_of(node)]);
        }
        part
    }

    /// Where each player's device arena lies in the full tree's arena.
    fn runs(&self, spot: &MwSpot) -> [Vec<Run>; NP] {
        let mut runs: [Vec<Run>; NP] = Default::default();
        for (n, node) in spot.tree.nodes.iter().enumerate() {
            if node.kind != KIND_ACTION || !self.swept(n) {
                continue;
            }
            let p = node.player as usize;
            let len = node.num_children as usize * spot.hands[p].len();
            let (dev, host) = (self.data_offset[n] as usize, node.data_offset as usize);
            match runs[p].last_mut() {
                Some(r) if r.dev + r.len == dev && r.host + r.len == host => r.len += len,
                _ => runs[p].push(Run { dev, host, len }),
            }
        }
        runs
    }

    /// Reach bytes (`entry` each) and widest level of one group of
    /// first-layer cards.
    fn group_bytes(&self, cards: &[u8], nh: &[usize; NP], entry: usize) -> (u64, u32) {
        let mut reach = 0u64;
        let mut width: Vec<u32> = Vec::new();
        for &c in cards {
            let s = &self.card_slots[c as usize];
            reach += (0..NP).map(|k| (s[k] * nh[k] * entry) as u64).sum::<u64>();
            let w = &self.card_width[c as usize];
            if width.len() < w.len() {
                width.resize(w.len(), 0);
            }
            for (l, &x) in w.iter().enumerate() {
                width[l] += x;
            }
        }
        (reach, width.into_iter().max().unwrap_or(0))
    }

    /// Where the players' numbers lie when a solve keeps the river's apart,
    /// in arenas of their own (`RiverMode::is_compact`).
    fn split_river(&self, spot: &MwSpot) -> SplitRiver {
        let mut out = SplitRiver {
            offset: vec![0; spot.tree.nodes.len()],
            ..Default::default()
        };
        for (n, node) in spot.tree.nodes.iter().enumerate() {
            if node.kind != KIND_ACTION || !self.swept(n) {
                continue;
            }
            let (p, river) = (node.player as usize, node.street >= 2);
            let len = node.num_children as usize * spot.hands[p].len();
            let part = &mut out.parts[river as usize][p];
            let (dev, host) = (part.len, node.data_offset as usize);
            out.offset[n] = dev as u64 | if river { RIVER_BIT } else { 0 };
            part.len += len;
            match part.runs.last_mut() {
                Some(r) if r.dev + r.len == dev && r.host + r.len == host => r.len += len,
                _ => part.runs.push(Run { dev, host, len }),
            }
        }
        out
    }

    fn cards_present(&self) -> Vec<u8> {
        (0..52u8)
            .filter(|&c| self.card_slots[c as usize].iter().any(|&x| x > 0))
            .collect()
    }
}

/// Set in a node's arena offset when it lies in the river arenas
/// (`RIVER_BIT` in kernels.cu).
const RIVER_BIT: u64 = 1 << 63;

/// One player's numbers in the arenas of the first streets or of the river.
#[derive(Clone, Debug, Default)]
struct ArenaPart {
    len: usize,
    runs: Vec<Run>,
}

#[derive(Default)]
struct SplitRiver {
    /// By node, with `RIVER_BIT`.
    offset: Vec<u64>,
    /// The first streets, the river.
    parts: [[ArenaPart; NP]; 2],
}

/// When a solve may use small numbers ([`RiverMode`]): 16-bit reaches, and
/// fewer bits for the river than `Storage::Compressed` has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SmallNumbers {
    /// Never: a spot that does not fit otherwise is refused.
    #[default]
    Never,
    /// Only for a spot that does not fit otherwise.
    ToFit,
    /// Always, in this mode (tests and tuning).
    Always(RiverMode),
}

/// Memory of a plan, by part.
#[derive(Clone, Copy, Debug, Default)]
pub struct GpuBytes {
    pub arenas: u64,
    pub reach: u64,
    pub values: u64,
    pub tables: u64,
}

impl GpuBytes {
    pub fn total(&self) -> u64 {
        self.arenas + self.reach + self.values + self.tables
    }
}

/// Arena bytes of a solve in small numbers.
fn small_arena_bytes(spot: &MwSpot, layout: &Layout, river: RiverMode) -> u64 {
    let (mut early, mut last) = (0u64, 0u64);
    for (n, node) in spot.tree.nodes.iter().enumerate() {
        if node.kind == KIND_ACTION && layout.swept(n) {
            let len = node.num_children as u64 * spot.hands[node.player as usize].len() as u64;
            *(if node.street >= 2 {
                &mut last
            } else {
                &mut early
            }) += len;
        }
    }
    let river_bytes = if river.is_compact() {
        river.river_bytes(0) + river.river_bytes(1)
    } else {
        4
    };
    let gpu_nn = layout.order.len() as u64;
    early * 4 + last * river_bytes as u64 + gpu_nn * 4 * NP as u64 * 2
}

fn arena_bytes(layout: &Layout, storage: Storage, algo: Algorithm) -> u64 {
    let e: u64 = layout.data_size.iter().sum();
    let gpu_nn = layout.order.len() as u64;
    let pcfr = algo == Algorithm::PcfrPlus;
    match storage {
        Storage::F32 => e * if pcfr { 12 } else { 8 },
        Storage::Compressed => {
            e * if pcfr { 6 } else { 4 } + gpu_nn * 4 * NP as u64 * if pcfr { 3 } else { 2 }
        }
    }
}

fn table_bytes(spot: &MwSpot, layout: &Layout, river_slots: usize, lock_sigma_bytes: u64) -> u64 {
    let gpu_nn = layout.order.len() as u64;
    let children = layout.num_children as u64;
    // suit permutations: one per child, and the hands under each
    let twins = match &layout.twins {
        Some(_) => {
            children
                + (spot.suit_perms.len() * spot.hands.iter().map(Vec::len).sum::<usize>() * 4)
                    as u64
        }
        None => 0,
    };
    let counts = layout.folded.as_ref().map_or(0, |_| children);
    // per swept node: player, na, offset (8), children start, cdiv, class, river,
    // cfv slot, 3 reach slots, lock offset (8); level lists; chance edges.
    gpu_nn * 72
        + children * 4
        + river_slots as u64 * (2704 * 4 + 53 * 4 * NP as u64)
        + spot.hands.iter().map(|h| h.len() as u64 * 64).sum::<u64>()
        + twins
        + counts
        + lock_sigma_bytes
}

/// Bytes of one reach on the device.
fn reach_entry(small: Option<RiverMode>) -> usize {
    if small.is_some() {
        2
    } else {
        4
    }
}

/// Groups first-layer cards so each group's scratch fits `scratch` bytes.
/// None when even single cards do not fit.
fn group_cards(
    layout: &Layout,
    nh: &[usize; NP],
    scratch: u64,
    entry: usize,
) -> Option<Vec<Vec<u8>>> {
    let nh_max = *nh.iter().max().unwrap() as u64;
    let root_width = layout.root_width.iter().copied().max().unwrap_or(0) as u64;
    let cost = |cards: &[u8]| {
        let (reach, w) = layout.group_bytes(cards, nh, entry);
        reach + 2 * (w as u64).max(root_width) * nh_max * 4
    };
    let mut groups: Vec<Vec<u8>> = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    for c in layout.cards_present() {
        cur.push(c);
        if cost(&cur) > scratch {
            cur.pop();
            if cur.is_empty() {
                return None;
            }
            groups.push(std::mem::take(&mut cur));
            cur.push(c);
            if cost(&cur) > scratch {
                return None;
            }
        }
    }
    if !cur.is_empty() {
        groups.push(cur);
    }
    Some(groups)
}

/// `small` replaces `storage`'s arenas and the f32 reaches by small numbers.
fn plan_bytes(
    spot: &MwSpot,
    layout: &Layout,
    groups: &[Vec<u8>],
    (storage, small): (Storage, Option<RiverMode>),
    algo: Algorithm,
    river_slots: usize,
    lock_sigma_bytes: u64,
) -> GpuBytes {
    let entry = reach_entry(small);
    let nh: [usize; NP] = std::array::from_fn(|k| spot.hands[k].len());
    let nh_max = *nh.iter().max().unwrap() as u64;
    let mut reach_slots = layout.root_slots;
    let mut width = layout.root_width.iter().copied().max().unwrap_or(0);
    let mut max_group = [0usize; NP];
    for g in groups {
        let mut s = [0usize; NP];
        for &c in g {
            for k in 0..NP {
                s[k] += layout.card_slots[c as usize][k];
            }
        }
        for k in 0..NP {
            max_group[k] = max_group[k].max(s[k]);
        }
        width = width.max(layout.group_bytes(g, &nh, entry).1);
    }
    for k in 0..NP {
        reach_slots[k] += max_group[k];
    }
    GpuBytes {
        arenas: match small {
            None => arena_bytes(layout, storage, algo),
            Some(river) => small_arena_bytes(spot, layout, river),
        },
        reach: (0..NP)
            .map(|k| (reach_slots[k] * nh[k] * entry) as u64)
            .sum(),
        values: (2 * width as u64 + layout.num_roots as u64) * nh_max * 4,
        tables: table_bytes(spot, layout, river_slots, lock_sigma_bytes),
    }
}

/// How a spot runs within `budget` device bytes: storage, first-layer card
/// groups and memory. Prefers f32 arenas, then as few groups as fit, and
/// small numbers (when `opts` allows them) only after all of those: groups
/// cost next to nothing (on a T4 a round of 3.6M nodes took 3.2 to 3.4 s whole
/// and in up to 18 groups, in f32 and in every smaller format).
fn choose(
    spot: &MwSpot,
    layout: &Layout,
    algo: Algorithm,
    budget: u64,
    opts: &MwGpuOptions,
    river_slots: usize,
    lock_sigma_bytes: u64,
) -> Result<(Storage, Option<RiverMode>, Vec<Vec<u8>>, GpuBytes), String> {
    let nh: [usize; NP] = std::array::from_fn(|k| spot.hands[k].len());
    let nh_max = *nh.iter().max().unwrap() as u64;
    let all = layout.cards_present();
    let max_na = max_actions(spot);
    let storages: Vec<Storage> = match opts.storage {
        Some(Storage::Compressed) if max_na > MAX_ACTIONS_Q => {
            return Err(format!(
                "compressed GPU arenas support at most {MAX_ACTIONS_Q} actions per node"
            ))
        }
        Some(s) => vec![s],
        None if max_na > MAX_ACTIONS_Q => vec![Storage::F32],
        None => vec![Storage::F32, Storage::Compressed],
    };
    let mut kinds: Vec<(Storage, Option<RiverMode>)> =
        storages.into_iter().map(|s| (s, None)).collect();
    match opts.small {
        SmallNumbers::Never => {}
        SmallNumbers::ToFit => {
            if can_be_small(spot, algo) {
                kinds.extend(RiverMode::ALL.map(|river| (Storage::Compressed, Some(river))));
            }
        }
        SmallNumbers::Always(river) => {
            if !can_be_small(spot, algo) {
                return Err("this spot cannot be solved in small numbers".into());
            }
            kinds = vec![(Storage::Compressed, Some(river))];
        }
    }
    let mut smallest: Option<GpuBytes> = None;
    for kind in kinds {
        let entry = reach_entry(kind.1);
        let groups: Vec<Vec<u8>> = match opts.max_cards_per_group {
            Some(k) => all.chunks(k.max(1)).map(|c| c.to_vec()).collect(),
            None => {
                let single: Vec<Vec<u8>> = if all.is_empty() {
                    vec![]
                } else {
                    vec![all.clone()]
                };
                let b = plan_bytes(
                    spot,
                    layout,
                    &single,
                    kind,
                    algo,
                    river_slots,
                    lock_sigma_bytes,
                );
                if b.total() <= budget {
                    single
                } else {
                    let resident = b.arenas
                        + b.tables
                        + layout
                            .root_slots
                            .iter()
                            .zip(&nh)
                            .map(|(&s, &h)| (s * h * entry) as u64)
                            .sum::<u64>()
                        + layout.num_roots as u64 * nh_max * 4;
                    match budget
                        .checked_sub(resident)
                        .and_then(|scratch| group_cards(layout, &nh, scratch, entry))
                    {
                        Some(g) => g,
                        None => {
                            let singles: Vec<Vec<u8>> = all.iter().map(|&c| vec![c]).collect();
                            let b = plan_bytes(
                                spot,
                                layout,
                                &singles,
                                kind,
                                algo,
                                river_slots,
                                lock_sigma_bytes,
                            );
                            if smallest.map_or(true, |x| b.total() < x.total()) {
                                smallest = Some(b);
                            }
                            continue;
                        }
                    }
                }
            }
        };
        let b = plan_bytes(
            spot,
            layout,
            &groups,
            kind,
            algo,
            river_slots,
            lock_sigma_bytes,
        );
        if b.total() <= budget {
            return Ok((kind.0, kind.1, groups, b));
        }
        if smallest.map_or(true, |x| b.total() < x.total()) {
            smallest = Some(b);
        }
    }
    let b = smallest.unwrap_or_default();
    Err(format!(
        "spot needs at least {:.2} GB of GPU memory ({:.2} GB arenas, {:.2} GB reach, {:.2} GB values, {:.2} GB tables); {:.2} GB available",
        b.total() as f64 / 1e9,
        b.arenas as f64 / 1e9,
        b.reach as f64 / 1e9,
        b.values as f64 / 1e9,
        b.tables as f64 / 1e9,
        budget as f64 / 1e9
    ))
}

/// Small numbers hold no PCFR+ predictions, and reaches up to 1.
fn can_be_small(spot: &MwSpot, algo: Algorithm) -> bool {
    algo != Algorithm::PcfrPlus
        && max_actions(spot) <= MAX_ACTIONS_Q
        && spot.weights.iter().flatten().all(|&w| w <= 1.0)
}

fn max_actions(spot: &MwSpot) -> usize {
    spot.tree
        .nodes
        .iter()
        .filter(|n| n.kind == KIND_ACTION)
        .map(|n| n.num_children as usize)
        .max()
        .unwrap_or(0)
}

/// Terminal payoff classes and river boards (independent of grouping).
struct Terminals {
    node_class: Vec<i32>,
    node_river: Vec<i32>,
    coef: Vec<f32>,
    /// ICM order coefficients, 6 per player per class (mw_icm_order).
    ocoef: Vec<f32>,
    river_keys: Vec<usize>,
}

fn terminals(spot: &MwSpot, layout: &Layout) -> Terminals {
    let tree = &spot.tree;
    let nn = tree.nodes.len();
    let mut node_class = vec![-1i32; nn];
    let mut node_river = vec![-1i32; nn];
    let mut classes: HashMap<Vec<u32>, i32> = HashMap::new();
    let mut coef: Vec<f32> = Vec::new();
    let mut ocoef: Vec<f32> = Vec::new();
    let mut river_slots: HashMap<usize, i32> = HashMap::new();
    let mut river_keys: Vec<usize> = Vec::new();
    for (n, node) in tree.nodes.iter().enumerate() {
        if (node.kind != KIND_TERM_FOLD && node.kind != KIND_TERM_SHOWDOWN) || !layout.swept(n) {
            continue;
        }
        let mut c27 = [0f32; 27];
        for p in 0..NP {
            let cf = super::eval::basis_coeffs(&spot.payoff_table(node, p));
            for x in 0..3 {
                for y in 0..3 {
                    c27[p * 9 + x * 3 + y] = cf[x][y] as f32;
                }
            }
        }
        // Opponents' order under ICM: above / below p when p is live,
        // over all hands when p has folded (see multiway::icm).
        let mut o18 = [0f32; 18];
        if let (Some(icm), KIND_TERM_SHOWDOWN) = (&spot.icm, node.kind) {
            for p in 0..NP {
                let o = icm.order(node, p);
                let at = if node.live & (1 << p) == 0 {
                    [4, 5, 99, 99]
                } else {
                    [0, 1, 2, 3]
                };
                for k in 0..4 {
                    if at[k] < 6 {
                        o18[p * 6 + at[k]] = o[k] as f32;
                    }
                }
            }
        }
        let key: Vec<u32> = c27.iter().chain(&o18).map(|v| v.to_bits()).collect();
        let next = classes.len() as i32;
        node_class[n] = *classes.entry(key).or_insert_with(|| {
            coef.extend_from_slice(&c27);
            ocoef.extend_from_slice(&o18);
            next
        });
        if node.kind == KIND_TERM_SHOWDOWN {
            let k = spot.river.key(layout.dealt[n].as_slice());
            let next = river_keys.len() as i32;
            node_river[n] = *river_slots.entry(k).or_insert_with(|| {
                river_keys.push(k);
                next
            });
        }
    }
    if coef.is_empty() {
        coef.push(0.0);
        ocoef.push(0.0);
    }
    Terminals {
        node_class,
        node_river,
        coef,
        ocoef,
        river_keys,
    }
}

/// Host-side layout of the tree for the kernels.
struct Plan {
    sweeps: Vec<Sweep>,
    action: Vec<u32>,
    chance: Vec<u32>,
    edge_par: Vec<u32>,
    edge_chi: Vec<u32>,
    edge_card: Vec<u32>,
    fold: Vec<u32>,
    show: Vec<u32>,
    node_player: Vec<i32>,
    node_na: Vec<i32>,
    node_off: Vec<u64>,
    node_cs: Vec<u32>,
    node_cdiv: Vec<f32>,
    node_class: Vec<i32>,
    node_river: Vec<i32>,
    children: Vec<u32>,
    twins_perm: Option<Vec<u8>>,
    child_count: Option<Vec<u8>>,
    cfv_slot: Vec<u32>,
    cfv_slots: usize,
    avg_cfv_slot: Vec<u32>,
    avg_cfv_slots: usize,
    reach_slot: [Vec<u32>; NP],
    reach_slots: [usize; NP],
    coef: Vec<f32>,
    ocoef: Vec<f32>,
    srt_off: [Vec<u32>; NP],
    srt_str: [Vec<u32>; NP],
    srt_idx: [Vec<u32>; NP],
    cpos_off: [Vec<u32>; NP],
    cpos: [Vec<u32>; NP],
    rank_pair: Vec<u32>,
    max_sorted: [usize; NP],
}

impl Plan {
    fn build(
        spot: &MwSpot,
        layout: &Layout,
        term: Terminals,
        groups: &[Vec<u8>],
    ) -> Result<Plan, String> {
        let tree = &spot.tree;
        let nn = tree.nodes.len();
        let gpu_nn = layout.order.len();
        // The card's number of each swept node: the tree's own when all are.
        let whole = gpu_nn == nn;
        let mut dense_of = vec![u32::MAX; if whole { 0 } else { nn }];
        if !whole {
            for (d, &orig_n) in layout.nodes.iter().enumerate() {
                dense_of[orig_n as usize] = d as u32;
            }
        }
        let on_card = |n: u32| if whole { n } else { dense_of[n as usize] };
        let mut group_of = [usize::MAX; 52];
        for (g, cards) in groups.iter().enumerate() {
            for &c in cards {
                group_of[c as usize] = g;
            }
        }
        // Sweep of each node: 0 = root part, 1 + group.
        let sweep_of = |n: usize| -> usize {
            match layout.seg[n] {
                0 => 0,
                s => 1 + group_of[s as usize - 1],
            }
        };
        let num_sweeps = 1 + groups.len();
        let mut num_levels = vec![0usize; num_sweeps];
        for &n in &layout.order {
            let s = sweep_of(n as usize);
            num_levels[s] = num_levels[s].max(layout.level[n as usize] as usize + 1);
        }

        // cfv slots: index within (sweep, level); halves alternate by level
        // parity; group roots get resident slots after both halves.
        let mut width: Vec<Vec<u32>> = num_levels.iter().map(|&l| vec![0u32; l]).collect();
        let mut cfv_slot = vec![0u32; gpu_nn];
        let mut root_idx = vec![u32::MAX; gpu_nn];
        let mut roots = 0u32;
        for &orig_n in &layout.order {
            let (n, d) = (orig_n as usize, on_card(orig_n) as usize);
            let s = sweep_of(n);
            let l = layout.level[n] as usize;
            if s > 0 && l == 0 {
                root_idx[d] = roots;
                roots += 1;
            } else {
                cfv_slot[d] = width[s][l];
                width[s][l] += 1;
            }
        }
        let w = width
            .iter()
            .flat_map(|v| v.iter().copied())
            .max()
            .unwrap_or(0);
        for (d, &orig_n) in layout.nodes.iter().enumerate() {
            if root_idx[d] != u32::MAX {
                cfv_slot[d] = 2 * w + root_idx[d];
            } else if layout.level[orig_n as usize] % 2 == 1 {
                cfv_slot[d] += w;
            }
        }

        // avg_cfv slots (internal nodes only: terminals are read from `cfv`).
        let mut avg_width: Vec<Vec<u32>> = num_levels.iter().map(|&l| vec![0u32; l]).collect();
        let mut avg_cfv_slot = vec![0u32; gpu_nn];
        let mut avg_root_idx = vec![u32::MAX; gpu_nn];
        let mut avg_roots = 0u32;
        for &orig_n in &layout.order {
            let (n, d) = (orig_n as usize, on_card(orig_n) as usize);
            if term.node_class[n] >= 0 {
                continue;
            }
            let s = sweep_of(n);
            let l = layout.level[n] as usize;
            if s > 0 && l == 0 {
                avg_root_idx[d] = avg_roots;
                avg_roots += 1;
            } else {
                avg_cfv_slot[d] = avg_width[s][l];
                avg_width[s][l] += 1;
            }
        }
        let avg_w = avg_width
            .iter()
            .flat_map(|v| v.iter().copied())
            .max()
            .unwrap_or(0);
        for (d, &orig_n) in layout.nodes.iter().enumerate() {
            if term.node_class[orig_n as usize] >= 0 {
                continue;
            }
            if avg_root_idx[d] != u32::MAX {
                avg_cfv_slot[d] = 2 * avg_w + avg_root_idx[d];
            } else if layout.level[orig_n as usize] % 2 == 1 {
                avg_cfv_slot[d] += avg_w;
            }
        }

        // Reach slots (BFS order: parents first). The root part counts from
        // 0 with the owner trick; every group counts from the root part's
        // total, sharing one scratch region.
        let mut reach_slot: [Vec<u32>; NP] = std::array::from_fn(|_| vec![0u32; gpu_nn]);
        let mut next_slot: Vec<[usize; NP]> = vec![layout.root_slots; num_sweeps];
        next_slot[0] = [1; NP];
        let mut kids: Vec<(usize, bool)> = Vec::new();
        for &orig_n in &layout.order {
            let (n, d) = (orig_n as usize, on_card(orig_n) as usize);
            let node = &tree.nodes[n];
            kids.clear();
            match node.kind {
                KIND_ACTION => kids.extend(
                    (0..node.num_children as usize).map(|a| (tree.child(node, a) as usize, false)),
                ),
                KIND_CHANCE => kids.extend(
                    (0..52usize)
                        .map(|c| tree.children[node.children_start as usize + c])
                        .filter(|&ch| ch != SENTINEL && layout.swept(ch as usize))
                        .map(|ch| (ch as usize, true)),
                ),
                _ => {}
            }
            for &(c, chance) in &kids {
                let cd = on_card(c as u32) as usize;
                let s = sweep_of(c);
                for k in 0..NP {
                    if chance || (node.kind == KIND_ACTION && node.player as usize == k) {
                        reach_slot[k][cd] = next_slot[s][k] as u32;
                        next_slot[s][k] += 1;
                    } else {
                        reach_slot[k][cd] = reach_slot[k][d];
                    }
                }
            }
        }
        let reach_slots: [usize; NP] =
            std::array::from_fn(|k| next_slot.iter().map(|x| x[k]).max().unwrap());

        // Work lists, sweep by sweep, level by level (dense GPU node IDs).
        let mut by: Vec<Vec<[Vec<u32>; 4]>> = num_levels
            .iter()
            .map(|&l| (0..l).map(|_| Default::default()).collect())
            .collect();
        let mut edges: Vec<Vec<Vec<(u32, u32, u32)>>> =
            num_levels.iter().map(|&l| vec![Vec::new(); l]).collect();
        let mut entry: Vec<Vec<(u32, u32, u32)>> = vec![Vec::new(); num_sweeps];
        for &orig_n in &layout.order {
            let (nu, du) = (orig_n as usize, on_card(orig_n));
            let node = &tree.nodes[nu];
            let s = sweep_of(nu);
            let l = layout.level[nu] as usize;
            let k = match node.kind {
                KIND_ACTION => 0,
                KIND_CHANCE => 1,
                KIND_TERM_FOLD => 2,
                KIND_TERM_SHOWDOWN => 3,
                _ => return Err("unknown node kind".into()),
            };
            by[s][l][k].push(du);
            if node.kind == KIND_CHANCE {
                for c in 0..52u32 {
                    let ch = tree.children[node.children_start as usize + c as usize];
                    if ch == SENTINEL || !layout.swept(ch as usize) {
                        continue;
                    }
                    let cs = sweep_of(ch as usize);
                    let cd = on_card(ch);
                    if cs == s {
                        edges[s][l].push((du, cd, c));
                    } else {
                        entry[cs].push((du, cd, c));
                    }
                }
            }
        }
        let mut lists: [Vec<u32>; 4] = Default::default();
        let (mut edge_par, mut edge_chi, mut edge_card) = (Vec::new(), Vec::new(), Vec::new());
        let mut push_edges = |list: &[(u32, u32, u32)]| {
            let span = Span {
                start: edge_par.len() as i32,
                count: list.len() as i32,
            };
            for &(a, b, c) in list {
                edge_par.push(a);
                edge_chi.push(b);
                edge_card.push(c);
            }
            span
        };
        let mut sweeps = Vec::with_capacity(num_sweeps);
        for s in 0..num_sweeps {
            let mut sw = Sweep {
                entry: push_edges(&entry[s]),
                levels: Vec::new(),
            };
            for l in 0..num_levels[s] {
                by[s][l][3].sort_unstable_by_key(|&du| {
                    term.node_river[layout.nodes[du as usize] as usize]
                });
                let mut spans = [Span::default(); 4];
                for (k, out) in lists.iter_mut().enumerate() {
                    spans[k] = Span {
                        start: out.len() as i32,
                        count: by[s][l][k].len() as i32,
                    };
                    out.extend_from_slice(&by[s][l][k]);
                }
                sw.levels.push(LevelSpans {
                    action: spans[0],
                    chance: spans[1],
                    fold: spans[2],
                    show: spans[3],
                    edge: push_edges(&edges[s][l]),
                });
            }
            sweeps.push(sw);
        }
        let [action, chance, fold, show] = lists;

        let mut node_player = vec![-1i32; gpu_nn];
        let mut node_na = vec![0i32; gpu_nn];
        let mut node_off = vec![0u64; gpu_nn];
        let mut node_cs = vec![0u32; gpu_nn];
        let mut node_cdiv = vec![0f32; gpu_nn];
        let mut node_class = vec![-1i32; gpu_nn];
        let mut node_river = vec![-1i32; gpu_nn];
        let mut at = 0;
        for (d, &orig_n) in layout.nodes.iter().enumerate() {
            let n = orig_n as usize;
            let node = &tree.nodes[n];
            node_class[d] = term.node_class[n];
            node_river[d] = term.node_river[n];
            match node.kind {
                KIND_ACTION => {
                    node_player[d] = node.player as i32;
                    node_na[d] = node.num_children as i32;
                    node_off[d] = layout.data_offset[n];
                }
                KIND_CHANCE => node_cdiv[d] = 1.0 / (44 - node.street as i32) as f32,
                _ => {}
            }
            node_cs[d] = if whole { node.children_start } else { at };
            at += children_of(node) as u32;
        }
        let mut children = layout.of_swept(tree, layout.children(spot));
        if !whole {
            for c in children.iter_mut().filter(|c| **c != SENTINEL) {
                *c = on_card(*c);
            }
        }
        let twins_perm = (layout.twins.as_ref()).map(|t| layout.of_swept(tree, &t.perm));
        let child_count = (layout.folded.as_ref()).map(|f| layout.of_swept(tree, &f.count));

        // River boards.
        let mut srt_off: [Vec<u32>; NP] = Default::default();
        let mut srt_str: [Vec<u32>; NP] = Default::default();
        let mut srt_idx: [Vec<u32>; NP] = Default::default();
        let mut cpos_off: [Vec<u32>; NP] = Default::default();
        let mut cpos: [Vec<u32>; NP] = Default::default();
        let mut rank_pair = Vec::with_capacity(term.river_keys.len() * 2704);
        let mut max_sorted = [0usize; NP];
        for &key in &term.river_keys {
            let ev = spot.river.entries[key]
                .as_deref()
                .ok_or("river eval missing")?;
            // The showdowns only compare strengths. `ShowLayout::Table` holds
            // them in 16 bits (ends.cu), so give it their classes.
            let classes = ev.class_pair();
            rank_pair.extend_from_slice(&classes);
            for k in 0..NP {
                srt_off[k].push(srt_str[k].len() as u32);
                let list = &ev.sorted[k];
                max_sorted[k] = max_sorted[k].max(list.len());
                let mut by_card: Vec<Vec<u32>> = vec![Vec::new(); 52];
                for (pos, &(_, i)) in list.iter().enumerate() {
                    srt_str[k].push(ev.places[k][pos].class.into());
                    srt_idx[k].push(i as u32);
                    let h = &spot.hands[k][i as usize];
                    by_card[h.c1 as usize].push(pos as u32);
                    by_card[h.c2 as usize].push(pos as u32);
                }
                for v in by_card {
                    cpos_off[k].push(cpos[k].len() as u32);
                    cpos[k].extend(v);
                }
                cpos_off[k].push(cpos[k].len() as u32);
            }
        }
        for k in 0..NP {
            srt_off[k].push(srt_str[k].len() as u32);
        }

        Ok(Plan {
            sweeps,
            action,
            chance,
            edge_par,
            edge_chi,
            edge_card,
            fold,
            show,
            node_player,
            node_na,
            node_off,
            node_cs,
            node_cdiv,
            node_class,
            node_river,
            children,
            twins_perm,
            child_count,
            cfv_slot,
            cfv_slots: 2 * w as usize + roots as usize,
            avg_cfv_slot,
            avg_cfv_slots: 2 * avg_w as usize + avg_roots as usize,
            reach_slot,
            reach_slots,
            coef: term.coef,
            ocoef: term.ocoef,
            srt_off,
            srt_str,
            srt_idx,
            cpos_off,
            cpos,
            rank_pair,
            max_sorted,
        })
    }
}

/// Device memory a spot needs: (fully resident with f32 arenas, smallest
/// workable plan). The second decides whether the GPU can take it at all.
pub fn estimate_device_bytes(spot: &MwSpot, algo: Algorithm) -> (u64, u64) {
    let (full, min, _) = estimate(spot, algo, false);
    (full, min)
}

/// `estimate_device_bytes`, then the least memory a solve needs when it may
/// use small numbers ([`SmallNumbers::ToFit`]).
pub fn estimate_with_small(spot: &MwSpot, algo: Algorithm) -> (u64, u64, u64) {
    estimate_with(spot, algo, true, true, 0)
}

/// Like `estimate_with_small`, using `s`'s live isomorphism mode, storage
/// compatibility (`SmallNumbers::ToFit` is disabled when `s.storage == F32`),
/// and active lock buffer bytes.
pub fn estimate_solver_with_small(s: &MwSolver) -> (u64, u64, u64) {
    let lock_bytes: u64 = s.locks.values().map(|v| v.len() as u64 * 4).sum();
    let with_small = s.storage != Storage::F32;
    estimate_with(&s.spot, s.algo, with_small, s.use_isomorphism, lock_bytes)
}

fn estimate(spot: &MwSpot, algo: Algorithm, with_small: bool) -> (u64, u64, u64) {
    estimate_with(spot, algo, with_small, true, 0)
}

fn estimate_with(
    spot: &MwSpot,
    algo: Algorithm,
    with_small: bool,
    use_iso: bool,
    lock_sigma_bytes: u64,
) -> (u64, u64, u64) {
    let Ok(layout) = Layout::build(spot, use_iso, None) else {
        return (0, 0, 0);
    };
    let rivers = terminals(spot, &layout).river_keys.len();
    let all = layout.cards_present();
    let single: Vec<Vec<u8>> = if all.is_empty() {
        vec![]
    } else {
        vec![all.clone()]
    };
    let full = plan_bytes(
        spot,
        &layout,
        &single,
        (Storage::F32, None),
        algo,
        rivers,
        lock_sigma_bytes,
    )
    .total()
        + HEADROOM;
    let singles: Vec<Vec<u8>> = all.iter().map(|&c| vec![c]).collect();
    let max_na = max_actions(spot);
    let storage = if max_na > MAX_ACTIONS_Q {
        Storage::F32
    } else {
        Storage::Compressed
    };
    let min = plan_bytes(
        spot,
        &layout,
        &singles,
        (storage, None),
        algo,
        rivers,
        lock_sigma_bytes,
    )
    .total()
        + HEADROOM;
    let min = min.min(full);
    let small = if with_small && can_be_small(spot, algo) {
        let kind = (Storage::Compressed, Some(RiverMode::CompactU8Sqrt));
        plan_bytes(
            spot,
            &layout,
            &singles,
            kind,
            algo,
            rivers,
            lock_sigma_bytes,
        )
        .total()
            + HEADROOM
    } else {
        min
    };
    (full, min, small.min(min))
}

fn budget_override() -> Option<u64> {
    let gb = std::env::var("SOLVER_GPU_MEM_GB").ok()?;
    Some((gb.parse::<f64>().ok()? * 1e9) as u64)
}

/// Device bytes a solve may plan for. `SOLVER_GPU_MEM_GB` overrides it.
/// On Windows (WDDM) allocations past physical VRAM succeed but page to
/// system RAM, where a solve runs ten times slower. `free` leaves out what
/// other programs hold now (`device::memory`), but they may want more while a
/// long solve runs, so the budget also keeps 12% of the card free there.
fn device_budget(free: u64, total: u64) -> u64 {
    if let Some(bytes) = budget_override() {
        return bytes;
    }
    let cap = if cfg!(windows) {
        total - total / 8
    } else {
        total
    };
    free.min(cap).saturating_sub(HEADROOM)
}

/// Overrides for tests and tuning.
#[derive(Clone, Debug, Default)]
pub struct MwGpuOptions {
    /// Arena storage on the device (default: f32 when it fits).
    pub storage: Option<Storage>,
    /// Device bytes to plan for (default: free memory minus headroom).
    pub budget_bytes: Option<u64>,
    /// Sweep the subtrees below the first chance layer in groups of at most
    /// this many cards (default: as few groups as fit).
    pub max_cards_per_group: Option<usize>,
    /// Sweep every branch, equivalent suits included.
    pub no_isomorphism: bool,
    /// Small numbers, for spots that do not fit otherwise.
    pub small: SmallNumbers,
    /// Solve one card of each group of similar turn and river cards: a smaller
    /// game, only good to start the real one from (`first_pass.rs`).
    pub clusters: Option<Clusters>,
}

/// Every player's root value per hand: best responding, playing its average.
type RootValues = ([Vec<f32>; NP], [Vec<f32>; NP]);

enum DevArenas {
    F32 {
        reg: [CudaSlice<f32>; NP],
        str: [CudaSlice<f32>; NP],
        prd: Option<[CudaSlice<f32>; NP]>,
    },
    Q {
        reg: [CudaSlice<i16>; NP],
        str: [CudaSlice<u16>; NP],
        prd: Option<[CudaSlice<i16>; NP]>,
        rsc: [CudaSlice<f32>; NP],
        ssc: [CudaSlice<f32>; NP],
        psc: Option<[CudaSlice<f32>; NP]>,
    },
}

/// What a solve in small numbers has besides the normal buffers. Its reaches
/// are packed in `Bufs::reach`, two to an f32.
struct Small {
    river: RiverMode,
    /// The river's regrets and strategy sums (none when `river` keeps them in
    /// 16 bits with the rest), in bytes.
    arenas: Option<[[CudaSlice<u8>; NP]; 2]>,
    split: SplitRiver,
}

impl Small {
    /// The kernels' arguments for the river arenas of `players`.
    fn args(&self, stream: &CudaStream, players: &[usize]) -> Vec<u64> {
        let mut v = vec![self.river.kernel_code() as u64];
        for which in 0..2 {
            let arena = |&p: &usize| {
                self.arenas
                    .as_ref()
                    .map_or(0, |a| ptr(&a[which][p], stream))
            };
            v.extend(players.iter().map(arena));
        }
        v
    }

    /// The river's part of a download.
    fn download_river(
        &self,
        stream: &Arc<CudaStream>,
        s: &mut MwSolver,
        include_strat: bool,
    ) -> Result<(), String> {
        let Some(arenas) = &self.arenas else {
            return Ok(());
        };
        for p in 0..NP {
            let runs = &self.split.parts[1][p].runs;
            let host = small::numbers_of(&mut s.regrets[p]);
            unpack_river(stream, self.river, &arenas[0][p], 0, runs, host)?;
            if include_strat {
                let host = small::numbers_of(&mut s.strat[p]);
                unpack_river(stream, self.river, &arenas[1][p], 1, runs, host)?;
            }
        }
        Ok(())
    }
}

struct Bufs {
    action: CudaSlice<u32>,
    chance: CudaSlice<u32>,
    edge_par: CudaSlice<u32>,
    edge_chi: CudaSlice<u32>,
    edge_card: CudaSlice<u32>,
    fold: CudaSlice<u32>,
    show: CudaSlice<u32>,
    node_player: CudaSlice<i32>,
    node_na: CudaSlice<i32>,
    node_off: CudaSlice<u64>,
    node_cs: CudaSlice<u32>,
    node_cdiv: CudaSlice<f32>,
    node_class: CudaSlice<i32>,
    node_river: CudaSlice<i32>,
    children: CudaSlice<u32>,
    child_count: Option<CudaSlice<u8>>,
    cfv_slot: CudaSlice<u32>,
    cfv: CudaSlice<f32>,
    reach_slot: [CudaSlice<u32>; NP],
    reach: [CudaSlice<f32>; NP],
    weights: [CudaSlice<f32>; NP],
    c1: [CudaSlice<u32>; NP],
    c2: [CudaSlice<u32>; NP],
    mask: [CudaSlice<u64>; NP],
    same: [CudaSlice<u32>; NP],
    coef: CudaSlice<f32>,
    ocoef: CudaSlice<f32>,
    srt_off: [CudaSlice<u32>; NP],
    srt_str: [CudaSlice<u32>; NP],
    srt_idx: [CudaSlice<u32>; NP],
    cpos_off: [CudaSlice<u32>; NP],
    cpos: [CudaSlice<u32>; NP],
    rank_pair: CudaSlice<u32>,
    lock_off: CudaSlice<i64>,
    lock_sigma: CudaSlice<f32>,
    /// {pos, neg, strat, iteration bits}
    disc: CudaSlice<f32>,
    arenas: DevArenas,
}

/// Raw device pointer of a buffer. Event tracking is disabled (everything
/// runs on one stream), so the guard carries no synchronization.
fn ptr<T>(s: &CudaSlice<T>, stream: &CudaStream) -> u64 {
    s.device_ptr(stream).0
}

/// Uploads `v`, or `len` zeros when it is empty (kernels never read the
/// arena of a player without decisions, but allocations must be non-empty).
fn upload<T: DeviceRepr + ValidAsZeroBits>(
    stream: &Arc<CudaStream>,
    v: &[T],
    len: usize,
) -> Result<CudaSlice<T>, String> {
    if v.is_empty() {
        stream.alloc_zeros::<T>(len.max(1)).map_err(e)
    } else {
        stream.clone_htod(v).map_err(e)
    }
}

/// Suit isomorphism on the device.
struct DevTwins {
    f_up_chance: CudaFunction,
    f_up_chance_both: CudaFunction,
    /// Suit permutation per chance child (parallel to the children table).
    perm: CudaSlice<u8>,
    /// Each player's hands under every permutation, one after the other.
    hand_perm: [CudaSlice<u32>; NP],
}

/// Captured CUDA graphs for fused best-response + average-strategy evaluation.
struct EvalGraphs {
    down: CudaGraph,
    parts: Vec<CudaGraph>,
}

/// Backing storage for `cfv_avg` during fused Both-mode exploitability.
enum AvgCfv {
    /// Dedicated buffer (when it fits inside `HEADROOM / 2`).
    Own(CudaSlice<u32>, CudaSlice<f32>),
    /// Zero-VRAM aliasing: reuses `bufs.reach[p]` during player p's eval sweep
    /// and restores player p's reaches before p + 1.
    AliasReach(CudaSlice<u32>),
}

/// The processor's part of a [`MwGpuSolver`] of a spot, worked out ahead.
pub struct MwGpuReady {
    layout: Layout,
    term: Terminals,
    use_iso: bool,
    /// The solver has regrets by now but no sums.
    no_sums: bool,
}

impl MwGpuReady {
    /// For a solver of `spot` that solves every card.
    pub fn of(spot: &MwSpot, use_iso: bool) -> Result<MwGpuReady, String> {
        Self::build(spot, use_iso, None)
    }

    fn build(
        spot: &MwSpot,
        use_iso: bool,
        clusters: Option<Clusters>,
    ) -> Result<MwGpuReady, String> {
        let layout = Layout::build(spot, use_iso, clusters)?;
        Ok(MwGpuReady {
            term: terminals(spot, &layout),
            layout,
            use_iso,
            no_sums: false,
        })
    }

    pub(crate) fn without_sums(mut self) -> MwGpuReady {
        self.no_sums = true;
        self
    }
}

/// What a device solver starts from. Arenas that hold nothing yet are not
/// read: the device's are zeroed instead.
#[derive(Clone, Copy)]
struct Start<'a> {
    solver: Option<&'a MwSolver>,
    no_sums: bool,
}

impl<'a> Start<'a> {
    fn regrets(&self, p: usize) -> Option<&'a Store> {
        self.solver.map(|s| &s.regrets[p])
    }

    fn sums(&self, p: usize) -> Option<&'a Store> {
        let solver = self.solver.filter(|_| !self.no_sums);
        solver.map(|s| &s.strat[p])
    }

    fn preds(&self, p: usize) -> Option<&'a Store> {
        self.solver?.preds.as_ref().map(|preds| &preds[p])
    }
}

/// How the showdowns use the shared memory of a block.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ShowLayout {
    /// `mw_quick_show` (ends.cu): its look-up tables lie in the block's shared
    /// memory, up to 84 KB of it on the widest ranges.
    Table,
    /// `mw_up_show`, which reads what it can from the card's memory. Same
    /// numbers, slower, at most 54 KB: for ranges the card has no room for in
    /// `Table` (AMD's cards and NVIDIA's 20-series give a block 64 KB).
    Lean,
}

impl ShowLayout {
    /// The kernel for this card and these ranges, ready to be launched.
    fn load(
        module: &Arc<CudaModule>,
        max_sorted: &[usize; NP],
        lean: bool,
    ) -> Result<(CudaFunction, ShowLayout), String> {
        if !lean {
            if let Ok(f) = ShowLayout::Table.kernel(module, max_sorted) {
                return Ok((f, ShowLayout::Table));
            }
        }
        let f = ShowLayout::Lean.kernel(module, max_sorted)?;
        Ok((f, ShowLayout::Lean))
    }

    /// An error if the card gives a block less shared memory than it needs.
    fn kernel(
        self,
        module: &Arc<CudaModule>,
        max_sorted: &[usize; NP],
    ) -> Result<CudaFunction, String> {
        let f = module
            .load_function(match self {
                ShowLayout::Lean => "mw_up_show",
                ShowLayout::Table => "mw_quick_show",
            })
            .map_err(e)?;
        // Always opt in: the kernel's static shared memory counts toward the
        // 48 KB default too.
        let need = (0..NP).map(|p| self.shared_bytes(max_sorted, p)).max();
        let need = need.unwrap_or(0);
        f.set_attribute(
            sys::CUfunction_attribute::CU_FUNC_ATTRIBUTE_MAX_DYNAMIC_SHARED_SIZE_BYTES,
            need as i32,
        )
        .map_err(|err| format!("showdown kernel needs {need} bytes of shared memory: {err:?}"))?;
        Ok(f)
    }

    /// Dynamic shared memory of a block for traverser p.
    fn shared_bytes(self, max_sorted: &[usize; NP], p: usize) -> usize {
        let (q, r) = others(p);
        let (mq, mr) = (max_sorted[q], max_sorted[r]);
        match self {
            ShowLayout::Lean => (2 * 2704 + 4 * mq + 3 * mr) * 4,
            ShowLayout::Table => {
                let words = (mq / 32 + 1) + (mr / 32 + 1);
                let fixed = 1378 * 10 + (9 + 24 + 4 * 52 + 2) * 4;
                fixed + 52 * words * 8 + (4 * mq + 3 * mr + 2 * 52) * 4 + (mq + mr) * 2
            }
        }
    }
}

/// The kernel for pots that a fold decided, and the bytes of shared memory a
/// block needs: the quick one of ends.cu, or the one it is checked against.
fn fold_kernel(module: &Arc<CudaModule>, quick: bool) -> Result<(CudaFunction, usize), String> {
    let (name, shared) = match quick {
        true => ("mw_quick_fold", ((1378 + 52) * 2 + 3 * BLOCK as usize) * 4),
        false => ("mw_up_fold", 2 * 2704 * 4),
    };
    Ok((module.load_function(name).map_err(e)?, shared))
}

pub struct MwGpuSolver {
    pub spot: Arc<MwSpot>,
    pub iteration: u32,
    /// As `MwSolver::regrets_ahead`.
    regrets_ahead: u32,
    pub algo: Algorithm,
    pub storage: Storage,
    _ctx: Arc<CudaContext>,
    stream: Arc<CudaStream>,
    _module: Arc<CudaModule>,
    f_copy_root: CudaFunction,
    f_down_action: CudaFunction,
    f_down_action_q: CudaFunction,
    f_down_chance: CudaFunction,
    f_up_fold: CudaFunction,
    fold_shared: usize,
    f_up_show: CudaFunction,
    /// ICM spots only: corrections for the opponents' order.
    f_icm_order: Option<CudaFunction>,
    f_up_chance: CudaFunction,
    f_up_chance_both: CudaFunction,
    f_up_action: CudaFunction,
    f_up_action_both: CudaFunction,
    f_up_action_q: CudaFunction,
    f_up_action_q_both: CudaFunction,
    f_scale: CudaFunction,
    sweeps: Vec<Sweep>,
    nh: [i32; NP],
    nh_max: i32,
    /// Slots of the average's values, player p's of `nh[p]` floats each.
    avg_cfv_slots: usize,
    avg_cfv_slot_host: Vec<u32>,
    root_is_terminal: bool,
    max_sorted: [usize; NP],
    show_threads: Option<u32>,
    show_layout: ShowLayout,
    bufs: Bufs,
    /// Lazily initialized backing for fused Both-mode exploitability.
    cfv_avg: Option<AvgCfv>,
    cfv_avg_tried: bool,
    /// Node locks and metadata active on the device (mirrored back in `to_cpu`).
    locks: HashMap<u32, Vec<f32>>,
    lock_labels: HashMap<u32, String>,
    locks_moved: bool,
    use_iso: bool,
    /// None when every branch of the tree is swept.
    twins: Option<DevTwins>,
    /// Where each player's arena lies in the full tree's.
    runs: [Vec<Run>; NP],
    /// The tree's number of each node of the card (`Layout::nodes`).
    nodes: Vec<u32>,
    /// Solve in small numbers (None for every spot that fits without).
    small: Option<Small>,
    bytes: GpuBytes,
    /// Reach buffers hold current-strategy reaches for every player.
    reach_current: bool,
    graphs: Option<Vec<CudaGraph>>,
    eval_graphs: Option<EvalGraphs>,
    eval_warmed: bool,
    /// Per-kernel wall time and launch count while profiling (no graphs).
    prof: Option<std::cell::RefCell<HashMap<&'static str, (f64, u64)>>>,
    /// What a solve with `clusters` leaves out.
    folded: Option<Folded>,
    /// Whole iterations run on this device solver: the first loads the kernels.
    ran: u32,
    /// Seconds the last round of `iterate_until` took (none yet: endless).
    round_secs: f64,
}

/// From this many seconds a round on, a solve that may be stopped waits for
/// the card between the parts of a round and asks whether to go on. A shorter
/// round is just played to its end.
const LONG_ROUND_SECS: f64 = 0.5;

impl MwGpuSolver {
    /// Fresh solver (zero regrets) for `spot`.
    pub fn new(spot: Arc<MwSpot>, algo: Algorithm) -> Result<MwGpuSolver, String> {
        Self::build(spot, algo, None, &MwGpuOptions::default(), None)
    }

    pub fn with_options(
        spot: Arc<MwSpot>,
        algo: Algorithm,
        opts: &MwGpuOptions,
    ) -> Result<MwGpuSolver, String> {
        Self::build(spot, algo, None, opts, None)
    }

    /// Continue from a CPU solver's state (any storage; node locks supported).
    pub fn from_solver(s: &MwSolver) -> Result<MwGpuSolver, String> {
        Self::from_solver_with(s, &MwGpuOptions::default())
    }

    pub fn from_solver_with(s: &MwSolver, opts: &MwGpuOptions) -> Result<MwGpuSolver, String> {
        Self::from_solver_ready(s, opts, None)
    }

    /// The same with the processor's part already done ([`MwGpuReady::of`] of
    /// the same spot).
    pub fn from_solver_ready(
        s: &MwSolver,
        opts: &MwGpuOptions,
        ready: Option<MwGpuReady>,
    ) -> Result<MwGpuSolver, String> {
        if opts.clusters.is_some() && !s.locks.is_empty() {
            return Err("clustered GPU solves do not support node locks".into());
        }
        let mut g = Self::build(s.spot.clone(), s.algo, Some(s), opts, ready)?;
        g.iteration = s.iteration;
        g.regrets_ahead = s.regrets_ahead;
        Ok(g)
    }

    fn build(
        spot: Arc<MwSpot>,
        algo: Algorithm,
        init: Option<&MwSolver>,
        opts: &MwGpuOptions,
        ready: Option<MwGpuReady>,
    ) -> Result<MwGpuSolver, String> {
        if opts.no_isomorphism
            && init.is_some_and(|s| s.use_isomorphism && !s.locks.is_empty())
            && spot.suit_perms.len() > 1
        {
            return Err(
                "cannot disable suit isomorphism on GPU while canonical node locks are active"
                    .into(),
            );
        }
        // an AMD card shows first that it computes what the CPU does
        #[cfg(feature = "rocm")]
        crate::hip::check::passed(crate::hip::check::Kernels::Three)?;
        let use_iso = !opts.no_isomorphism && init.is_none_or(|s| s.use_isomorphism);
        let ready = ready.filter(|r| r.use_iso == use_iso && opts.clusters.is_none());
        let MwGpuReady {
            layout,
            term,
            no_sums,
            ..
        } = match ready {
            Some(ready) => ready,
            None => MwGpuReady::build(&spot, use_iso, opts.clusters)?,
        };
        let gpu_nn = layout.nodes.len();
        let mut lock_off_host = vec![-1i64; gpu_nn];
        let mut lock_sigma_host: Vec<f32> = Vec::new();
        let (locks, lock_labels, locks_moved) = if let Some(s) = init {
            let mut keys: Vec<u32> = s.locks.keys().copied().collect();
            keys.sort_unstable();
            for orig_n in keys {
                let sigma = &s.locks[&orig_n];
                let node = spot.tree.nodes.get(orig_n as usize).ok_or_else(|| {
                    format!(
                        "lock at node {orig_n}: index out of range (tree has {} nodes)",
                        spot.tree.nodes.len()
                    )
                })?;
                if node.kind != KIND_ACTION {
                    return Err(format!("lock at node {orig_n}: not an action node"));
                }
                let expected = node.num_children as usize * spot.hands[node.player as usize].len();
                if sigma.len() != expected {
                    return Err(format!(
                        "lock at node {orig_n}: sigma has {} entries, expected {expected}",
                        sigma.len()
                    ));
                }
                let d = layout.nodes.binary_search(&orig_n).map_err(|_| {
                    format!(
                        "lock at node {orig_n} is on a mirrored branch not swept with suit isomorphism"
                    )
                })?;
                lock_off_host[d] = lock_sigma_host.len() as i64;
                lock_sigma_host.extend_from_slice(sigma);
            }
            (s.locks.clone(), s.lock_labels.clone(), s.locks_moved())
        } else {
            (HashMap::new(), HashMap::new(), false)
        };
        let lock_sigma_bytes = (lock_sigma_host.len() * 4) as u64;
        let start = Start {
            solver: init.filter(|s| s.iteration > 0),
            no_sums,
        };
        #[cfg(debug_assertions)]
        if start.solver.is_none() {
            if let Some(s) = init {
                // Verify every action node swept under `s`'s own isomorphism
                // mode holds blank arenas (mirrored twins can still hold stale
                // copies from an earlier `ensure_symmetric` before an unlock
                // when `use_iso` is flipped off at iteration 0).
                let canon_nodes: Option<Vec<u32>> = if s.use_isomorphism && !use_iso {
                    Layout::build(&spot, true, None).ok().map(|l| l.nodes)
                } else {
                    None
                };
                let check_nodes: &[u32] = canon_nodes.as_deref().unwrap_or(&layout.nodes);
                let mut buf = Vec::new();
                for &orig_n in check_nodes {
                    let node = &spot.tree.nodes[orig_n as usize];
                    if node.kind != KIND_ACTION {
                        continue;
                    }
                    let p = node.player as usize;
                    let k = node.num_children as usize * spot.hands[p].len();
                    buf.resize(k, 0f32);
                    for store in [&s.regrets[p], &s.strat[p]] {
                        unsafe { store.read_f32(orig_n, node.data_offset, k, &mut buf) };
                        debug_assert!(
                            buf.iter().all(|v| v.to_bits() == 0),
                            "a solver at iteration 0 holds non-zero swept arena data at node {orig_n}"
                        );
                    }
                }
            }
        }
        crate::gpu::ensure_cuda()?;
        let ctx = CudaContext::new(0).map_err(e)?;
        let stream = ctx.new_stream().map_err(e)?;
        // One stream: cross-stream event tracking is unnecessary and its
        // events would break graph capture.
        unsafe { ctx.disable_event_tracking() };
        let budget = match opts.budget_bytes {
            Some(b) => b,
            None => {
                let (free, total) = crate::device::memory(&ctx)
                    .ok_or("the graphics card's memory could not be read")?;
                device_budget(free, total)
            }
        };
        let mut opts = opts.clone();
        if opts.small == SmallNumbers::ToFit && init.is_some_and(|s| s.storage == Storage::F32) {
            opts.small = SmallNumbers::Never; // they start from 16-bit ones
        }
        let rivers = term.river_keys.len();
        let within = |bytes| choose(&spot, &layout, algo, bytes, &opts, rivers, lock_sigma_bytes);
        let asked_for = opts.budget_bytes.or_else(budget_override).is_some();
        let left = crate::gpu::left_by_others(budget).filter(|_| !asked_for);
        let modest = left.and_then(|left| within(left).ok());
        // (beside other programs in small numbers only if the card gets those right)
        #[cfg(feature = "rocm")]
        let modest = modest.filter(|(_, small, ..)| {
            use crate::hip::check::{passed, Kernels};
            small.is_none() || passed(Kernels::ThreeSmall).is_ok()
        });
        let (storage, small, groups, bytes) = modest.map_or_else(|| within(budget), Ok)?;
        #[cfg(feature = "rocm")]
        if small.is_some() {
            crate::hip::check::passed(crate::hip::check::Kernels::ThreeSmall)?;
        }
        let mut plan = Plan::build(&spot, &layout, term, &groups)?;
        let mut runs = layout.runs(&spot);

        let (cc_maj, cc_min) = ctx.compute_capability().map_err(e)?;
        let arch: &'static str = Box::leak(format!("compute_{cc_maj}{cc_min}").into_boxed_str());
        static PTX: std::sync::OnceLock<Result<crate::device::nvrtc::Ptx, String>> =
            std::sync::OnceLock::new();
        static SMALL_PTX: std::sync::OnceLock<Result<crate::device::nvrtc::Ptx, String>> =
            std::sync::OnceLock::new();
        let compile = |source: &str| {
            crate::device::nvrtc::compile_ptx_with_opts(
                source,
                crate::device::nvrtc::CompileOptions {
                    arch: Some(arch),
                    ..Default::default()
                },
            )
            .map_err(e)
        };
        let ptx = match small {
            None => PTX.get_or_init(|| compile(KERNELS)),
            Some(_) => SMALL_PTX.get_or_init(|| compile(SMALL_KERNELS)),
        }
        .clone()?;
        let module = ctx.load_module(ptx).map_err(e)?;
        let func = |name: &str| module.load_function(name).map_err(e);
        let lean = std::env::var("SOLVER_SHOW_LEAN").is_ok_and(|v| v == "1");
        let (f_up_show, show_layout) = ShowLayout::load(&module, &plan.max_sorted, lean)?;
        let (f_up_fold, fold_shared) = fold_kernel(&module, true)?;
        let f_icm_order = match spot.icm {
            Some(_) => {
                let f = func("mw_icm_order")?;
                let need = (0..NP)
                    .map(|p| Self::icm_order_shared_bytes(&plan.max_sorted, p))
                    .max()
                    .unwrap();
                f.set_attribute(
                    sys::CUfunction_attribute::CU_FUNC_ATTRIBUTE_MAX_DYNAMIC_SHARED_SIZE_BYTES,
                    need as i32,
                )
                .map_err(|err| {
                    format!("ICM order kernel needs {need} bytes of shared memory: {err:?}")
                })?;
                Some(f)
            }
            None => None,
        };

        let up32 = |v: &[u32]| upload(&stream, v, 1);
        let upi = |v: &[i32]| upload(&stream, v, 1);
        let up64 = |v: &[u64]| upload(&stream, v, 1);
        let upf = |v: &[f32]| upload(&stream, v, 1);

        let nh: [usize; NP] = std::array::from_fn(|p| spot.hands[p].len());
        let nh_max = *nh.iter().max().unwrap();
        let hands = &spot.hands;
        let c1: [Vec<u32>; NP] =
            std::array::from_fn(|k| hands[k].iter().map(|h| h.c1 as u32).collect());
        let c2: [Vec<u32>; NP] =
            std::array::from_fn(|k| hands[k].iter().map(|h| h.c2 as u32).collect());
        let mask: [Vec<u64>; NP] =
            std::array::from_fn(|k| hands[k].iter().map(|h| h.mask).collect());
        // same[p][j]: hand j of q (first opponent) as a hand of r, if held.
        let same: [Vec<u32>; NP] = std::array::from_fn(|p| {
            let (q, r) = others(p);
            spot.hand_combo[q]
                .iter()
                .map(|&k| {
                    let j = spot.combo_hand[r][k as usize];
                    if j == super::game::NO_HAND {
                        u32::MAX
                    } else {
                        j as u32
                    }
                })
                .collect()
        });

        let (arenas, small) = match small {
            None => (
                upload_arenas(&stream, &spot, &layout, &runs, storage, algo, start)?,
                None,
            ),
            Some(river) => {
                let (arenas, small) = upload_small(&stream, &spot, &layout, &runs, river, start)?;
                if small.arenas.is_some() {
                    // the 16-bit arenas hold only the first streets
                    plan.node_off = layout
                        .nodes
                        .iter()
                        .map(|&n| small.split.offset[n as usize])
                        .collect();
                    runs = std::array::from_fn(|p| small.split.parts[0][p].runs.clone());
                }
                (arenas, Some(small))
            }
        };
        let reach_words = |p: usize| {
            let entries = plan.reach_slots[p] * nh[p];
            match small {
                None => entries,
                Some(_) => entries.div_ceil(2),
            }
        };
        let twins = match &plan.twins_perm {
            Some(perm) => {
                let flat = |k: usize| -> Vec<u32> {
                    let perms = spot.hand_perm[k].iter();
                    perms.flatten().map(|&j| j as u32).collect()
                };
                Some(DevTwins {
                    f_up_chance: func("mw_up_chance_iso")?,
                    f_up_chance_both: func("mw_up_chance_iso_both")?,
                    perm: stream.clone_htod(perm).map_err(e)?,
                    hand_perm: [up32(&flat(0))?, up32(&flat(1))?, up32(&flat(2))?],
                })
            }
            None => None,
        };
        let child_count = match &plan.child_count {
            Some(count) => Some(stream.clone_htod(count).map_err(e)?),
            None => None,
        };
        let bufs = Bufs {
            action: up32(&plan.action)?,
            chance: up32(&plan.chance)?,
            edge_par: up32(&plan.edge_par)?,
            edge_chi: up32(&plan.edge_chi)?,
            edge_card: up32(&plan.edge_card)?,
            fold: up32(&plan.fold)?,
            show: up32(&plan.show)?,
            node_player: upi(&plan.node_player)?,
            node_na: upi(&plan.node_na)?,
            node_off: up64(&plan.node_off)?,
            node_cs: up32(&plan.node_cs)?,
            node_cdiv: upf(&plan.node_cdiv)?,
            node_class: upi(&plan.node_class)?,
            node_river: upi(&plan.node_river)?,
            children: up32(&plan.children)?,
            child_count,
            cfv_slot: up32(&plan.cfv_slot)?,
            cfv: stream
                .alloc_zeros::<f32>(plan.cfv_slots.max(1) * nh_max)
                .map_err(e)?,
            reach_slot: [
                up32(&plan.reach_slot[0])?,
                up32(&plan.reach_slot[1])?,
                up32(&plan.reach_slot[2])?,
            ],
            reach: [
                stream.alloc_zeros::<f32>(reach_words(0)).map_err(e)?,
                stream.alloc_zeros::<f32>(reach_words(1)).map_err(e)?,
                stream.alloc_zeros::<f32>(reach_words(2)).map_err(e)?,
            ],
            weights: [
                upf(&spot.weights[0])?,
                upf(&spot.weights[1])?,
                upf(&spot.weights[2])?,
            ],
            c1: [up32(&c1[0])?, up32(&c1[1])?, up32(&c1[2])?],
            c2: [up32(&c2[0])?, up32(&c2[1])?, up32(&c2[2])?],
            mask: [up64(&mask[0])?, up64(&mask[1])?, up64(&mask[2])?],
            same: [up32(&same[0])?, up32(&same[1])?, up32(&same[2])?],
            coef: upf(&plan.coef)?,
            ocoef: upf(&plan.ocoef)?,
            srt_off: [
                up32(&plan.srt_off[0])?,
                up32(&plan.srt_off[1])?,
                up32(&plan.srt_off[2])?,
            ],
            srt_str: [
                up32(&plan.srt_str[0])?,
                up32(&plan.srt_str[1])?,
                up32(&plan.srt_str[2])?,
            ],
            srt_idx: [
                up32(&plan.srt_idx[0])?,
                up32(&plan.srt_idx[1])?,
                up32(&plan.srt_idx[2])?,
            ],
            cpos_off: [
                up32(&plan.cpos_off[0])?,
                up32(&plan.cpos_off[1])?,
                up32(&plan.cpos_off[2])?,
            ],
            cpos: [
                up32(&plan.cpos[0])?,
                up32(&plan.cpos[1])?,
                up32(&plan.cpos[2])?,
            ],
            rank_pair: up32(&plan.rank_pair)?,
            lock_off: stream.clone_htod(&lock_off_host).map_err(e)?,
            lock_sigma: upf(&lock_sigma_host)?,
            disc: stream.alloc_zeros::<f32>(4).map_err(e)?,
            arenas,
        };

        Ok(MwGpuSolver {
            iteration: 0,
            regrets_ahead: 0,
            algo,
            storage,
            f_copy_root: func("mw_copy_root")?,
            f_down_action: func("mw_down_action")?,
            f_down_action_q: func("mw_down_action_q")?,
            f_down_chance: func("mw_down_chance")?,
            f_up_fold,
            fold_shared,
            f_up_show,
            f_icm_order,
            f_up_chance: func(match layout.folded {
                Some(_) => "mw_up_chance_grouped",
                None => "mw_up_chance",
            })?,
            f_up_chance_both: func(match layout.folded {
                Some(_) => "mw_up_chance_grouped_both",
                None => "mw_up_chance_both",
            })?,
            f_up_action: func("mw_up_action")?,
            f_up_action_both: func("mw_up_action_both")?,
            f_up_action_q: func("mw_up_action_q")?,
            f_up_action_q_both: func("mw_up_action_q_both")?,
            f_scale: func("mw_scale")?,
            sweeps: plan.sweeps,
            nh: nh.map(|x| x as i32),
            nh_max: nh_max as i32,
            avg_cfv_slots: plan.avg_cfv_slots.max(1),
            avg_cfv_slot_host: plan.avg_cfv_slot,
            root_is_terminal: plan.node_class.first().is_some_and(|&c| c >= 0),
            max_sorted: plan.max_sorted,
            show_layout,
            show_threads: std::env::var("SOLVER_SHOW_THREADS")
                .ok()
                .and_then(|v| v.parse::<u32>().ok())
                .map(|t| (t + 31) / 32 * 32)
                // (`mw_quick_show` adds up wrong in a block of 32)
                .filter(|&t| (64..=256).contains(&t)),
            bufs,
            cfv_avg: None,
            cfv_avg_tried: false,
            locks,
            lock_labels,
            locks_moved,
            use_iso,
            twins,
            runs,
            nodes: layout.nodes,
            small,
            bytes,
            reach_current: false,
            graphs: None,
            eval_graphs: None,
            eval_warmed: false,
            prof: None,
            folded: layout.folded,
            ran: 0,
            round_secs: f64::INFINITY,
            spot,
            _ctx: ctx,
            stream,
            _module: module,
        })
    }

    /// Dynamic shared memory of the ICM order kernel for traverser p.
    fn icm_order_shared_bytes(max_sorted: &[usize; NP], p: usize) -> usize {
        let (q, r) = others(p);
        (2 * 2704 + 3 * max_sorted[q] + 9 * max_sorted[r]) * 4
    }

    pub fn device_bytes(&self) -> u64 {
        self.bytes.total()
    }

    /// Groups the subtrees below the first chance layer are swept in.
    pub fn num_groups(&self) -> usize {
        self.sweeps.len() - 1
    }

    pub fn describe(&self) -> String {
        let s = match self.storage {
            Storage::F32 => "f32",
            Storage::Compressed => match self.small.as_ref().map(|s| s.river) {
                None => "16-bit",
                Some(RiverMode::Exact16) => "16-bit (reaches too)",
                Some(RiverMode::I8RegretU16Strat) => "16-bit (river 8/16)",
                Some(RiverMode::CompactU8Sqrt) => "16-bit (river 8)",
            },
        };
        let groups = match self.num_groups() {
            0 | 1 => String::new(),
            g => format!(", {g} card groups"),
        };
        let by = if crate::device::is_amd() {
            "HIP"
        } else {
            "CUDA"
        };
        format!(
            "{by}, {s} arenas, {:.2} GB on the GPU{groups}",
            self.device_bytes() as f64 / 1e9
        )
    }

    /// Time every kernel (synchronizing around each launch; CUDA graphs
    /// are dropped while on). For tuning only.
    pub fn set_profiling(&mut self, on: bool) {
        self.prof = on.then(Default::default);
        self.graphs = None;
        self.eval_graphs = None;
    }

    /// Kernel name, seconds and launches since profiling started, slowest
    /// first.
    pub fn profile(&self) -> Vec<(&'static str, f64, u64)> {
        let mut v: Vec<_> = match &self.prof {
            Some(p) => p.borrow().iter().map(|(&k, &(t, n))| (k, t, n)).collect(),
            None => Vec::new(),
        };
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        v
    }

    fn timed(
        &self,
        name: &'static str,
        f: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let Some(prof) = &self.prof else { return f() };
        self.stream.synchronize().map_err(e)?;
        let t = std::time::Instant::now();
        f()?;
        self.stream.synchronize().map_err(e)?;
        let mut p = prof.borrow_mut();
        let x = p.entry(name).or_insert((0.0, 0));
        x.0 += t.elapsed().as_secs_f64();
        x.1 += 1;
        Ok(())
    }

    fn cfg(blocks: i32, shared: usize) -> LaunchConfig {
        LaunchConfig {
            grid_dim: (blocks as u32, 1, 1),
            block_dim: (BLOCK, 1, 1),
            shared_mem_bytes: shared as u32,
        }
    }

    /// The river arenas of `players` for the kernels of a solve in small
    /// numbers (nothing otherwise).
    fn small_args(&self, players: &[usize]) -> Vec<u64> {
        let small = self.small.as_ref();
        small.map_or_else(Vec::new, |s| s.args(&self.stream, players))
    }

    fn p<T>(&self, s: &CudaSlice<T>) -> u64 {
        ptr(s, &self.stream)
    }

    fn copy_root(&self) -> Result<(), String> {
        let b = &self.bufs;
        let [nh0, nh1, nh2] = self.nh;
        self.timed("copy_root", || {
            launch!(
                self.stream,
                &self.f_copy_root,
                Self::cfg(8, 0),
                [
                    self.p(&b.weights[0]),
                    self.p(&b.weights[1]),
                    self.p(&b.weights[2]),
                    self.p(&b.reach[0]),
                    self.p(&b.reach[1]),
                    self.p(&b.reach[2]),
                    nh0,
                    nh1,
                    nh2,
                ]
            )
        })
    }

    fn down_edges(&self, sp: Span, only: i32) -> Result<(), String> {
        if sp.count == 0 {
            return Ok(());
        }
        let b = &self.bufs;
        let [nh0, nh1, nh2] = self.nh;
        self.timed("down_chance", || {
            launch!(
                self.stream,
                &self.f_down_chance,
                Self::cfg(sp.count, 0),
                [
                    self.p(&b.edge_par),
                    self.p(&b.edge_chi),
                    self.p(&b.edge_card),
                    sp.start,
                    sp.count,
                    only,
                    self.p(&b.reach_slot[0]),
                    self.p(&b.reach_slot[1]),
                    self.p(&b.reach_slot[2]),
                    self.p(&b.mask[0]),
                    self.p(&b.mask[1]),
                    self.p(&b.mask[2]),
                    self.p(&b.reach[0]),
                    self.p(&b.reach[1]),
                    self.p(&b.reach[2]),
                    nh0,
                    nh1,
                    nh2,
                ]
            )
        })
    }

    /// Down sweep of one sweep. mode 0 uses current strategies, 1 average
    /// strategies. only >= 0 recomputes just that player's reach.
    fn down(&self, s: usize, mode: i32, only: i32) -> Result<(), String> {
        let b = &self.bufs;
        let [nh0, nh1, nh2] = self.nh;
        let reach = [
            self.p(&b.reach[0]),
            self.p(&b.reach[1]),
            self.p(&b.reach[2]),
        ];
        let null = 0u64;
        let sw = &self.sweeps[s];
        self.down_edges(sw.entry, only)?;
        for ls in &sw.levels {
            let sp = ls.action;
            if sp.count > 0 {
                match &b.arenas {
                    DevArenas::F32 { reg, str, prd } => {
                        let pr = |k: usize| prd.as_ref().map(|x| self.p(&x[k])).unwrap_or(null);
                        self.timed("down_action", || {
                            launch!(
                                self.stream,
                                &self.f_down_action,
                                Self::cfg(sp.count, 0),
                                [
                                    self.p(&b.action),
                                    sp.start,
                                    sp.count,
                                    mode,
                                    only,
                                    self.p(&b.node_player),
                                    self.p(&b.node_na),
                                    self.p(&b.node_off),
                                    self.p(&b.node_cs),
                                    self.p(&b.children),
                                    self.p(&b.reach_slot[0]),
                                    self.p(&b.reach_slot[1]),
                                    self.p(&b.reach_slot[2]),
                                    self.p(&reg[0]),
                                    self.p(&reg[1]),
                                    self.p(&reg[2]),
                                    pr(0),
                                    pr(1),
                                    pr(2),
                                    self.p(&str[0]),
                                    self.p(&str[1]),
                                    self.p(&str[2]),
                                    self.p(&b.lock_sigma),
                                    self.p(&b.lock_off),
                                    reach[0],
                                    reach[1],
                                    reach[2],
                                    nh0,
                                    nh1,
                                    nh2,
                                ]
                            )
                        })?;
                    }
                    DevArenas::Q {
                        reg,
                        str,
                        prd,
                        rsc,
                        psc,
                        ..
                    } => {
                        let pr = |k: usize| prd.as_ref().map(|x| self.p(&x[k])).unwrap_or(null);
                        let ps = |k: usize| psc.as_ref().map(|x| self.p(&x[k])).unwrap_or(null);
                        let more = self.small_args(&[0, 1, 2]);
                        self.timed("down_action_q", || {
                            launch!(
                                self.stream,
                                &self.f_down_action_q,
                                Self::cfg(sp.count, 0),
                                [
                                    self.p(&b.action),
                                    sp.start,
                                    sp.count,
                                    mode,
                                    only,
                                    self.p(&b.node_player),
                                    self.p(&b.node_na),
                                    self.p(&b.node_off),
                                    self.p(&b.node_cs),
                                    self.p(&b.children),
                                    self.p(&b.reach_slot[0]),
                                    self.p(&b.reach_slot[1]),
                                    self.p(&b.reach_slot[2]),
                                    self.p(&reg[0]),
                                    self.p(&reg[1]),
                                    self.p(&reg[2]),
                                    pr(0),
                                    pr(1),
                                    pr(2),
                                    self.p(&str[0]),
                                    self.p(&str[1]),
                                    self.p(&str[2]),
                                    self.p(&rsc[0]),
                                    self.p(&rsc[1]),
                                    self.p(&rsc[2]),
                                    ps(0),
                                    ps(1),
                                    ps(2),
                                    self.p(&b.lock_sigma),
                                    self.p(&b.lock_off),
                                    reach[0],
                                    reach[1],
                                    reach[2],
                                    nh0,
                                    nh1,
                                    nh2,
                                ],
                                &more
                            )
                        })?;
                    }
                }
            }
            self.down_edges(ls.edge, only)?;
        }
        Ok(())
    }

    /// Terminal kernels (`up_fold`, `up_show`, `icm_order`) for one level,
    /// writing counterfactual values into `bufs.cfv`.
    fn up_terminals(
        &self,
        ls: &LevelSpans,
        p: usize,
        show_threads: u32,
        show_shared: usize,
    ) -> Result<(), String> {
        let b = &self.bufs;
        let (q, r) = others(p);
        let (pi, qi, ri) = (p as i32, q as i32, r as i32);
        let (nh_p, nh_q, nh_r, nh_max) = (self.nh[p], self.nh[q], self.nh[r], self.nh_max);
        let sp = ls.fold;
        if sp.count > 0 {
            self.timed("up_fold", || {
                launch!(
                    self.stream,
                    &self.f_up_fold,
                    Self::cfg(sp.count, self.fold_shared),
                    [
                        self.p(&b.fold),
                        sp.start,
                        sp.count,
                        pi,
                        qi,
                        ri,
                        self.p(&b.node_class),
                        self.p(&b.coef),
                        self.p(&b.reach_slot[q]),
                        self.p(&b.reach_slot[r]),
                        self.p(&b.reach[q]),
                        self.p(&b.reach[r]),
                        self.p(&b.c1[p]),
                        self.p(&b.c2[p]),
                        self.p(&b.c1[q]),
                        self.p(&b.c2[q]),
                        self.p(&b.c1[r]),
                        self.p(&b.c2[r]),
                        self.p(&b.same[p]),
                        self.p(&b.cfv_slot),
                        self.p(&b.cfv),
                        nh_p,
                        nh_q,
                        nh_r,
                        nh_max,
                    ]
                )
            })?;
        }
        let sp = ls.show;
        if sp.count > 0 {
            let cfg = LaunchConfig {
                grid_dim: (sp.count as u32, 1, 1),
                block_dim: (show_threads, 1, 1),
                shared_mem_bytes: show_shared as u32,
            };
            self.timed("up_show", || {
                launch!(
                    self.stream,
                    &self.f_up_show,
                    cfg,
                    [
                        self.p(&b.show),
                        sp.start,
                        sp.count,
                        pi,
                        qi,
                        ri,
                        self.p(&b.node_class),
                        self.p(&b.coef),
                        self.p(&b.node_river),
                        self.p(&b.reach_slot[q]),
                        self.p(&b.reach_slot[r]),
                        self.p(&b.reach[q]),
                        self.p(&b.reach[r]),
                        self.p(&b.srt_off[p]),
                        self.p(&b.srt_str[p]),
                        self.p(&b.srt_idx[p]),
                        self.p(&b.srt_off[q]),
                        self.p(&b.srt_str[q]),
                        self.p(&b.srt_idx[q]),
                        self.p(&b.srt_off[r]),
                        self.p(&b.srt_str[r]),
                        self.p(&b.srt_idx[r]),
                        self.p(&b.cpos_off[q]),
                        self.p(&b.cpos[q]),
                        self.p(&b.cpos_off[r]),
                        self.p(&b.cpos[r]),
                        self.p(&b.rank_pair),
                        self.p(&b.c1[p]),
                        self.p(&b.c2[p]),
                        self.p(&b.c1[q]),
                        self.p(&b.c2[q]),
                        self.p(&b.c1[r]),
                        self.p(&b.c2[r]),
                        self.p(&b.same[p]),
                        self.p(&b.cfv_slot),
                        self.p(&b.cfv),
                        nh_p,
                        nh_q,
                        nh_r,
                        nh_max,
                        (self.show_layout == ShowLayout::Lean) as i32,
                    ]
                )
            })?;
            if let Some(f) = &self.f_icm_order {
                let cfg = LaunchConfig {
                    grid_dim: (sp.count as u32, 1, 1),
                    block_dim: (show_threads, 1, 1),
                    shared_mem_bytes: Self::icm_order_shared_bytes(&self.max_sorted, p) as u32,
                };
                self.timed("icm_order", || {
                    launch!(
                        self.stream,
                        f,
                        cfg,
                        [
                            self.p(&b.show),
                            sp.start,
                            sp.count,
                            pi,
                            self.p(&b.node_class),
                            self.p(&b.ocoef),
                            self.p(&b.node_river),
                            self.p(&b.reach_slot[q]),
                            self.p(&b.reach_slot[r]),
                            self.p(&b.reach[q]),
                            self.p(&b.reach[r]),
                            self.p(&b.srt_off[p]),
                            self.p(&b.srt_str[p]),
                            self.p(&b.srt_idx[p]),
                            self.p(&b.srt_off[q]),
                            self.p(&b.srt_str[q]),
                            self.p(&b.srt_idx[q]),
                            self.p(&b.srt_off[r]),
                            self.p(&b.srt_str[r]),
                            self.p(&b.srt_idx[r]),
                            self.p(&b.cpos_off[q]),
                            self.p(&b.cpos[q]),
                            self.p(&b.cpos_off[r]),
                            self.p(&b.cpos[r]),
                            self.p(&b.rank_pair),
                            self.p(&b.c1[p]),
                            self.p(&b.c2[p]),
                            self.p(&b.c1[q]),
                            self.p(&b.c2[q]),
                            self.p(&b.c1[r]),
                            self.p(&b.c2[r]),
                            self.p(&b.cfv_slot),
                            self.p(&b.cfv),
                            nh_q,
                            nh_r,
                            nh_max,
                        ]
                    )
                })?;
            }
        }
        Ok(())
    }

    /// Up sweep of one sweep for traverser p. mode 0: CFR update, 1: best
    /// response, 2: average strategy. The root's values end in cfv slot 0.
    fn up(&self, s: usize, p: usize, mode: i32) -> Result<(), String> {
        let b = &self.bufs;
        let pi = p as i32;
        let (nh_p, nh_max) = (self.nh[p], self.nh_max);
        let show_shared = self.show_layout.shared_bytes(&self.max_sorted, p);
        // One thread per hand of p in whole warps, at most 256 (the kernel's
        // launch bound; SOLVER_SHOW_THREADS overrides, for tuning).
        let show_threads = self
            .show_threads
            .unwrap_or(((nh_p as u32 + 31) / 32 * 32).clamp(64, 256));
        let null = 0u64;
        for ls in self.sweeps[s].levels.iter().rev() {
            self.up_terminals(ls, p, show_threads, show_shared)?;
            let sp = ls.chance;
            if sp.count > 0 {
                self.timed("up_chance", || match (&self.twins, &b.child_count) {
                    (None, None) => launch!(
                        self.stream,
                        &self.f_up_chance,
                        Self::cfg(sp.count, 0),
                        [
                            self.p(&b.chance),
                            sp.start,
                            sp.count,
                            self.p(&b.node_cs),
                            self.p(&b.children),
                            self.p(&b.node_cdiv),
                            self.p(&b.mask[p]),
                            self.p(&b.cfv_slot),
                            self.p(&b.cfv),
                            nh_p,
                            nh_max,
                        ]
                    ),
                    (None, Some(count)) => launch!(
                        self.stream,
                        &self.f_up_chance,
                        Self::cfg(sp.count, 0),
                        [
                            self.p(&b.chance),
                            sp.start,
                            sp.count,
                            self.p(&b.node_cs),
                            self.p(&b.children),
                            self.p(count),
                            self.p(&b.node_cdiv),
                            self.p(&b.mask[p]),
                            self.p(&b.cfv_slot),
                            self.p(&b.cfv),
                            nh_p,
                            nh_max,
                        ]
                    ),
                    (Some(t), _) => launch!(
                        self.stream,
                        &t.f_up_chance,
                        Self::cfg(sp.count, 0),
                        [
                            self.p(&b.chance),
                            sp.start,
                            sp.count,
                            self.p(&b.node_cs),
                            self.p(&b.children),
                            self.p(&t.perm),
                            self.p(&t.hand_perm[p]),
                            self.p(&b.node_cdiv),
                            self.p(&b.mask[p]),
                            self.p(&b.cfv_slot),
                            self.p(&b.cfv),
                            nh_p,
                            nh_max,
                        ]
                    ),
                })?;
            }
            let sp = ls.action;
            if sp.count > 0 {
                match &b.arenas {
                    DevArenas::F32 { reg, str, prd } => {
                        let prd = prd.as_ref().map(|x| self.p(&x[p])).unwrap_or(null);
                        self.timed("up_action", || {
                            launch!(
                                self.stream,
                                &self.f_up_action,
                                Self::cfg(sp.count, 0),
                                [
                                    self.p(&b.action),
                                    sp.start,
                                    sp.count,
                                    pi,
                                    mode,
                                    self.p(&b.node_player),
                                    self.p(&b.node_na),
                                    self.p(&b.node_off),
                                    self.p(&b.node_cs),
                                    self.p(&b.children),
                                    self.p(&reg[p]),
                                    prd,
                                    self.p(&str[p]),
                                    self.p(&b.lock_sigma),
                                    self.p(&b.lock_off),
                                    self.p(&b.reach_slot[p]),
                                    self.p(&b.reach[p]),
                                    self.p(&b.disc),
                                    self.p(&b.cfv_slot),
                                    self.p(&b.cfv),
                                    nh_p,
                                    nh_max,
                                ]
                            )
                        })?;
                    }
                    DevArenas::Q {
                        reg,
                        str,
                        prd,
                        rsc,
                        ssc,
                        psc,
                    } => {
                        let prd = prd.as_ref().map(|x| self.p(&x[p])).unwrap_or(null);
                        let psc = psc.as_ref().map(|x| self.p(&x[p])).unwrap_or(null);
                        let more = self.small_args(&[p]);
                        self.timed("up_action_q", || {
                            launch!(
                                self.stream,
                                &self.f_up_action_q,
                                Self::cfg(sp.count, 0),
                                [
                                    self.p(&b.action),
                                    sp.start,
                                    sp.count,
                                    pi,
                                    mode,
                                    self.p(&b.node_player),
                                    self.p(&b.node_na),
                                    self.p(&b.node_off),
                                    self.p(&b.node_cs),
                                    self.p(&b.children),
                                    self.p(&reg[p]),
                                    prd,
                                    self.p(&str[p]),
                                    self.p(&rsc[p]),
                                    psc,
                                    self.p(&ssc[p]),
                                    self.p(&b.lock_sigma),
                                    self.p(&b.lock_off),
                                    self.p(&b.reach_slot[p]),
                                    self.p(&b.reach[p]),
                                    self.p(&b.disc),
                                    self.p(&b.cfv_slot),
                                    self.p(&b.cfv),
                                    nh_p,
                                    nh_max,
                                ],
                                &more
                            )
                        })?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Fused best-response + average-strategy up sweep for traverser p.
    /// Writes best-response values into `bufs.cfv` and average-strategy values
    /// into `cfv_avg`, running terminal kernels only once.
    fn up_both(
        &self,
        s: usize,
        p: usize,
        avg_cs: &CudaSlice<u32>,
        cfv_avg: &CudaSlice<f32>,
    ) -> Result<(), String> {
        let b = &self.bufs;
        let pi = p as i32;
        let (nh_p, nh_max) = (self.nh[p], self.nh_max);
        let show_shared = self.show_layout.shared_bytes(&self.max_sorted, p);
        let show_threads = self
            .show_threads
            .unwrap_or(((nh_p as u32 + 31) / 32 * 32).clamp(64, 256));
        let avg_cs_p = self.p(avg_cs);
        let cfv_avg_p = self.p(cfv_avg);
        for ls in self.sweeps[s].levels.iter().rev() {
            self.up_terminals(ls, p, show_threads, show_shared)?;
            let sp = ls.chance;
            if sp.count > 0 {
                self.timed("up_chance_both", || match (&self.twins, &b.child_count) {
                    (None, None) => launch!(
                        self.stream,
                        &self.f_up_chance_both,
                        Self::cfg(sp.count, 0),
                        [
                            self.p(&b.chance),
                            sp.start,
                            sp.count,
                            self.p(&b.node_cs),
                            self.p(&b.children),
                            self.p(&b.node_class),
                            self.p(&b.node_cdiv),
                            self.p(&b.mask[p]),
                            self.p(&b.cfv_slot),
                            avg_cs_p,
                            self.p(&b.cfv),
                            cfv_avg_p,
                            nh_p,
                            nh_max,
                        ]
                    ),
                    (None, Some(count)) => launch!(
                        self.stream,
                        &self.f_up_chance_both,
                        Self::cfg(sp.count, 0),
                        [
                            self.p(&b.chance),
                            sp.start,
                            sp.count,
                            self.p(&b.node_cs),
                            self.p(&b.children),
                            self.p(count),
                            self.p(&b.node_class),
                            self.p(&b.node_cdiv),
                            self.p(&b.mask[p]),
                            self.p(&b.cfv_slot),
                            avg_cs_p,
                            self.p(&b.cfv),
                            cfv_avg_p,
                            nh_p,
                            nh_max,
                        ]
                    ),
                    (Some(t), _) => launch!(
                        self.stream,
                        &t.f_up_chance_both,
                        Self::cfg(sp.count, 0),
                        [
                            self.p(&b.chance),
                            sp.start,
                            sp.count,
                            self.p(&b.node_cs),
                            self.p(&b.children),
                            self.p(&t.perm),
                            self.p(&t.hand_perm[p]),
                            self.p(&b.node_class),
                            self.p(&b.node_cdiv),
                            self.p(&b.mask[p]),
                            self.p(&b.cfv_slot),
                            avg_cs_p,
                            self.p(&b.cfv),
                            cfv_avg_p,
                            nh_p,
                            nh_max,
                        ]
                    ),
                })?;
            }
            let sp = ls.action;
            if sp.count > 0 {
                match &b.arenas {
                    DevArenas::F32 { str, .. } => {
                        self.timed("up_action_both", || {
                            launch!(
                                self.stream,
                                &self.f_up_action_both,
                                Self::cfg(sp.count, 0),
                                [
                                    self.p(&b.action),
                                    sp.start,
                                    sp.count,
                                    pi,
                                    self.p(&b.node_player),
                                    self.p(&b.node_na),
                                    self.p(&b.node_off),
                                    self.p(&b.node_cs),
                                    self.p(&b.children),
                                    self.p(&b.node_class),
                                    self.p(&str[p]),
                                    self.p(&b.lock_sigma),
                                    self.p(&b.lock_off),
                                    self.p(&b.cfv_slot),
                                    avg_cs_p,
                                    self.p(&b.cfv),
                                    cfv_avg_p,
                                    nh_p,
                                    nh_max,
                                ]
                            )
                        })?;
                    }
                    DevArenas::Q { str, .. } => {
                        let more = self.small_args(&[p]);
                        self.timed("up_action_q_both", || {
                            launch!(
                                self.stream,
                                &self.f_up_action_q_both,
                                Self::cfg(sp.count, 0),
                                [
                                    self.p(&b.action),
                                    sp.start,
                                    sp.count,
                                    pi,
                                    self.p(&b.node_player),
                                    self.p(&b.node_na),
                                    self.p(&b.node_off),
                                    self.p(&b.node_cs),
                                    self.p(&b.children),
                                    self.p(&b.node_class),
                                    self.p(&str[p]),
                                    self.p(&b.lock_sigma),
                                    self.p(&b.lock_off),
                                    self.p(&b.cfv_slot),
                                    avg_cs_p,
                                    self.p(&b.cfv),
                                    cfv_avg_p,
                                    nh_p,
                                    nh_max,
                                ],
                                &more
                            )
                        })?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Group reaches persist between traversals only with a single group.
    fn groups_resident(&self) -> bool {
        self.sweeps.len() <= 2
    }

    /// Whole-tree down sweep for every player.
    fn down_all(&self, mode: i32) -> Result<(), String> {
        self.copy_root()?;
        for s in 0..self.sweeps.len() {
            self.down(s, mode, -1)?;
        }
        Ok(())
    }

    /// Parts a traversal is played in: one for each card group.
    fn parts(&self) -> usize {
        self.num_groups().max(1)
    }

    /// Part `k` of traversal p of one iteration. The whole traversal: refresh
    /// the reach of the player updated last, then the CFR up sweep (groups
    /// first, then the root part).
    fn traversal(&self, p: usize, k: usize) -> Result<(), String> {
        let refresh = ((p + 2) % NP) as i32;
        if k == 0 {
            self.down(0, 0, refresh)?;
        }
        let group_only = if self.groups_resident() { refresh } else { -1 };
        let s = k + 1;
        if s < self.sweeps.len() {
            self.down(s, 0, group_only)?;
            self.up(s, p, 0)?;
        }
        if s == self.parts() {
            self.up(0, p, 0)?;
        }
        Ok(())
    }

    /// One round. The card is only given the work: `synchronize` waits for it.
    pub fn iterate(&mut self) -> Result<(), String> {
        self.round(None).map(|_| ())
    }

    /// One round, waited for, that a long round leaves early once `quit` says
    /// so: false then. What it had updated stays updated, without counting as
    /// a round: the next one plays all of it again.
    pub fn iterate_until(&mut self, quit: &dyn Fn() -> bool) -> Result<bool, String> {
        let started = std::time::Instant::now();
        let whole = self.round(Some(quit))?;
        self.synchronize()?;
        if whole {
            self.round_secs = started.elapsed().as_secs_f64();
        }
        Ok(whole)
    }

    /// Whether to leave what is being worked out, asked between its parts.
    fn leave(&self, quit: Option<&dyn Fn() -> bool>) -> Result<bool, String> {
        let Some(quit) = quit.filter(|_| self.round_secs >= LONG_ROUND_SECS) else {
            return Ok(false);
        };
        self.synchronize()?;
        Ok(quit())
    }

    /// What a round starts with: its number and its discounts are on the card,
    /// and so is everybody's reach.
    fn begin_round(&mut self) -> Result<(), String> {
        self.iteration += 1;
        self.ran += 1;
        let ahead = self.regrets_ahead;
        let d = Discounts::multiway(self.algo, self.spot.board.len(), self.iteration, ahead);
        self.stream
            .memcpy_htod(
                &[d.pos, d.neg, d.strat, f32::from_bits(self.iteration)],
                &mut self.bufs.disc,
            )
            .map_err(e)?;
        if !self.reach_current {
            self.down_all(0)?;
            self.reach_current = true;
        }
        Ok(())
    }

    /// The part of a round in which player p learns, and nobody else.
    #[cfg(test)]
    fn learn(&mut self, p: usize) -> Result<(), String> {
        self.begin_round()?;
        self.reach_current = false;
        (0..self.parts()).try_for_each(|part| self.traversal(p, part))?;
        self.synchronize()
    }

    /// What `work` starts on the card, kept as one graph instead of run.
    fn record(&self, work: impl FnOnce() -> Result<(), String>) -> Result<CudaGraph, String> {
        self.stream
            .begin_capture(sys::CUstreamCaptureMode::CU_STREAM_CAPTURE_MODE_THREAD_LOCAL)
            .map_err(e)?;
        let res = work();
        let graph = self
            .stream
            .end_capture(
                sys::CUgraphInstantiate_flags::CUDA_GRAPH_INSTANTIATE_FLAG_AUTO_FREE_ON_LAUNCH,
            )
            .map_err(e)?;
        res?;
        graph.ok_or_else(|| "graph capture failed".into())
    }

    fn round(&mut self, quit: Option<&dyn Fn() -> bool>) -> Result<bool, String> {
        self.begin_round()?;
        let parts = self.parts();
        if self.graphs.is_none() && self.ran > 1 && self.prof.is_none() {
            // The first iteration ran eagerly (module JIT, lazy loading);
            // capture the parts of the three traversals. Kernels read the
            // discounts and the iteration from device memory, so the graphs
            // stay valid.
            let part = |i| self.record(|| self.traversal(i / parts, i % parts));
            self.graphs = Some((0..NP * parts).map(part).collect::<Result<_, _>>()?);
        }
        for part in 0..NP * parts {
            if self.leave(quit)? {
                self.iteration -= 1;
                self.ran -= 1;
                self.reach_current = false;
                return Ok(false);
            }
            match &self.graphs {
                Some(graphs) => graphs[part].launch().map_err(e)?,
                None => self.traversal(part / parts, part % parts)?,
            }
        }
        self.locks_moved = false;
        Ok(true)
    }

    /// Waits for queued work.
    pub fn synchronize(&self) -> Result<(), String> {
        self.stream.synchronize().map_err(e)
    }

    fn root_values_from(&self, buf: &CudaSlice<f32>, p: usize) -> Result<Vec<f32>, String> {
        let nh = self.nh[p] as usize;
        // The root is level 0, slot 0.
        let view = buf.slice(0..nh);
        let mut out = vec![0f32; nh];
        self.stream.memcpy_dtoh(&view, &mut out).map_err(e)?;
        Ok(out)
    }

    fn root_values(&self, p: usize) -> Result<Vec<f32>, String> {
        self.root_values_from(&self.bufs.cfv, p)
    }

    fn eval_down(&self) -> Result<(), String> {
        self.copy_root()?;
        self.down(0, 1, -1)?;
        if self.groups_resident() {
            for s in 1..self.sweeps.len() {
                self.down(s, 1, -1)?;
            }
        }
        Ok(())
    }

    fn eval_both_part(&self, p: usize, part: usize, backing: &AvgCfv) -> Result<(), String> {
        let (avg_cs, cfv_avg, alias) = match backing {
            AvgCfv::Own(cs, buf) => (cs, buf, false),
            AvgCfv::AliasReach(cs) => (cs, &self.bufs.reach[p], true),
        };
        if self.groups_resident() {
            for s in 1..self.sweeps.len() {
                self.up_both(s, p, avg_cs, cfv_avg)?;
            }
            self.up_both(0, p, avg_cs, cfv_avg)?;
        } else {
            let s = part + 1;
            if alias {
                let (q, r) = others(p);
                self.down(s, 1, q as i32)?;
                self.down(s, 1, r as i32)?;
            } else {
                self.down(s, 1, -1)?;
            }
            self.up_both(s, p, avg_cs, cfv_avg)?;
            if s == self.parts() {
                self.up_both(0, p, avg_cs, cfv_avg)?;
            }
        }
        Ok(())
    }

    /// Restore player `p`'s average-strategy reaches after `reach[p]` was used
    /// as `cfv_avg` scratch during player `p`'s eval sweep.
    fn eval_restore_reach(&self, p: usize) -> Result<(), String> {
        self.copy_root()?;
        self.down(0, 1, p as i32)?;
        if self.groups_resident() {
            for s in 1..self.sweeps.len() {
                self.down(s, 1, p as i32)?;
            }
        }
        Ok(())
    }

    /// Diagnostic label for which exploitability path is active (after at least
    /// one `exploitability` call).
    pub fn eval_mode_label(&self) -> &'static str {
        match &self.cfv_avg {
            Some(AvgCfv::Own(_, _)) => "fused (own)",
            Some(AvgCfv::AliasReach(_)) => "fused (reach-alias)",
            None => "2-pass",
        }
    }

    /// Root values for traverser p under the average strategies (mode 1: p
    /// best responds, 2: p plays its average).
    /// None when `quit` ended it.
    fn eval_values(
        &self,
        p: usize,
        mode: i32,
        quit: Option<&dyn Fn() -> bool>,
    ) -> Result<Option<Vec<f32>>, String> {
        for s in 1..self.sweeps.len() {
            if self.leave(quit)? {
                return Ok(None);
            }
            if !self.groups_resident() {
                self.down(s, 1, -1)?;
            }
            self.up(s, p, mode)?;
        }
        self.up(0, p, mode)?;
        self.root_values(p).map(Some)
    }

    /// Root EVs and best-response gaps (chips) under the average strategy,
    /// computed on the device. Matches `MwSolver::exploitability`.
    pub fn exploitability(&mut self) -> Result<([f64; NP], [f64; NP]), String> {
        let values = self.root_values_all()?;
        Ok(self.evs_and_gaps(&values))
    }

    fn evs_and_gaps(&self, (best, avg): &RootValues) -> ([f64; NP], [f64; NP]) {
        let denom = self.spot.root_triple_mass();
        let mut evs = [0f64; NP];
        let mut gaps = [0f64; NP];
        for p in 0..NP {
            let w = &self.spot.weights[p];
            let dot = |v: &[f32]| {
                w.iter()
                    .zip(v)
                    .map(|(&a, &b)| a as f64 * b as f64)
                    .sum::<f64>()
                    / denom
            };
            let br = dot(&best[p]);
            let ev = dot(&avg[p]);
            evs[p] = ev;
            gaps[p] = (br - ev).max(0.0);
        }
        (evs, gaps)
    }

    /// Every player's counterfactual value per hand at the root under the
    /// average strategies: (when that player best responds, when it plays
    /// its own average). The same numbers as `MwSolver::node_values(0, ..)`
    /// with the range weights as reaches, without downloading the arenas.
    pub fn root_values_all(&mut self) -> Result<RootValues, String> {
        let values = self.root_values_until(None)?;
        Ok(values.expect("nothing ends it early"))
    }

    fn root_values_until(
        &mut self,
        quit: Option<&dyn Fn() -> bool>,
    ) -> Result<Option<RootValues>, String> {
        self.reach_current = false;
        if !self.cfv_avg_tried {
            self.cfv_avg_tried = true;
            // The values of a player's average lie in his own reaches (no
            // memory, and `down` skips him with card groups). A spot of few
            // nodes has too few reaches for that and gets a small buffer.
            let slots = &self.avg_cfv_slot_host;
            let in_reach =
                |p: usize| self.avg_cfv_slots * self.nh[p] as usize <= self.bufs.reach[p].len();
            let own = if (0..NP).all(in_reach) {
                0
            } else {
                self.avg_cfv_slots * self.nh_max as usize
            };
            // (the plan has no place for this: it comes out of the spare room)
            if (own + slots.len()) as u64 * 4 <= HEADROOM / 2 {
                self.cfv_avg = upload(&self.stream, slots, 1).ok().and_then(|slots| {
                    if own == 0 {
                        return Some(AvgCfv::AliasReach(slots));
                    }
                    Some(AvgCfv::Own(
                        slots,
                        self.stream.alloc_zeros::<f32>(own).ok()?,
                    ))
                });
            }
            if self.cfv_avg.is_some() {
                self.avg_cfv_slot_host.clear();
                self.avg_cfv_slot_host.shrink_to_fit();
            }
        }
        if let Some(backing) = &self.cfv_avg {
            let parts = self.parts();
            if self.eval_graphs.is_none() && self.eval_warmed && self.prof.is_none() {
                let part = |i| self.record(|| self.eval_both_part(i / parts, i % parts, backing));
                let graphs = self.record(|| self.eval_down()).and_then(|down| {
                    let parts = (0..NP * parts).map(part).collect::<Result<_, _>>()?;
                    Ok(EvalGraphs { down, parts })
                });
                // (without them a check only takes a little longer)
                self.eval_graphs = graphs.ok();
            }
            match &self.eval_graphs {
                Some(eg) => eg.down.launch().map_err(e)?,
                None => self.eval_down()?,
            }
            let alias = matches!(backing, AvgCfv::AliasReach(_));
            let mut best: [Vec<f32>; NP] = Default::default();
            let mut avg: [Vec<f32>; NP] = Default::default();
            for p in 0..NP {
                for part in 0..parts {
                    if self.leave(quit)? {
                        return Ok(None);
                    }
                    match &self.eval_graphs {
                        Some(eg) => eg.parts[p * parts + part].launch().map_err(e)?,
                        None => self.eval_both_part(p, part, backing)?,
                    }
                }
                best[p] = self.root_values(p)?;
                let avg_buf = match backing {
                    AvgCfv::Own(_, buf) => buf,
                    AvgCfv::AliasReach(_) => &self.bufs.reach[p],
                };
                avg[p] = if self.root_is_terminal {
                    best[p].clone()
                } else {
                    self.root_values_from(avg_buf, p)?
                };
                if alias && p + 1 < NP {
                    self.eval_restore_reach(p)?;
                }
            }
            self.eval_warmed = true;
            return Ok(Some((best, avg)));
        }
        self.eval_down()?;
        let mut best: [Vec<f32>; NP] = Default::default();
        let mut avg: [Vec<f32>; NP] = Default::default();
        for p in 0..NP {
            for (values, mode) in [(&mut best, 1), (&mut avg, 2)] {
                let Some(of_p) = self.eval_values(p, mode, quit)? else {
                    return Ok(None);
                };
                values[p] = of_p;
            }
        }
        Ok(Some((best, avg)))
    }

    pub fn progress(&mut self, elapsed: f64) -> Result<MwProgress, String> {
        let progress = self.progress_until(elapsed, None)?;
        Ok(progress.expect("nothing ends it early"))
    }

    /// `progress`, which a solve with long rounds leaves early once `quit`
    /// says so: None then.
    pub fn progress_until(
        &mut self,
        elapsed: f64,
        quit: Option<&dyn Fn() -> bool>,
    ) -> Result<Option<MwProgress>, String> {
        let Some(values) = self.root_values_until(quit)? else {
            return Ok(None);
        };
        let (evs, gaps) = self.evs_and_gaps(&values);
        let mean = gaps.iter().sum::<f64>() / NP as f64;
        Ok(Some(MwProgress {
            iteration: self.iteration,
            gaps,
            evs,
            exploit_chips: mean,
            exploit_pct_pot: mean / self.spot.tree.config.starting_pot * 100.0,
            elapsed_secs: elapsed,
        }))
    }

    /// Scale device strategy sums (or their per-node scales) by `k` (> 0).
    fn scale_averages(&mut self, k: f32) -> Result<(), String> {
        let scale_slice = |buf: &CudaSlice<f32>| -> Result<(), String> {
            let n = buf.len() as u64;
            if n == 0 {
                return Ok(());
            }
            let blocks = (buf.len().div_ceil(BLOCK as usize)).clamp(1, 65535) as i32;
            launch!(
                self.stream,
                &self.f_scale,
                Self::cfg(blocks, 0),
                [self.p(buf), n, k]
            )
        };
        match &self.bufs.arenas {
            DevArenas::F32 { str, .. } => {
                for buf in str {
                    scale_slice(buf)?;
                }
            }
            DevArenas::Q { ssc, .. } => {
                for buf in ssc {
                    scale_slice(buf)?;
                }
            }
        }
        Ok(())
    }

    /// Re-scale device averages after locks changed, matching
    /// `MwSolver::restart_after_locks`. Leaves `locks_moved` set until the
    /// first adapted round completes in `round()`. Returns true if restarted.
    pub fn restart_after_locks(&mut self, rounds: u32) -> Result<bool, String> {
        let restarted = if rounds > crate::warm::WARM_CLOCK && self.algo == Algorithm::Dcfr {
            let k = crate::warm::WARM_CLOCK as f32 / rounds as f32;
            self.scale_averages(k)?;
            self.iteration = crate::warm::WARM_CLOCK;
            self.regrets_ahead = 0;
            self.reach_current = false;
            self.graphs = None;
            self.eval_graphs = None;
            true
        } else {
            false
        };
        Ok(restarted)
    }

    /// Mark active locks as accepted without restarting.
    pub fn accept_locks(&mut self) {
        self.locks_moved = false;
    }

    /// Downloads the arenas into a CPU solver (same storage as the device)
    /// for queries, saves or further CPU iterations. Under suit isomorphism
    /// the branches not swept stay empty until `ensure_symmetric`.
    pub fn to_cpu(&self) -> Result<MwSolver, String> {
        self.download_cpu(true)
    }

    /// Downloads the device arenas into an existing CPU solver of the same
    /// spot while preserving its lock labels and edit history when both hold
    /// the same active lock set. The arenas it has are filled again: a second
    /// set beside them could be more than the computer has memory for.
    /// If it fails half way, `s` holds some arrays of this round beside others
    /// of the last copy, whose `iteration` it keeps (as `GpuSolver::sync_to_cpu`).
    pub fn sync_to_cpu(&self, s: &mut MwSolver) -> Result<(), String> {
        if !Arc::ptr_eq(&self.spot, &s.spot) {
            return Err("cannot sync GPU solve into a solver of a different spot".into());
        }
        self.download_into(s, true)
    }

    /// Downloads what the solve learned without its average, which stays
    /// empty; after a first pass the branches it left out are filled too.
    pub fn to_cpu_regrets(&self) -> Result<MwSolver, String> {
        self.download_cpu(false)
    }

    fn download_cpu(&self, include_strat: bool) -> Result<MwSolver, String> {
        let mut s = MwSolver::new(self.spot.clone(), self.storage);
        self.download_into(&mut s, include_strat)?;
        Ok(s)
    }

    fn download_into(&self, s: &mut MwSolver, include_strat: bool) -> Result<(), String> {
        // the card knows no player models, only the locks they stand for
        s.adopt_locks(
            &self.locks,
            &self.lock_labels,
            &Default::default(),
            self.use_iso,
        );
        // before the first write, so that it holds for a copy that fails too
        if self.twins.is_some() || self.folded.is_some() || !s.locks.is_empty() {
            s.mark_sym_dirty();
        }
        // (not emptied: were this copy to break off, all it has learned would go)
        s.keep_in(self.storage);
        let ds = self.spot.tree.data_size;
        let nn = self.spot.tree.nodes.len();
        let st = &self.stream;
        match &self.bufs.arenas {
            DevArenas::F32 { reg, str, prd } => {
                let get = |dev: &CudaSlice<f32>, store: &mut Store, p: usize| {
                    let Store::F32(buf) = store else {
                        unreachable!()
                    };
                    download(st, dev, &self.runs[p], buf.as_mut_slice())
                };
                for p in 0..NP {
                    get(&reg[p], &mut s.regrets[p], p)?;
                    if include_strat {
                        get(&str[p], &mut s.strat[p], p)?;
                    }
                }
                if let Some(pr) = prd {
                    let empty = || Box::new(std::array::from_fn(|p| Store::f32(ds[p])));
                    let host = s.preds.get_or_insert_with(empty);
                    for p in 0..NP {
                        get(&pr[p], &mut host[p], p)?;
                    }
                } else {
                    s.preds = None;
                }
            }
            DevArenas::Q {
                reg,
                str,
                prd,
                rsc,
                ssc,
                psc,
            } => {
                let gpu_nn = self.nodes.len();
                let mut sc_buf = vec![0f32; gpu_nn];
                let mut unpack_scale =
                    |dev: &CudaSlice<f32>, dst: &mut [f32]| -> Result<(), String> {
                        st.memcpy_dtoh(&dev.slice(0..gpu_nn), &mut sc_buf)
                            .map_err(e)?;
                        for (d, &orig_n) in self.nodes.iter().enumerate() {
                            dst[orig_n as usize] = sc_buf[d];
                        }
                        Ok(())
                    };
                for p in 0..NP {
                    let Store::I16 { q, scale } = &mut s.regrets[p] else {
                        unreachable!()
                    };
                    download(st, &reg[p], &self.runs[p], q.as_mut_slice())?;
                    unpack_scale(&rsc[p], scale.as_mut_slice())?;
                    if include_strat {
                        let Store::U16 { q, scale } = &mut s.strat[p] else {
                            unreachable!()
                        };
                        download(st, &str[p], &self.runs[p], q.as_mut_slice())?;
                        unpack_scale(&ssc[p], scale.as_mut_slice())?;
                    }
                }
                if let Some(small) = &self.small {
                    small.download_river(st, s, include_strat)?;
                }
                if let (Some(pr), Some(ps)) = (prd, psc) {
                    let empty = || Box::new(std::array::from_fn(|p| Store::i16(ds[p], nn)));
                    let host = s.preds.get_or_insert_with(empty);
                    for p in 0..NP {
                        let Store::I16 { q, scale } = &mut host[p] else {
                            unreachable!()
                        };
                        download(st, &pr[p], &self.runs[p], q.as_mut_slice())?;
                        unpack_scale(&ps[p], scale.as_mut_slice())?;
                    }
                } else {
                    s.preds = None;
                }
            }
        }
        if let Some(f) = &self.folded {
            clusters::hand_over(s, &f.rivers, &f.turns, f.rivers_cache.as_ref());
        }
        s.algo = self.algo;
        s.iteration = self.iteration;
        s.regrets_ahead = self.regrets_ahead;
        s.locks_moved = self.locks_moved;
        Ok(())
    }
}

/// Entries moved at once between a device arena and the scattered parts of
/// the host's.
const STAGE: usize = 16 << 20;

/// Copies one player's device arena to its places in the full tree's arena.
fn download<T: DeviceRepr + Copy + Default>(
    stream: &Arc<CudaStream>,
    dev: &CudaSlice<T>,
    runs: &[Run],
    host: &mut [T],
) -> Result<(), String> {
    if let [r] = runs {
        // One piece (always so without suit isomorphism): straight across.
        return stream
            .memcpy_dtoh(
                &dev.slice(r.dev..r.dev + r.len),
                &mut host[r.host..r.host + r.len],
            )
            .map_err(e);
    }
    let total = runs.last().map_or(0, |r| r.dev + r.len);
    let mut stage = vec![T::default(); STAGE.min(total)];
    let mut at = 0;
    for from in (0..total).step_by(STAGE) {
        let to = (from + STAGE).min(total);
        stream
            .memcpy_dtoh(&dev.slice(from..to), &mut stage[..to - from])
            .map_err(e)?;
        while let Some(r) = runs.get(at).filter(|r| r.dev < to) {
            let (a, b) = (r.dev.max(from), (r.dev + r.len).min(to));
            host[r.host + a - r.dev..r.host + b - r.dev]
                .copy_from_slice(&stage[a - from..b - from]);
            if r.dev + r.len > to {
                break; // the rest of this run comes with the next piece
            }
            at += 1;
        }
    }
    Ok(())
}

/// The parts of a full arena that the device holds, in device order.
fn gather<T: Copy>(runs: &[Run], host: &[T]) -> Vec<T> {
    let mut v = Vec::with_capacity(runs.iter().map(|r| r.len).sum());
    for r in runs {
        v.extend_from_slice(&host[r.host..r.host + r.len]);
    }
    v
}

/// Uploads one player's arena, held in the full tree's layout.
fn upload_runs<T: DeviceRepr + ValidAsZeroBits + Copy>(
    stream: &Arc<CudaStream>,
    runs: &[Run],
    host: &[T],
) -> Result<CudaSlice<T>, String> {
    match runs {
        [r] => upload(stream, &host[r.host..r.host + r.len], 1),
        _ => upload(stream, &gather(runs, host), 1),
    }
}

/// A scale for each node of the card, from one for each of the tree's.
fn pack_scale(nodes: &[u32], src: &[f32]) -> Vec<f32> {
    nodes.iter().map(|&n| src[n as usize]).collect()
}

/// Device arenas: zeros, or uploaded from a CPU solver (converted to the
/// device storage when the modes differ).
fn upload_arenas(
    stream: &Arc<CudaStream>,
    spot: &MwSpot,
    layout: &Layout,
    runs: &[Vec<Run>; NP],
    storage: Storage,
    algo: Algorithm,
    start: Start,
) -> Result<DevArenas, String> {
    let ds = layout.data_size;
    let gpu_nn = layout.order.len();
    let pcfr = algo == Algorithm::PcfrPlus;
    // which: 0 regrets, 1 strategy sums, 2 predictions
    let source = |p: usize, which: usize| match which {
        0 => start.regrets(p),
        1 => start.sums(p),
        _ => start.preds(p),
    };
    match storage {
        Storage::F32 => {
            let arena = |p: usize, which: usize| -> Result<CudaSlice<f32>, String> {
                match source(p, which) {
                    None => upload::<f32>(stream, &[], ds[p] as usize),
                    Some(Store::F32(b)) => upload_runs(stream, &runs[p], b.as_slice()),
                    Some(store) => upload(stream, &decode(spot, layout, p, store), 1),
                }
            };
            let three = |which: usize| -> Result<[CudaSlice<f32>; NP], String> {
                Ok([arena(0, which)?, arena(1, which)?, arena(2, which)?])
            };
            Ok(DevArenas::F32 {
                reg: three(0)?,
                str: three(1)?,
                prd: if pcfr { Some(three(2)?) } else { None },
            })
        }
        Storage::Compressed => {
            let signed =
                |p: usize, which: usize| -> Result<(CudaSlice<i16>, CudaSlice<f32>), String> {
                    match source(p, which) {
                        None => Ok((
                            upload::<i16>(stream, &[], ds[p] as usize)?,
                            upload::<f32>(stream, &[], gpu_nn)?,
                        )),
                        Some(Store::I16 { q, scale }) => Ok((
                            upload_runs(stream, &runs[p], q.as_slice())?,
                            upload(stream, &pack_scale(&layout.nodes, scale.as_slice()), gpu_nn)?,
                        )),
                        Some(store) => {
                            let (q, sc) =
                                encode(spot, layout, p, store, 0i16, crate::store::encode_i16);
                            Ok((
                                upload(stream, &q, 1)?,
                                upload(stream, &pack_scale(&layout.nodes, &sc), gpu_nn)?,
                            ))
                        }
                    }
                };
            let unsigned = |p: usize| -> Result<(CudaSlice<u16>, CudaSlice<f32>), String> {
                match source(p, 1) {
                    None => Ok((
                        upload::<u16>(stream, &[], ds[p] as usize)?,
                        upload::<f32>(stream, &[], gpu_nn)?,
                    )),
                    Some(Store::U16 { q, scale }) => Ok((
                        upload_runs(stream, &runs[p], q.as_slice())?,
                        upload(stream, &pack_scale(&layout.nodes, scale.as_slice()), gpu_nn)?,
                    )),
                    Some(store) => {
                        let (q, sc) =
                            encode(spot, layout, p, store, 0u16, crate::store::encode_u16);
                        Ok((
                            upload(stream, &q, 1)?,
                            upload(stream, &pack_scale(&layout.nodes, &sc), gpu_nn)?,
                        ))
                    }
                }
            };
            let [r0, r1, r2] = [signed(0, 0)?, signed(1, 0)?, signed(2, 0)?];
            let [s0, s1, s2] = [unsigned(0)?, unsigned(1)?, unsigned(2)?];
            let (prd, psc) = if pcfr {
                let [p0, p1, p2] = [signed(0, 2)?, signed(1, 2)?, signed(2, 2)?];
                (Some([p0.0, p1.0, p2.0]), Some([p0.1, p1.1, p2.1]))
            } else {
                (None, None)
            };
            Ok(DevArenas::Q {
                reg: [r0.0, r1.0, r2.0],
                rsc: [r0.1, r1.1, r2.1],
                str: [s0.0, s1.0, s2.0],
                ssc: [s0.1, s1.1, s2.1],
                prd,
                psc,
            })
        }
    }
}

/// Device arenas of a solve in small numbers: zeros, or a CPU solver's
/// 16-bit ones.
fn upload_small(
    stream: &Arc<CudaStream>,
    spot: &MwSpot,
    layout: &Layout,
    runs: &[Vec<Run>; NP],
    river: RiverMode,
    start: Start,
) -> Result<(DevArenas, Small), String> {
    if start
        .solver
        .is_some_and(|s| s.storage != Storage::Compressed)
    {
        return Err("small numbers start from a 16-bit solve".into());
    }
    if !river.is_compact() {
        let algo = Algorithm::Dcfr;
        let arenas = upload_arenas(stream, spot, layout, runs, Storage::Compressed, algo, start)?;
        let small = Small {
            river,
            arenas: None,
            split: SplitRiver::default(),
        };
        return Ok((arenas, small));
    }
    let split = layout.split_river(spot);
    let gpu_nn = layout.order.len();
    let scale = |store: Option<&Store>| match store {
        Some(Store::I16 { scale, .. } | Store::U16 { scale, .. }) => {
            upload(stream, &pack_scale(&layout.nodes, scale.as_slice()), gpu_nn)
        }
        _ => upload(stream, &[], gpu_nn),
    };
    let early = |p: usize| &split.parts[0][p];
    let regrets = |p: usize| match start.regrets(p) {
        Some(Store::I16 { q, .. }) => upload_runs(stream, &early(p).runs, q.as_slice()),
        _ => upload::<i16>(stream, &[], early(p).len),
    };
    let sums = |p: usize| match start.sums(p) {
        Some(Store::U16 { q, .. }) => upload_runs(stream, &early(p).runs, q.as_slice()),
        _ => upload::<u16>(stream, &[], early(p).len),
    };
    let last = |which: usize, p: usize| -> Result<CudaSlice<u8>, String> {
        let part = &split.parts[1][p];
        let store = if which == 0 {
            start.regrets(p)
        } else {
            start.sums(p)
        };
        match store {
            None => upload::<u8>(stream, &[], part.len * river.river_bytes(which)),
            Some(store) => upload(stream, &pack_river(river, store, which, &part.runs)?, 1),
        }
    };
    let reg = |p: usize| scale(start.regrets(p));
    let strat = |p: usize| scale(start.sums(p));
    let arenas = DevArenas::Q {
        reg: [regrets(0)?, regrets(1)?, regrets(2)?],
        str: [sums(0)?, sums(1)?, sums(2)?],
        prd: None,
        rsc: [reg(0)?, reg(1)?, reg(2)?],
        ssc: [strat(0)?, strat(1)?, strat(2)?],
        psc: None,
    };
    let rivers = [
        [last(0, 0)?, last(0, 1)?, last(0, 2)?],
        [last(1, 0)?, last(1, 1)?, last(1, 2)?],
    ];
    let small = Small {
        river,
        arenas: Some(rivers),
        split,
    };
    Ok((arenas, small))
}

/// One player's river numbers of a 16-bit arena, as the device's river arena.
fn pack_river(
    river: RiverMode,
    store: &Store,
    which: usize,
    runs: &[Run],
) -> Result<Vec<u8>, String> {
    let (host, _) = small::numbers(store)?;
    let width = river.river_bytes(which);
    let mut out = vec![0u8; runs.iter().map(|r| r.len).sum::<usize>() * width];
    let mut rest = out.as_mut_slice();
    let mut pieces = Vec::with_capacity(runs.len());
    for r in runs {
        let (to, after) = rest.split_at_mut(r.len * width);
        pieces.push((&host[r.host..r.host + r.len], to));
        rest = after;
    }
    pieces
        .into_par_iter()
        .for_each(|(from, to)| river.encode(from, which, to));
    Ok(out)
}

/// `download` for a river arena.
fn unpack_river(
    stream: &Arc<CudaStream>,
    river: RiverMode,
    dev: &CudaSlice<u8>,
    which: usize,
    runs: &[Run],
    mut host: &mut [u16],
) -> Result<(), String> {
    let width = river.river_bytes(which);
    let total = runs.last().map_or(0, |r| r.dev + r.len);
    let mut stage = vec![0u8; STAGE.min(total * width)];
    // `host` is what lies past `done` in the full arena: runs come in order
    let (mut at, mut done) = (0, 0);
    for from in (0..total).step_by(STAGE / width) {
        let to = (from + STAGE / width).min(total);
        let bytes = &mut stage[..(to - from) * width];
        let view = dev.slice(from * width..to * width);
        stream.memcpy_dtoh(&view, bytes).map_err(e)?;
        let mut pieces = Vec::new();
        while let Some(r) = runs.get(at).filter(|r| r.dev < to) {
            let (a, b) = (r.dev.max(from), (r.dev + r.len).min(to));
            let start = r.host + a - r.dev;
            let (_, rest) = std::mem::take(&mut host).split_at_mut(start - done);
            let (piece, rest) = rest.split_at_mut(b - a);
            pieces.push((&bytes[(a - from) * width..(b - from) * width], piece));
            (host, done) = (rest, start + b - a);
            if r.dev + r.len > to {
                break; // the rest of this run comes with the next piece
            }
            at += 1;
        }
        pieces
            .into_par_iter()
            .for_each(|(from, to)| river.decode(from, which, to));
    }
    Ok(())
}

/// Every swept action node of player p: (node, offset in the full arena,
/// offset on the device, entries).
fn for_nodes(spot: &MwSpot, layout: &Layout, p: usize, mut f: impl FnMut(u32, u64, usize, usize)) {
    let nh = spot.hands[p].len();
    for (i, n) in spot.tree.nodes.iter().enumerate() {
        if n.kind == KIND_ACTION && n.player as usize == p && layout.swept(i) {
            f(
                i as u32,
                n.data_offset,
                layout.data_offset[i] as usize,
                n.num_children as usize * nh,
            );
        }
    }
}

/// One player's swept nodes as f32, in device order.
fn decode(spot: &MwSpot, layout: &Layout, p: usize, store: &Store) -> Vec<f32> {
    let total = layout.data_size[p] as usize;
    let mut out = vec![0f32; total];
    let mut rest = out.as_mut_slice();
    let mut pieces = Vec::new();
    for_nodes(spot, layout, p, |i, host, dev, k| {
        debug_assert_eq!(total - rest.len(), dev);
        let (dst, after) = std::mem::take(&mut rest).split_at_mut(k);
        pieces.push((i, host, dst));
        rest = after;
    });
    pieces
        .into_par_iter()
        .for_each(|(i, host, dst)| unsafe { store.read_f32(i, host, dst.len(), dst) });
    out
}

/// One player's swept nodes as 16-bit entries in device order, with the
/// scales by node.
fn encode<T: Copy>(
    spot: &MwSpot,
    layout: &Layout,
    p: usize,
    store: &Store,
    zero: T,
    enc: impl Fn(&[f32], &mut [T]) -> f32,
) -> (Vec<T>, Vec<f32>) {
    let mut q = vec![zero; layout.data_size[p] as usize];
    let mut sc = vec![0f32; spot.tree.nodes.len()];
    let mut buf = Vec::new();
    for_nodes(spot, layout, p, |i, host, dev, k| {
        buf.resize(k, 0f32);
        unsafe { store.read_f32(i, host, k, &mut buf) };
        sc[i as usize] = enc(&buf, &mut q[dev..dev + k]);
    });
    (q, sc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        multiway::{MwSpotConfig, MwTreeConfig},
        tree::parse_sizes,
    };

    /// PTX compiles (needs libnvrtc, not a device).
    #[cfg(feature = "gpu")]
    #[test]
    fn kernels_compile() {
        for source in [KERNELS, SMALL_KERNELS] {
            cudarc::nvrtc::compile_ptx_with_opts(
                source,
                cudarc::nvrtc::CompileOptions {
                    arch: Some("compute_86"),
                    ..Default::default()
                },
            )
            .expect("multiway kernels compile");
        }
    }

    const R0: &str = "AA,KK,QQ,JJ,TT,99,AK,AQ,KQ,QJ,JT,T9s,98s,87s,A5s";
    const R1: &str = "QQ-77,AQ,AJ,KQ,KJs,QJs,JTs,T9s,98s,A4s,A3s";
    const R2: &str = "AA-88,AK,AQ,AJs,KQs,KJs,QJs,JTs,65s,54s";

    fn spot(board: &str, stacks: [f64; 3], bets: &str, raises: &str, rake: f64) -> Arc<MwSpot> {
        let mut t = MwTreeConfig::uniform(
            30.0,
            stacks[0],
            &parse_sizes(bets).unwrap(),
            &parse_sizes(raises).unwrap(),
        );
        t.stacks = stacks;
        t.rake_pct = rake;
        t.rake_cap = if rake > 0.0 { 3.0 } else { 0.0 };
        let c = MwSpotConfig {
            board: board.into(),
            ranges: [R0, R1, R2].map(String::from),
            tree: t,
            seats: None,
        };
        Arc::new(MwSpot::new(c).unwrap())
    }

    /// A tournament spot: payouts and the stacks of players outside the hand.
    fn icm_spot(
        board: &str,
        stacks: [f64; 3],
        bets: &str,
        raises: &str,
        payouts: &[f64],
        others: &[f64],
    ) -> Arc<MwSpot> {
        let mut t = MwTreeConfig::uniform(
            30.0,
            stacks[0],
            &parse_sizes(bets).unwrap(),
            &parse_sizes(raises).unwrap(),
        );
        t.stacks = stacks;
        t.icm = Some(crate::icm::postflop::PostflopIcm {
            payouts: payouts.to_vec(),
            behind: None,
            others: others.to_vec(),
            field_groups: vec![],
            bounties: None,
        });
        let c = MwSpotConfig {
            board: board.into(),
            ranges: [R0, R1, R2].map(String::from),
            tree: t,
            seats: None,
        };
        Arc::new(MwSpot::new(c).unwrap())
    }

    /// The same spot in a progressive knockout: `heads` on the three players
    /// and the same on everyone else together.
    fn with_bounties(spot: &MwSpot, heads: [f64; 3]) -> Arc<MwSpot> {
        let mut c = spot.config.clone();
        c.tree.icm.as_mut().unwrap().bounties = Some(crate::icm::bounty::Bounties {
            start: 0.0,
            seats: heads.to_vec(),
            elsewhere: heads.iter().sum(),
            paid: 0.5,
        });
        Arc::new(MwSpot::new(c).unwrap())
    }

    /// `spot` with rake and a side game that is worth something else to each
    /// player: (winner's row, player) in bb.
    fn side_game_spot(board: &str, stacks: [f64; 3], bets: &str, raises: &str) -> Arc<MwSpot> {
        let mut c = spot(board, stacks, bets, raises, 0.05).config.clone();
        c.tree.side_gains = Some(vec![
            vec![12.0, -8.0, -4.0],
            vec![-2.0, 3.0, -1.0],
            vec![-10.0, 4.0, 20.0],
        ]);
        Arc::new(MwSpot::new(c).unwrap())
    }

    fn opts(storage: Storage, group: Option<usize>) -> MwGpuOptions {
        MwGpuOptions {
            storage: Some(storage),
            budget_bytes: None,
            max_cards_per_group: group,
            ..Default::default()
        }
    }

    /// Device exploitability equals the CPU's on the downloaded arenas.
    fn assert_eval_matches(g: &mut MwGpuSolver, label: &str) {
        let tol = 2e-4 * g.spot.tree.config.starting_pot;
        let (ev_g, gap_g) = g.exploitability().unwrap();
        let (ev_c, gap_c) = g.to_cpu().unwrap().exploitability();
        for p in 0..NP {
            assert!(
                (ev_g[p] - ev_c[p]).abs() < tol,
                "{label} ev p{p}: gpu {} cpu {}",
                ev_g[p],
                ev_c[p]
            );
            assert!(
                (gap_g[p] - gap_c[p]).abs() < tol,
                "{label} gap p{p}: gpu {} cpu {}",
                gap_g[p],
                gap_c[p]
            );
        }
    }

    /// A CPU solver with random strategy sums (regrets zero).
    fn random_strategies(sp: &Arc<MwSpot>, seed: u64) -> MwSolver {
        let mut c = MwSolver::new(sp.clone(), Storage::F32);
        c.use_isomorphism = false;
        let mut x = 0x9E37_79B9_7F4A_7C15u64 ^ seed;
        for p in 0..NP {
            let Store::F32(b) = &mut c.strat[p] else {
                unreachable!()
            };
            for v in b.as_mut_slice() {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *v = (x >> 40) as f32 / (1u64 << 24) as f32;
            }
        }
        c.iteration = 1; // (at 0 the card takes the arenas for empty)
        c
    }

    fn eval_cases() -> Vec<Arc<MwSpot>> {
        let final_table = icm_spot(
            "9h9d8c8s",
            [20.0, 60.0, 45.0],
            "75 a",
            "a",
            &[40.0, 25.0, 15.0, 10.0, 10.0],
            &[30.0, 50.0],
        );
        let bounties = with_bounties(&final_table, [12.0, 3.0, 6.0]);
        vec![
            spot("9h9d8c8s", [60.0; 3], "75", "100", 0.0),
            spot("Ks9d4c7h", [20.0, 120.0, 60.0], "50 a", "a", 0.05),
            spot("Ks9d4c7h2s", [100.0; 3], "50 100", "100", 0.0),
            spot("QsQd3c3h", [100.0; 3], "33 a", "a", 0.05),
            // ICM: the opponents' order matters (busts, side pots, folds).
            icm_spot(
                "Ks9d4c7h2s",
                [25.0, 140.0, 60.0],
                "50 a",
                "a",
                &[50.0, 30.0, 20.0],
                &[],
            ),
            final_table,
            bounties,
            side_game_spot("Ks9d4c7h2s", [25.0, 140.0, 60.0], "50 a", "a"),
            side_game_spot("9h9d8c8s", [60.0; 3], "75", "100"),
        ]
    }

    /// Terminal and traversal math alone: random strategy sums, then BR and
    /// EV values on both engines (no CFR dynamics involved), for every
    /// storage and with the river cards swept in groups.
    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_eval_matches_cpu_random_strategies() {
        for (ci, sp) in eval_cases().into_iter().enumerate() {
            let c = random_strategies(&sp, ci as u64);
            let (ev_c, gap_c) = c.exploitability();
            let tol = 2e-4 * sp.tree.config.starting_pot;
            let mut g = MwGpuSolver::from_solver_with(&c, &opts(Storage::F32, None)).unwrap();
            let (ev_g, gap_g) = g.exploitability().unwrap();
            for p in 0..NP {
                assert!(
                    (ev_g[p] - ev_c[p]).abs() < tol,
                    "case {ci} ev p{p}: gpu {} cpu {}",
                    ev_g[p],
                    ev_c[p]
                );
                assert!(
                    (gap_g[p] - gap_c[p]).abs() < tol,
                    "case {ci} gap p{p}: gpu {} cpu {}",
                    gap_g[p],
                    gap_c[p]
                );
            }
            for (storage, group) in [
                (Storage::F32, Some(5)),
                (Storage::Compressed, None),
                (Storage::Compressed, Some(3)),
            ] {
                let mut g = MwGpuSolver::from_solver_with(&c, &opts(storage, group)).unwrap();
                let label = format!("case {ci} {storage:?} groups {}", g.num_groups());
                assert_eval_matches(&mut g, &label);
            }
        }
    }

    /// Two runs of a spot got about as far, in percent of the pot. Different
    /// rounding has them drift apart where regrets are exactly zero, so no more
    /// than that can be asked: a hundred CPU runs of `gpu_matches_cpu_icm_turn`
    /// with weights that differ by a hundred thousandth end between 0.68 and
    /// 1.17%.
    fn assert_as_far(a: f64, b: f64, what: &str) {
        assert!(
            a < 2.5 * b + 0.05 && b < 2.5 * a + 0.05,
            "{what}: {a}% and {b}% of the pot"
        );
    }

    /// Every decision of a spot: its place in the tree, the node, and the cards
    /// that come on the way to it.
    fn decisions(sp: &MwSpot) -> Vec<(u32, &MwNode, u64)> {
        let (mut found, mut open) = (Vec::new(), vec![(0u32, 0u64)]);
        while let Some((i, dealt)) = open.pop() {
            let n = &sp.tree.nodes[i as usize];
            if n.kind == KIND_ACTION {
                found.push((i, n, dealt));
                open.extend((0..n.num_children as usize).map(|a| (sp.tree.child(n, a), dealt)));
            } else if n.kind == KIND_CHANCE {
                let next = (0..52).filter(|&c| sp.tree.child(n, c) != SENTINEL);
                open.extend(next.map(|c| (sp.tree.child(n, c), dealt | 1 << c)));
            }
        }
        found
    }

    /// What each player learns in a round: from the same regrets and strategy
    /// sums the device ends where the CPU does, in every way it holds them. One
    /// player learns at a time: what he learned may come out a hair above zero
    /// on one and a hair below on the other, and those after him would then
    /// meet another play.
    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_rounds_match_the_cpu() {
        for (ci, sp) in eval_cases().into_iter().enumerate() {
            let mut start = random_strategies(&sp, 100 + ci as u64);
            let mut x = 0x2545_F491_4F6C_DD1Du64 ^ ci as u64;
            for p in 0..NP {
                let Store::F32(b) = &mut start.regrets[p] else {
                    unreachable!()
                };
                for v in b.as_mut_slice() {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    // (far from zero, and small beside what a round adds)
                    let size = 15.0 + 15.0 * (x >> 40) as f32 / (1u64 << 24) as f32;
                    *v = if x & 1 == 0 { size } else { -size };
                }
            }
            start.iteration = 20;
            let in_bits_16 = small_opts(RiverMode::Exact16, None);
            for (storage, options) in [
                (Storage::F32, opts(Storage::F32, None)),
                (Storage::F32, opts(Storage::F32, Some(4))),
                (Storage::Compressed, opts(Storage::Compressed, None)),
                (Storage::Compressed, in_bits_16),
            ] {
                let options = MwGpuOptions {
                    no_isomorphism: true,
                    ..options
                };
                let start = held_in(&start, storage);
                let mut far = [[0.0f32; 2]; NP];
                let mut label = String::new();
                for p in 0..NP {
                    let mut g = MwGpuSolver::from_solver_with(&start, &options).unwrap();
                    g.learn(p).unwrap();
                    let there = g.to_cpu().unwrap();
                    label = format!("case {ci}: {}", g.describe());
                    drop(g);
                    let mut here = held_in(&start, storage);
                    here.learn(p);
                    far[p] = apart_by(&here, &there, p, 1e-3, &label);
                }
                println!("{label}: regrets and sums of each player apart by {far:?}");
            }
        }
    }

    /// The same solve once more, with its numbers held in `storage`.
    fn held_in(from: &MwSolver, storage: Storage) -> MwSolver {
        let mut to = MwSolver::new(from.spot.clone(), storage);
        to.use_isomorphism = from.use_isomorphism;
        to.iteration = from.iteration;
        for (at, n, _) in decisions(&from.spot) {
            let p = n.player as usize;
            let mut v = vec![0.0; n.num_children as usize * from.spot.hands[p].len()];
            let (len, off) = (v.len(), n.data_offset);
            let regrets = (&from.regrets[p], &to.regrets[p]);
            for (from, to) in [regrets, (&from.strat[p], &to.strat[p])] {
                // SAFETY: nobody else has these two solvers.
                unsafe {
                    from.read_f32(at, off, len, &mut v);
                    to.write_f32(at, off, len, &v);
                }
            }
        }
        to
    }

    /// How far the regrets and the sums of player p are apart in two solves,
    /// each at most and as a share of its decision's largest. Only rounding may
    /// part them (`limit`): 16-bit numbers and small differences of large values
    /// leave some 1e-4, and what computes something else 0.1 and more. (A
    /// decision that is hardly ever reached is measured by the others: the 16-bit
    /// reach of a hand that comes there once in a million times is right to 3%.)
    fn apart_by(x: &MwSolver, y: &MwSolver, p: usize, limit: f32, label: &str) -> [f32; 2] {
        let hands = &x.spot.hands[p];
        let mut far = [0.0f32; 2];
        let nodes = decisions(&x.spot);
        let nodes = nodes.iter().filter(|(_, n, _)| n.player as usize == p);
        let mut least = [0.0f32; 2];
        for (at, n, _) in nodes.clone() {
            let mut u = vec![0.0; n.num_children as usize * hands.len()];
            for (least, x) in least.iter_mut().zip([&x.regrets[p], &x.strat[p]]) {
                // SAFETY: nobody else has this solver.
                unsafe { x.read_f32(*at, n.data_offset, u.len(), &mut u) };
                *least = u.iter().fold(*least, |m, v| m.max(v.abs() * 1e-5));
            }
        }
        for &(at, n, dealt) in nodes {
            let len = n.num_children as usize * hands.len();
            let (mut u, mut v) = (vec![0.0; len], vec![0.0; len]);
            let regrets = (&x.regrets[p], &y.regrets[p]);
            let both = [regrets, (&x.strat[p], &y.strat[p])].into_iter().zip(least);
            for (far, ((x, y), least)) in far.iter_mut().zip(both) {
                // SAFETY: nobody else has these two solvers.
                unsafe {
                    x.read_f32(at, n.data_offset, len, &mut u);
                    y.read_f32(at, n.data_offset, len, &mut v);
                }
                // (what a hand with a card of the board learns is never used, but
                // the device rounds to a share of the largest number of all)
                let used = |i: usize| hands[i % hands.len()].mask & dealt == 0;
                let pairs = u.iter().zip(&v).enumerate().filter(|(i, _)| used(*i));
                let scale = v.iter().fold(least, |m, t| m.max(t.abs()));
                let most = pairs.clone().fold(scale, |m, (_, (s, _))| m.max(s.abs()));
                for (i, (s, t)) in pairs {
                    let apart = (s - t).abs() / most;
                    assert!(
                        apart <= limit,
                        "{label}: p{p} has {t} for {s} at {i} of node {at}, where {most} is the most"
                    );
                    *far = far.max(apart);
                }
            }
        }
        far
    }

    /// The quick kernels of ends.cu give the same values as those they stand in
    /// for: on narrow ranges and on wide ones,
    /// with full reaches and with thinned ones. Compared is what each player
    /// learns alone from the same start: after more than that two solves are
    /// apart anyway, because sums that come in another order decide which regrets
    /// are above zero.
    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_kernels_that_stand_in_agree() {
        let mut cases = eval_cases();
        let mut wide = spot("Ks9d4c7h", [20.0, 60.0, 40.0], "50 a", "a", 0.05)
            .config
            .clone();
        let most = "22+,A2s+,A2o+,K2s+,K2o+,Q2s+,Q2o+,J2s+,J2o+,T2s+,T2o+,92s+,82s+,72s+,62s+";
        let many = "22+,A2s+,A2o+,K2s+,K6o+,Q2s+,Q8o+,J6s+,T6s+,96s+";
        wide.ranges = [many, most, R1].map(String::from);
        cases.push(Arc::new(MwSpot::new(wide).unwrap()));
        for (ci, sp) in cases.into_iter().enumerate() {
            let full = random_strategies(&sp, 100 + ci as u64);
            let options = opts(Storage::F32, None);
            let mut g = MwGpuSolver::from_solver_with(&full, &options).unwrap();
            (0..3).for_each(|_| g.iterate().unwrap());
            let thinned = g.to_cpu().unwrap();
            drop(g);
            let starts = [(&full, "full"), (&thinned, "thinned")];
            for (start, reaches, p) in (0..NP).flat_map(|p| starts.map(|(s, r)| (s, r, p))) {
                let ways = [(false, ShowLayout::Lean), (true, ShowLayout::Table)];
                let [(usual, x), (other, y)] = ways.map(|(own, layout)| {
                    let mut g = MwGpuSolver::from_solver_with(start, &options).unwrap();
                    (g.f_up_fold, g.fold_shared) = fold_kernel(&g._module, own).unwrap();
                    let kernel = layout.kernel(&g._module, &g.max_sorted);
                    (g.f_up_show, g.show_layout) = (kernel.unwrap(), layout);
                    let (best, average) = g.root_values_all().unwrap();
                    let values = best.into_iter().chain(average).flatten();
                    g.learn(p).unwrap();
                    (values.collect::<Vec<f32>>(), g.to_cpu().unwrap())
                });
                let (mut far, mut most) = (0.0f32, 0.0f32);
                for (x, y) in usual.iter().zip(&other) {
                    far = far.max((x - y).abs());
                    most = most.max(x.abs());
                }
                // (a regret is the small difference of values that are rounded)
                let (apart, at) = regrets_apart(&x, &y, 1e-6 * most);
                let label = format!("case {ci}, {reaches}, p{p}: {far:e} off, of {most:e}");
                println!("{label}; regrets {apart:e}, {at}");
                assert!(most > 0.0 && far <= 2e-6 * most, "{label}");
                assert!(apart <= 1e-4, "{label}: {at}");
            }
        }
    }

    /// Iterations: for each storage and grouping, the device's
    /// exploitability matches the CPU's on its arenas, before and after
    /// further iterations (reach refresh after an evaluation), and the run
    /// tracks the CPU solver's convergence.
    fn check(sp: Arc<MwSpot>, algo: Algorithm, iters: u32) {
        let mut c = MwSolver::new(sp.clone(), Storage::F32);
        c.algo = algo;
        c.use_isomorphism = false;
        for _ in 0..iters {
            c.iterate();
        }
        let e_c = c.progress(0.0).exploit_pct_pot;
        for (storage, group) in [
            (Storage::F32, None),
            (Storage::F32, Some(4)),
            (Storage::Compressed, None),
            (Storage::Compressed, Some(4)),
        ] {
            let mut g = MwGpuSolver::with_options(sp.clone(), algo, &opts(storage, group)).unwrap();
            let label = format!("{algo:?} {storage:?} groups {}", g.num_groups());
            for _ in 0..iters {
                g.iterate().unwrap();
            }
            assert_eval_matches(&mut g, &label);
            let e_g = g.progress(0.0).unwrap().exploit_pct_pot;
            println!("{label}: gpu {e_g:.4}% cpu {e_c:.4}% after {iters}");
            assert_as_far(e_g, e_c, &format!("{label}: gpu and cpu"));
            g.iterate().unwrap();
            assert_eval_matches(&mut g, &format!("{label} after eval"));
        }
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_matches_cpu_river() {
        check(
            spot("Ks9d4c7h2s", [100.0; 3], "50 100", "100", 0.0),
            Algorithm::Dcfr,
            30,
        );
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_matches_cpu_turn_side_pots_rake() {
        check(
            spot("Ks9d4c7h", [20.0, 120.0, 60.0], "50 a", "a", 0.05),
            Algorithm::Dcfr,
            30,
        );
    }

    /// The players have different sizes, one of them no bets at all.
    fn menu_per_seat() -> Arc<MwSpot> {
        let mut c = spot("Ks9d4c7h", [60.0; 3], "50", "a", 0.0).config.clone();
        for street in &mut c.tree.sizing[1] {
            street.bet = parse_sizes("33 100").unwrap();
            street.raise = parse_sizes("3x").unwrap();
        }
        for street in &mut c.tree.sizing[2] {
            street.bet = Vec::new();
        }
        assert!(c.tree.shared_sizing().is_none());
        Arc::new(MwSpot::new(c).unwrap())
    }

    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_matches_cpu_menu_per_seat() {
        check(menu_per_seat(), Algorithm::Dcfr, 8);
    }

    /// The memory figures follow each player's own sizes (no card needed).
    #[test]
    fn estimates_follow_the_sizes_of_each_seat() {
        let of = |sp: &MwSpot| estimate_with_small(sp, Algorithm::Dcfr);
        let apart = menu_per_seat();
        let mut c = apart.config.clone();
        c.tree.sizing[1][2].bet.pop();
        let fewer = MwSpot::new(c).unwrap();
        let (a, b) = (of(&apart), of(&fewer));
        assert!(b.0 > 0 && b.2 > 0);
        assert!(b.0 < a.0, "{b:?} against {a:?}");
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_matches_cpu_icm_turn() {
        check(
            icm_spot(
                "Ks9d4c7h",
                [20.0, 120.0, 60.0],
                "50 a",
                "a",
                &[50.0, 30.0, 20.0],
                &[35.0],
            ),
            Algorithm::Dcfr,
            30,
        );
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_matches_cpu_side_game_turn() {
        check(
            side_game_spot("Ks9d4c7h", [20.0, 120.0, 60.0], "50 a", "a"),
            Algorithm::Dcfr,
            30,
        );
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_matches_cpu_turn_pcfr() {
        check(
            spot("Ks9d4c7h", [90.0; 3], "66", "a", 0.0),
            Algorithm::PcfrPlus,
            30,
        );
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_matches_cpu_paired_turn() {
        check(
            spot("9h9d8c8s", [60.0; 3], "75", "100", 0.0),
            Algorithm::Dcfr,
            30,
        );
    }

    /// How far the regrets of two f32 solvers are apart at most, as a share of
    /// the decision's largest regret, or of `floor` where that is larger. And where.
    fn regrets_apart(x: &MwSolver, y: &MwSolver, floor: f32) -> (f32, String) {
        let mut worst = (0.0, String::new());
        for p in 0..NP {
            let (Store::F32(u), Store::F32(v)) = (&x.regrets[p], &y.regrets[p]) else {
                unreachable!()
            };
            let nh = x.spot.hands[p].len();
            let nodes = x.spot.tree.nodes.iter();
            for n in nodes.filter(|n| n.kind == KIND_ACTION && n.player as usize == p) {
                let from = n.data_offset as usize;
                let r = from..from + n.num_children as usize * nh;
                let (u, v) = (&u.as_slice()[r.clone()], &v.as_slice()[r]);
                let scale = u.iter().fold(floor, |m, x| m.max(x.abs()));
                for (s, t) in u.iter().zip(v) {
                    let apart = (s - t).abs() / scale;
                    if apart > worst.0 || apart.is_nan() {
                        let at = format!("p{p} regret {s} vs {t} (node scale {scale})");
                        worst = (apart, at);
                    }
                    if apart.is_nan() {
                        return worst;
                    }
                }
            }
        }
        worst
    }

    /// Every regret of two f32 solvers agrees to rounding.
    fn assert_regrets_match(x: &MwSolver, y: &MwSolver, floor: f32, label: &str) {
        let (apart, at) = regrets_apart(x, y, floor);
        assert!(apart <= 1e-4, "{label}: {at}");
    }

    /// Boards whose suits can be swapped: two suits off the board, a pair's
    /// two suits, two pairs, trips, one-suit boards, and a flop.
    const TWIN_BOARDS: [(&str, usize); 6] = [
        ("Ks9s4s7s", 6),
        ("Ks9s4c7s", 2),
        ("9h9d8c8s", 4),
        ("9h9d4c4s2h", 2),
        ("9h9d9c4s", 6),
        ("Ks9s4c", 2),
    ];

    /// Suit isomorphism is only a shortcut: the first iteration's regrets
    /// equal the full tree's, on the branches swept and on the twins,
    /// and the accuracy the device reports is the one a sweep of every
    /// branch finds, for every storage and grouping.
    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_isomorphism_matches_full_tree() {
        for (board, swaps) in TWIN_BOARDS {
            let sp = spot(board, [60.0; 3], "50", "a", 0.05);
            assert_eq!(sp.suit_perms.len(), swaps, "{board}");
            let full = MwGpuOptions {
                no_isomorphism: true,
                ..opts(Storage::F32, None)
            };
            let mut a = MwGpuSolver::with_options(sp.clone(), Algorithm::Dcfr, &full).unwrap();
            a.iterate().unwrap();
            // The full tree with every twin branch replaced by a copy of the
            // one that stands for it: what the merged sweep must reproduce.
            let every = a.to_cpu().unwrap();
            let mut copied = a.to_cpu().unwrap();
            copied.use_isomorphism = true;
            copied.mark_sym_dirty();
            copied.ensure_symmetric();
            // The full tree itself treats twins alike only to rounding: the
            // two branches add the same numbers in another order, and at
            // decisions hardly ever reached little else is left of a regret.
            assert_regrets_match(&every, &copied, 1e-2, board);
            for group in [None, Some(4)] {
                let o = opts(Storage::F32, group);
                let mut b = MwGpuSolver::with_options(sp.clone(), Algorithm::Dcfr, &o).unwrap();
                assert!(b.device_bytes() <= a.device_bytes());
                b.iterate().unwrap();
                let mut y = b.to_cpu().unwrap();
                y.ensure_symmetric();
                assert_regrets_match(&copied, &y, 1e-3, board);
            }
            for _ in 1..40 {
                a.iterate().unwrap();
            }
            let ea = a.progress(0.0).unwrap().exploit_pct_pot;
            for (storage, group) in [(Storage::F32, None), (Storage::Compressed, Some(4))] {
                let o = opts(storage, group);
                let mut b = MwGpuSolver::with_options(sp.clone(), Algorithm::Dcfr, &o).unwrap();
                for _ in 0..40 {
                    b.iterate().unwrap();
                }
                let label = format!("{board} {storage:?} groups {}", b.num_groups());
                let (ev, gap) = b.exploitability().unwrap();
                let mut c = b.to_cpu().unwrap();
                c.ensure_symmetric();
                c.use_isomorphism = false;
                let mut c = MwGpuSolver::from_solver_with(&c, &opts(storage, None)).unwrap();
                assert!(c.twins.is_none());
                let (ev_c, gap_c) = c.exploitability().unwrap();
                for p in 0..NP {
                    let tol = 2e-4 * sp.tree.config.starting_pot;
                    assert!((ev[p] - ev_c[p]).abs() < tol, "{label} ev p{p}");
                    assert!((gap[p] - gap_c[p]).abs() < tol, "{label} gap p{p}");
                }
                let eb = b.progress(0.0).unwrap().exploit_pct_pot;
                println!("{label}: {eb:.4}% pot, full tree {ea:.4}%");
                // How far a run got by now is chance: a hundred on the CPU with
                // weights that differ by a hundred thousandth end between 0.10
                // and 0.39% on the first of these boards.
                assert!(eb < 1.5, "{label}: {eb}% vs full tree {ea}%");
            }
        }
    }

    /// Without a device: what is swept, and where it lies in the full arena.
    #[test]
    fn plan_leaves_out_suit_twins() {
        for (board, swaps) in TWIN_BOARDS.into_iter().chain([("Ks9d4c", 1)]) {
            let sp = spot(board, [60.0; 3], "50", "a", 0.0);
            assert_eq!(sp.suit_perms.len(), swaps, "{board}");
            let full = Layout::build(&sp, false, None).unwrap();
            let layout = Layout::build(&sp, true, None).unwrap();
            assert_eq!(full.data_size, sp.tree.data_size);
            assert_eq!(full.order.len(), sp.tree.nodes.len());
            assert_eq!(full.runs(&sp).map(|r| r.len()), [1; NP]);
            let whole = swaps == 1 || sp.board.len() == 5;
            assert_eq!(layout.twins.is_none(), whole);
            assert_eq!(layout.order.len() == sp.tree.nodes.len(), whole);
            for (n, node) in sp.tree.nodes.iter().enumerate() {
                assert!(!full.twins.is_some() && full.data_offset[n] == node.data_offset);
                if node.kind != KIND_CHANCE || !layout.swept(n) {
                    continue;
                }
                for c in 0..52usize {
                    let at = node.children_start as usize + c;
                    let own = sp.tree.children[at];
                    let read = layout.children(&sp)[at];
                    assert_eq!(own == SENTINEL, read == SENTINEL);
                    if own == SENTINEL {
                        continue;
                    }
                    assert!(layout.swept(read as usize), "{board}: {c} reads a gap");
                    let k = layout.twins.as_ref().map_or(0, |t| t.perm[at] as usize);
                    let twin = crate::cards::permute_card(c as u8, &sp.suit_perms[k]);
                    let path = |n: u32| full.dealt[n as usize].cards;
                    let last = layout.dealt[n].len as usize;
                    assert_eq!(path(read)[last], twin);
                    assert_eq!(path(read)[..last], path(own)[..last]);
                    assert_eq!(k == 0, own == read);
                }
            }
            // Host arenas squeeze onto the device and back into place.
            let runs = layout.runs(&sp);
            for p in 0..NP {
                let host: Vec<u32> = (0..sp.tree.data_size[p] as u32).collect();
                let dev = gather(&runs[p], &host);
                assert_eq!(dev.len() as u64, layout.data_size[p]);
                for_nodes(&sp, &layout, p, |_, h, d, k| {
                    assert_eq!(dev[d..d + k], host[h as usize..h as usize + k]);
                });
            }
            let (all, swept) = (sp.tree.nodes.len(), layout.order.len());
            println!("{board}: {swept} of {all} nodes, {} runs", runs[0].len());
        }
    }

    /// Without a device: the card's own numbering (swept nodes only) says of
    /// every node, child and work list what the tree says.
    #[test]
    fn plan_numbers_only_swept_nodes() {
        let similar = Some(Clusters {
            turns: 8,
            rivers: 6,
        });
        for (board, clusters) in [
            ("Ks9s4c7s", None),
            ("Ks9d4c7h", None),
            ("9h9d4c4s2h", None),
            ("Ks9s4c", None),
            ("Ks9s4c", similar),
        ] {
            let sp = spot(board, [60.0, 45.0, 60.0], "50", "a", 0.05);
            let tree = &sp.tree;
            let layout = Layout::build(&sp, true, clusters).unwrap();
            assert!(layout.nodes.iter().all(|&n| layout.swept(n as usize)));
            assert_eq!(layout.nodes.len(), layout.order.len());
            let term = terminals(&sp, &layout);
            let (class, river) = (term.node_class.clone(), term.node_river.clone());
            let groups: Vec<Vec<u8>> = (layout.cards_present().chunks(9))
                .map(|c| c.to_vec())
                .collect();
            let plan = Plan::build(&sp, &layout, term, &groups).unwrap();
            let back = |d: u32| match d {
                SENTINEL => SENTINEL,
                d => layout.nodes[d as usize],
            };
            let (mut at, mut deals) = (0, Vec::new());
            for (d, &n) in layout.nodes.iter().enumerate() {
                let n = n as usize;
                let node = &tree.nodes[n];
                assert_eq!(plan.node_class[d], class[n]);
                assert_eq!(plan.node_river[d], river[n]);
                if node.kind == KIND_ACTION {
                    assert_eq!(plan.node_player[d], node.player as i32);
                    assert_eq!(plan.node_na[d], node.num_children as i32);
                    assert_eq!(plan.node_off[d], layout.data_offset[n]);
                }
                let (own, len) = (node.children_start as usize, children_of(node));
                let on_card = plan.node_cs[d] as usize;
                for (own, at) in (own..own + len).zip(on_card..) {
                    let child = layout.children(&sp)[own];
                    assert_eq!(back(plan.children[at]), child, "{board}");
                    if let Some(t) = &layout.twins {
                        assert_eq!(plan.twins_perm.as_ref().unwrap()[at], t.perm[own]);
                    }
                    if let Some(f) = &layout.folded {
                        assert_eq!(plan.child_count.as_ref().unwrap()[at], f.count[own]);
                    }
                    let real = tree.children[own];
                    if node.kind == KIND_CHANCE && real == child && child != SENTINEL {
                        deals.push((n as u32, child));
                    }
                }
                at += len;
            }
            assert_eq!((plan.children.len(), layout.num_children), (at, at));
            let ends = plan.edge_par.iter().zip(&plan.edge_chi);
            let mut edges: Vec<_> = ends.map(|(&a, &b)| (back(a), back(b))).collect();
            edges.sort_unstable();
            deals.sort_unstable();
            assert_eq!(edges, deals, "{board}");
            let lists = [&plan.action, &plan.chance, &plan.fold, &plan.show];
            let mut all: Vec<u32> = lists.into_iter().flatten().copied().collect();
            all.sort_unstable();
            assert!(all.into_iter().eq(0..layout.nodes.len() as u32), "{board}");
        }
    }

    /// Grouped sweeps do the same arithmetic as resident ones: first-iteration
    /// regrets agree to rounding (later iterations drift apart chaotically,
    /// like GPU and CPU runs, where regrets sit at exactly zero), and both
    /// runs converge alike.
    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_groups_match_resident() {
        let sp = spot("Ks9d4c7h", [90.0; 3], "66", "a", 0.0);
        let mut a =
            MwGpuSolver::with_options(sp.clone(), Algorithm::Dcfr, &opts(Storage::F32, None))
                .unwrap();
        let mut b =
            MwGpuSolver::with_options(sp.clone(), Algorithm::Dcfr, &opts(Storage::F32, Some(3)))
                .unwrap();
        assert!(a.num_groups() == 1 && b.num_groups() > 1);
        a.iterate().unwrap();
        b.iterate().unwrap();
        assert_regrets_match(&a.to_cpu().unwrap(), &b.to_cpu().unwrap(), 1e-3, "groups");
        for _ in 1..150 {
            a.iterate().unwrap();
            b.iterate().unwrap();
        }
        let ea = a.progress(0.0).unwrap().exploit_pct_pot;
        let eb = b.progress(0.0).unwrap().exploit_pct_pot;
        assert_as_far(ea, eb, "resident and grouped");
    }

    /// STOP leaves a long round at the next card group, and an accuracy check
    /// too. The solve can go on after either as if nothing had happened.
    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_long_rounds_can_be_left() {
        let sp = spot("Ks9d4c7h", [90.0; 3], "66", "a", 0.0);
        for (storage, group) in [(Storage::F32, None), (Storage::Compressed, Some(3))] {
            let options = opts(storage, group);
            let new = || MwGpuSolver::with_options(sp.clone(), Algorithm::Dcfr, &options).unwrap();
            let (mut plain, mut left) = (new(), new());
            let parts = NP * left.parts();
            assert_eq!(parts > NP, group.is_some());
            for round in 0..150 {
                plain.iterate().unwrap();
                // these rounds are over in no time: have them count as long
                left.round_secs = f64::INFINITY;
                if round % 10 == 1 {
                    let (after, asked) = (round / 10 % parts, std::cell::Cell::new(0));
                    let quit = || asked.replace(asked.get() + 1) == after;
                    assert!(!left.iterate_until(&quit).unwrap());
                    assert_eq!((asked.get(), left.iteration), (after + 1, round as u32));
                    assert!(left.progress_until(0.0, Some(&|| true)).unwrap().is_none());
                }
                assert!(left.iterate_until(&|| false).unwrap());
            }
            assert_eq!(left.iteration, plain.iteration);
            let a = plain.progress(0.0).unwrap().exploit_pct_pot;
            let b = left.progress(0.0).unwrap().exploit_pct_pot;
            assert_as_far(a, b, "plain and left at times");
            // a short round is played to its end
            left.round_secs = 0.0;
            assert!(left.iterate_until(&|| true).unwrap());
        }
    }

    /// Compressed arenas move between host and device unchanged.
    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_compressed_round_trip() {
        // The second board is held without the twins' branches.
        for board in ["Ks9d4c7h", "Ks9s4c7s"] {
            let sp = spot(board, [90.0; 3], "66", "a", 0.0);
            let mut c = MwSolver::new(sp.clone(), Storage::Compressed);
            c.algo = Algorithm::PcfrPlus;
            for _ in 0..5 {
                c.iterate();
            }
            c.ensure_symmetric();
            let g = MwGpuSolver::from_solver_with(&c, &opts(Storage::Compressed, Some(6))).unwrap();
            let mut d = g.to_cpu().unwrap();
            d.ensure_symmetric();
            let same = |x: &Store, y: &Store| match (x, y) {
                (Store::I16 { q: a, scale: s }, Store::I16 { q: b, scale: t }) => {
                    a.as_slice() == b.as_slice() && s.as_slice() == t.as_slice()
                }
                (Store::U16 { q: a, scale: s }, Store::U16 { q: b, scale: t }) => {
                    a.as_slice() == b.as_slice() && s.as_slice() == t.as_slice()
                }
                _ => false,
            };
            for p in 0..NP {
                assert!(same(&c.regrets[p], &d.regrets[p]), "{board} regrets p{p}");
                assert!(same(&c.strat[p], &d.strat[p]), "{board} strat p{p}");
                assert!(
                    same(&c.preds.as_ref().unwrap()[p], &d.preds.as_ref().unwrap()[p]),
                    "{board} preds p{p}"
                );
            }
        }
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_turn_converges() {
        let s = spot("Ks9d4c7h", [90.0; 3], "66", "a", 0.0);
        for (storage, group) in [(Storage::F32, None), (Storage::Compressed, Some(5))] {
            let mut g =
                MwGpuSolver::with_options(s.clone(), Algorithm::Dcfr, &opts(storage, group))
                    .unwrap();
            for _ in 0..150 {
                g.iterate().unwrap();
            }
            let e = g.progress(0.0).unwrap().exploit_pct_pot;
            assert!(e < 1.0, "{storage:?}: gpu turn exploitability {e}% pot");
        }
    }

    /// A small flop: turn cards swept in groups on compressed arenas, the
    /// layout big trees use.
    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_flop_grouped_compressed() {
        let sp = spot("Ks9d4c", [60.0; 3], "50", "a", 0.0);
        let mut g = MwGpuSolver::with_options(
            sp.clone(),
            Algorithm::Dcfr,
            &opts(Storage::Compressed, Some(8)),
        )
        .unwrap();
        println!("{}", g.describe());
        assert!(g.num_groups() > 1);
        for _ in 0..40 {
            g.iterate().unwrap();
        }
        assert_eval_matches(&mut g, "flop");
        let e = g.progress(0.0).unwrap().exploit_pct_pot;
        println!("flop after 40: {e:.3}% pot");
        assert!(e < 5.0, "flop exploitability {e}% pot");
    }

    /// A copy for Browse fills the arenas the solver has, over what an earlier
    /// one left there, and says the same as a copy into a new solver.
    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_copies_into_the_arenas_there_are() {
        let numbers = |s: &MwSolver| -> Vec<Vec<f32>> {
            let mut all = Vec::new();
            for (i, n) in s.spot.tree.nodes.iter().enumerate() {
                let p = n.player as usize;
                if n.kind != KIND_ACTION {
                    continue;
                }
                let preds = s.preds.iter().map(|stores| &stores[p]);
                for store in [&s.regrets[p], &s.strat[p]].into_iter().chain(preds) {
                    let mut block = vec![0.0; n.num_children as usize * s.spot.hands[p].len()];
                    // SAFETY: a node's own block, and nothing writes meanwhile.
                    unsafe { store.read_f32(i as u32, n.data_offset, block.len(), &mut block) };
                    all.push(block);
                }
            }
            all
        };
        let place = |s: &MwSolver| match &s.regrets[0] {
            Store::F32(b) => b.as_slice().as_ptr() as usize,
            Store::I16 { q, .. } => q.as_slice().as_ptr() as usize,
            Store::U16 { .. } => unreachable!(),
        };
        // suits that can be swapped, so that the card leaves branches out
        let sp = spot("Ks9s4c7s", [60.0; 3], "50", "a", 0.05);
        for (storage, algo) in [
            (Storage::F32, Algorithm::Dcfr),
            (Storage::Compressed, Algorithm::Dcfr),
            (Storage::Compressed, Algorithm::PcfrPlus),
        ] {
            let options = opts(storage, None);
            let mut g = MwGpuSolver::with_options(sp.clone(), algo, &options).unwrap();
            // 16-bit at first, as the app builds every solve
            let mut host = MwSolver::new(sp.clone(), Storage::Compressed);
            let mut before = None;
            for _ in 0..3 {
                for _ in 0..4 {
                    g.iterate().unwrap();
                }
                g.sync_to_cpu(&mut host).unwrap();
                let mut new = g.to_cpu().unwrap();
                host.ensure_symmetric();
                new.ensure_symmetric();
                let label = format!("{storage:?} {algo:?} round {}", g.iteration);
                assert_eq!((host.storage, host.iteration), (storage, g.iteration));
                assert!(numbers(&host) == numbers(&new), "{label}: another answer");
                let here = place(&host);
                assert_eq!(*before.get_or_insert(here), here, "{label}: new arenas");
            }
        }
    }

    /// The first copy after an opened save is solved further breaks off, with the
    /// card's numbers kept otherwise than the save's: what the save had learned
    /// is still there. Emptied, it would be off by a third of the pot.
    #[test]
    #[ignore = "needs a graphics card"]
    fn a_copy_that_breaks_off_keeps_what_was_learned() {
        let sp = spot("Ks9s4c7s2d", [60.0; 3], "50", "a", 0.0);
        let off = |s: &mut MwSolver| {
            s.ensure_symmetric();
            s.progress(0.0).exploit_pct_pot
        };
        for (held, storage) in [
            (Storage::Compressed, Storage::F32),
            (Storage::F32, Storage::Compressed),
        ] {
            let mut host = MwSolver::new(sp.clone(), held);
            (0..200).for_each(|_| host.iterate());
            let before = off(&mut host);
            let mut g = MwGpuSolver::from_solver_with(&host, &opts(storage, None)).unwrap();
            (0..20).for_each(|_| g.iterate().unwrap());
            // nothing there to copy for the second player's averages
            match &mut g.bufs.arenas {
                DevArenas::F32 { str, .. } => str[1] = g.stream.alloc_zeros(1).unwrap(),
                DevArenas::Q { str, .. } => str[1] = g.stream.alloc_zeros(1).unwrap(),
            }
            let copy = std::panic::AssertUnwindSafe(|| g.sync_to_cpu(&mut host));
            let broken = std::panic::catch_unwind(copy);
            assert!(!matches!(broken, Ok(Ok(()))), "the copy went through");
            assert_eq!((host.storage, host.iteration), (storage, 200));
            let after = off(&mut host);
            println!("{held:?} to {storage:?}: {before:.3}% of the pot, {after:.3}% after");
            assert!(
                after < 2.0 * before + 0.01,
                "{before}% before, {after}% after"
            );
        }
    }

    /// Planning alone (no device): grouping kicks in under a small budget
    /// and fails cleanly under a tiny one.
    #[test]
    fn plan_groups_under_budget() {
        let sp = spot("Ks9d4c", [60.0; 3], "50", "a", 0.0);
        let layout = Layout::build(&sp, true, None).unwrap();
        let rivers = terminals(&sp, &layout).river_keys.len();
        let o = MwGpuOptions::default();
        let (full, min) = estimate_device_bytes(&sp, Algorithm::Dcfr);
        assert!(min < full);
        let (s, _, g, b) = choose(&sp, &layout, Algorithm::Dcfr, full, &o, rivers, 0).unwrap();
        assert_eq!((s, g.len()), (Storage::F32, 1));
        assert!(b.total() <= full);
        let (s, _, g, b) = choose(&sp, &layout, Algorithm::Dcfr, min, &o, rivers, 0).unwrap();
        println!("full {full}, min {min}: {s:?}, {} groups, {b:?}", g.len());
        assert!(
            g.len() > 1 && b.total() <= min,
            "{} groups, {} > {}",
            g.len(),
            b.total(),
            min
        );
        let plan = Plan::build(&sp, &layout, terminals(&sp, &layout), &g).unwrap();
        assert_eq!(plan.sweeps.len(), g.len() + 1);
        let c = MwGpuOptions {
            storage: Some(Storage::Compressed),
            ..Default::default()
        };
        let (_, _, g, b) = choose(&sp, &layout, Algorithm::Dcfr, min, &c, rivers, 0).unwrap();
        assert!(b.total() <= min && g.len() <= 49);
        assert!(choose(&sp, &layout, Algorithm::Dcfr, min / 4, &o, rivers, 0).is_err());
    }

    fn small_opts(river: RiverMode, group: Option<usize>) -> MwGpuOptions {
        MwGpuOptions {
            max_cards_per_group: group,
            small: SmallNumbers::Always(river),
            ..Default::default()
        }
    }

    /// Small numbers change nothing for a spot that fits without them, and
    /// go on where today's smallest layout stops (planning alone, no device).
    #[test]
    fn small_numbers_only_when_nothing_else_fits() {
        let sp = spot("Ks9d4c7h", [60.0; 3], "50 100", "a", 0.0);
        let algo = Algorithm::Dcfr;
        let layout = Layout::build(&sp, true, None).unwrap();
        let rivers = terminals(&sp, &layout).river_keys.len();
        let never = MwGpuOptions {
            small: SmallNumbers::Never,
            ..Default::default()
        };
        let to_fit = MwGpuOptions {
            small: SmallNumbers::ToFit,
            ..Default::default()
        };
        let (full, min, small) = estimate_with_small(&sp, algo);
        assert_eq!(estimate_device_bytes(&sp, algo), (full, min));
        assert!(small < min, "{small} against {min}");
        let (min, small) = (min - HEADROOM, small - HEADROOM);
        let mut seen = Vec::new();
        for step in 0..=40 {
            let budget = small + (full - small) / 40 * step;
            let (a, b) = (
                choose(&sp, &layout, algo, budget, &never, rivers, 0),
                choose(&sp, &layout, algo, budget, &to_fit, rivers, 0),
            );
            let (storage, river, groups, bytes) = b.unwrap();
            assert!(bytes.total() <= budget);
            match a {
                Ok(a) => {
                    assert!(river.is_none());
                    assert_eq!((a.0, a.2), (storage, groups));
                }
                Err(_) => {
                    assert!(budget < min);
                    seen.push(river.unwrap());
                }
            }
        }
        // the least memory takes the smallest numbers, more of it better ones
        assert_eq!(seen[0], RiverMode::CompactU8Sqrt);
        let rank = |m: &RiverMode| RiverMode::ALL.iter().position(|x| x == m);
        assert!(seen.windows(2).all(|w| rank(&w[1]) <= rank(&w[0])));
        assert!(choose(&sp, &layout, algo, small - 1, &to_fit, rivers, 0).is_err());
        // PCFR+ has predictions, which small numbers do not hold
        let pcfr = Algorithm::PcfrPlus;
        assert!(choose(&sp, &layout, pcfr, small, &to_fit, rivers, 0).is_err());
    }

    /// The arenas sent to the card in f32 are the host's numbers, node by node.
    #[test]
    fn decode_reads_every_swept_node() {
        let sp = spot("9h9d8c8s", [60.0; 3], "50", "a", 0.0);
        let layout = Layout::build(&sp, true, None).unwrap();
        let mut s = MwSolver::new(sp.clone(), Storage::Compressed);
        (0..3).for_each(|_| s.iterate());
        for p in 0..NP {
            for store in [&s.regrets[p], &s.strat[p]] {
                let all = decode(&sp, &layout, p, store);
                assert!(all.iter().any(|&x| x != 0.0));
                let mut seen = 0;
                for_nodes(&sp, &layout, p, |i, host, dev, k| {
                    let mut one = vec![0f32; k];
                    unsafe { store.read_f32(i, host, k, &mut one) };
                    assert_eq!(one, all[dev..dev + k], "node {i}");
                    seen += k;
                });
                assert_eq!(seen, all.len());
            }
        }
    }

    /// The river's own arenas and the 16-bit ones hold every swept node once,
    /// and the plan counts exactly their bytes.
    #[test]
    fn split_river_covers_every_node_once() {
        for (board, iso) in [("Ks9d4c", true), ("9h9d8c", true), ("9h9d8c", false)] {
            let sp = spot(board, [40.0; 3], "50", "a", 0.0);
            let layout = Layout::build(&sp, iso, None).unwrap();
            let split = layout.split_river(&sp);
            let whole = layout.runs(&sp);
            let mut entries = [0u64; 2];
            for p in 0..NP {
                let mut hosts: Vec<Run> = Vec::new();
                for (part, total) in split.parts.iter().zip(&mut entries) {
                    let mut at = 0;
                    for r in &part[p].runs {
                        assert_eq!(r.dev, at);
                        at += r.len;
                    }
                    assert_eq!(at, part[p].len);
                    *total += at as u64;
                    hosts.extend(&part[p].runs);
                }
                hosts.sort_by_key(|r| r.host);
                assert!(hosts.windows(2).all(|w| w[0].host + w[0].len <= w[1].host));
                let sum = |runs: &[Run]| runs.iter().map(|r| r.len).sum::<usize>();
                assert_eq!(sum(&hosts), sum(&whole[p]));
            }
            let scales = layout.order.len() as u64 * 24;
            for (river, bytes) in RiverMode::ALL.into_iter().zip([4, 3, 2]) {
                assert_eq!(
                    small_arena_bytes(&sp, &layout, river),
                    entries[0] * 4 + entries[1] * bytes + scales
                );
            }
        }
    }

    /// The device's values in small numbers are the CPU's on the downloaded
    /// arenas, whole and in card groups, before and after more iterations,
    /// and a solve taken up again from the download goes on from there.
    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_small_numbers_match_the_cpu() {
        for (ci, sp) in eval_cases().into_iter().enumerate() {
            for river in RiverMode::ALL {
                for group in [None, Some(4)] {
                    let o = small_opts(river, group);
                    let algo = Algorithm::Dcfr;
                    let mut g = MwGpuSolver::with_options(sp.clone(), algo, &o).unwrap();
                    let label = format!("case {ci} {}", g.describe());
                    for _ in 0..12 {
                        g.iterate().unwrap();
                    }
                    assert_eval_matches(&mut g, &label);
                    g.iterate().unwrap();
                    assert_eval_matches(&mut g, &format!("{label} after eval"));
                    let mut cpu = g.to_cpu().unwrap();
                    let before = g.exploitability().unwrap();
                    let mut back = MwGpuSolver::from_solver_with(&cpu, &o).unwrap();
                    // the kernels add up in any order: not to the last bit
                    let after = back.exploitability().unwrap();
                    let tol = 1e-5 * sp.tree.config.starting_pot;
                    for p in 0..NP {
                        assert!((before.0[p] - after.0[p]).abs() < tol, "{label} again");
                        assert!((before.1[p] - after.1[p]).abs() < tol, "{label} again");
                    }
                    cpu.ensure_symmetric();
                    back.iterate().unwrap();
                    assert_eval_matches(&mut back, &format!("{label} taken up again"));
                }
            }
        }
    }

    /// `to_cpu_regrets()` must leave the entire strategy-sum arena (including
    /// river nodes under small-number storage) zeroed, with matching zero scales.
    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_to_cpu_regrets_leaves_river_strat_empty() {
        let sp = spot("Ks9d4c7h", [60.0; 3], "50", "a", 0.0);
        for river in RiverMode::ALL {
            let o = small_opts(river, None);
            let mut g = MwGpuSolver::with_options(sp.clone(), Algorithm::Dcfr, &o).unwrap();
            assert!(g.small.is_some());
            for _ in 0..8 {
                g.iterate().unwrap();
            }
            let cpu = g.to_cpu_regrets().unwrap();
            let full = g.to_cpu().unwrap();
            for p in 0..NP {
                let (Store::I16 { q: rq, scale: rs }, Store::I16 { q: fq, scale: fs }) =
                    (&cpu.regrets[p], &full.regrets[p])
                else {
                    panic!("expected compressed regrets");
                };
                assert_eq!(
                    rq.as_slice(),
                    fq.as_slice(),
                    "{river:?} player {p}: regrets q mismatch"
                );
                assert_eq!(
                    rs.as_slice(),
                    fs.as_slice(),
                    "{river:?} player {p}: regrets scale mismatch"
                );
                assert!(rq.as_slice().iter().any(|&x| x != 0));
                let Store::U16 { q: full_sq, .. } = &full.strat[p] else {
                    panic!("expected compressed full strat");
                };
                assert!(
                    full_sq.as_slice().iter().any(|&x| x != 0),
                    "{river:?} player {p}: expected non-empty strat in to_cpu()"
                );
                let Store::U16 { q, scale } = &cpu.strat[p] else {
                    panic!("expected compressed strat");
                };
                assert!(
                    q.as_slice().iter().all(|&x| x == 0),
                    "{river:?} player {p}: river strat codes leaked into to_cpu_regrets"
                );
                assert!(
                    scale.as_slice().iter().all(|&x| x == 0.0),
                    "{river:?} player {p}: strat scales must stay zero"
                );
            }
        }
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_small_numbers_converge() {
        let sp = spot("Ks9d4c7h", [90.0; 3], "66", "a", 0.0);
        let run = |o: &MwGpuOptions| {
            let mut g = MwGpuSolver::with_options(sp.clone(), Algorithm::Dcfr, o).unwrap();
            for _ in 0..200 {
                g.iterate().unwrap();
            }
            let e = g.progress(0.0).unwrap().exploit_pct_pot;
            println!("{}: {e:.4}% pot", g.describe());
            e
        };
        let today = run(&MwGpuOptions::default());
        for (river, slack) in RiverMode::ALL.into_iter().zip([1.1, 1.15, 1.6]) {
            let e = run(&small_opts(river, Some(5)));
            assert!(e < today * slack + 0.02, "{river:?}: {e}% against {today}%");
        }
    }

    /// Through the whole ladder: today's layouts while they fit, bit for bit
    /// the same solve, then small numbers.
    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_small_numbers_only_to_fit() {
        let sp = spot("Ks9d4c", [60.0; 3], "50", "a", 0.0);
        let algo = Algorithm::Dcfr;
        let (full, min, small) = estimate_with_small(&sp, algo);
        let host = MwSolver::new(sp.clone(), Storage::Compressed);
        for (budget, fits) in [(full, true), (min, true), (small - HEADROOM, false)] {
            let o = |small| MwGpuOptions {
                budget_bytes: Some(budget),
                small,
                ..Default::default()
            };
            let mut g = MwGpuSolver::from_solver_with(&host, &o(SmallNumbers::ToFit)).unwrap();
            println!("{budget}: {}", g.describe());
            assert_eq!(g.small.is_none(), fits);
            assert!(g.device_bytes() <= budget);
            let never = MwGpuSolver::from_solver_with(&host, &o(SmallNumbers::Never));
            assert_eq!(never.is_ok(), fits);
            for _ in 0..8 {
                g.iterate().unwrap();
            }
            assert_eval_matches(&mut g, "ladder");
            if let Ok(mut never) = never {
                assert_eq!(never.describe(), g.describe());
                for _ in 0..8 {
                    never.iterate().unwrap();
                }
            }
        }
    }

    /// 3-way GPU node locks across F32, Compressed Q16, all 3 SmallNumbers
    /// modes (including 8-bit river with locked river nodes), turn-grouped
    /// sweeps, multiple stack depths (15/40/100 bb), ChipEV and ICM, 1 and 2
    /// locked players, suit isomorphism on/off, sync_to_cpu metadata
    /// preservation, and restart_after_locks parity.
    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_locks_match_cpu_across_depths_modes_and_restart() {
        use crate::{
            icm::postflop::PostflopIcm,
            query::{HandEdit, LockMode, PathStep},
        };

        // Case 1: Turn tree (40 bb) with genuine suit symmetry (Ks7s2s9h -> d<->c),
        // locking BOTH root (P0) and a mirrored river node (3d -> canonical 3c, P2) —
        // exercises locked early-street AND locked river nodes under F32, Q16, and
        // 8-bit SMALL_NUMBERS (CompactU8Sqrt), whole and grouped!
        let sp_turn = spot("Ks7s2s9h", [40.0; 3], "50", "a", 0.0);
        assert!(
            sp_turn.suit_perms.len() >= 2,
            "expected d<->c symmetry on Ks7s2s9h"
        );
        let mut cpu_turn = MwSolver::new(sp_turn.clone(), Storage::Compressed);
        cpu_turn
            .record_lock_edit(|s| {
                s.lock_node(
                    &[],
                    LockMode::Range {
                        freqs: vec![0.7, 0.3],
                    },
                    "turn-root".into(),
                )?;
                let riv = [
                    PathStep::Action { index: 0 },
                    PathStep::Action { index: 0 },
                    PathStep::Action { index: 0 },
                    PathStep::Card { card: "3d".into() },
                    PathStep::Action { index: 0 },
                    PathStep::Action { index: 0 },
                ];
                s.lock_node(
                    &riv,
                    LockMode::Range {
                        freqs: vec![0.25, 0.75],
                    },
                    "river-p2".into(),
                )?;
                Ok(((), "two locks".into()))
            })
            .unwrap();
        // Exercise iteration==0 ensure_symmetric + GPU build.
        cpu_turn.ensure_symmetric();

        let configs = [
            (
                "f32",
                MwGpuOptions {
                    storage: Some(Storage::F32),
                    ..Default::default()
                },
            ),
            (
                "q16-grouped",
                MwGpuOptions {
                    storage: Some(Storage::Compressed),
                    max_cards_per_group: Some(4),
                    ..Default::default()
                },
            ),
            ("small-exact16", small_opts(RiverMode::Exact16, Some(4))),
            (
                "small-i8u16",
                small_opts(RiverMode::I8RegretU16Strat, Some(4)),
            ),
            (
                "small-u8sqrt",
                small_opts(RiverMode::CompactU8Sqrt, Some(4)),
            ),
        ];
        for (name, opts) in &configs {
            let mut g = MwGpuSolver::from_solver_with(&cpu_turn, opts).unwrap();
            for _ in 0..15 {
                g.iterate().unwrap();
            }
            assert_eval_matches(&mut g, &format!("turn-locked-{name}"));
            // Verify locked strategies stay bit-exact on to_cpu, sync_to_cpu
            // into a fresh solver adopts the GPU's locks, and sync_to_cpu into
            // a matching session preserves lock_labels + lock_history.
            let mut fresh_host = MwSolver::new(sp_turn.clone(), Storage::Compressed);
            g.sync_to_cpu(&mut fresh_host).unwrap();
            assert_eq!(
                fresh_host.locks, cpu_turn.locks,
                "{name}: fresh sync lost locks"
            );
            assert_eq!(
                fresh_host.lock_labels, cpu_turn.lock_labels,
                "{name}: fresh sync lost labels"
            );

            let mut same_host = MwSolver::new(sp_turn.clone(), Storage::Compressed);
            same_host
                .record_lock_edit(|s| {
                    for (&idx, sig) in &cpu_turn.locks {
                        let lbl = cpu_turn.lock_labels[&idx].clone();
                        s.put_lock(idx, sig.clone(), lbl);
                    }
                    Ok(((), "recorded".into()))
                })
                .unwrap();
            g.sync_to_cpu(&mut same_host).unwrap();
            assert_eq!(same_host.locks, cpu_turn.locks, "{name}: locks changed");
            assert_eq!(
                same_host.lock_history().undo,
                vec!["recorded".to_string()],
                "{name}: history lost"
            );
            for (&idx, want) in &cpu_turn.locks {
                assert_eq!(
                    same_host.average_strategy(idx),
                    *want,
                    "{name}: lock drifted"
                );
            }
        }

        // Disabling isomorphism on GPU when canonical locks are active is rejected.
        assert!(MwGpuSolver::from_solver_with(
            &cpu_turn,
            &MwGpuOptions {
                no_isomorphism: true,
                ..Default::default()
            }
        )
        .is_err());

        // sync_to_cpu into a different spot returns Err (no out-of-bounds UB).
        let other_spot = spot("Ks9d4c7h2s", [40.0; 3], "50", "", 0.0);
        let mut wrong_host = MwSolver::new(other_spot, Storage::Compressed);
        let g_chk = MwGpuSolver::from_solver(&cpu_turn).unwrap();
        assert!(g_chk.sync_to_cpu(&mut wrong_host).is_err());

        // Independent CPU vs GPU F32 trajectory comparison on locked turn (40 bb,
        // iso=true, root + mirrored river 3d locked) — proves CFR updates match,
        // not merely eval on downloaded GPU arenas.
        let mut cpu_turn_f32 = MwSolver::new(sp_turn.clone(), Storage::F32);
        cpu_turn_f32.locks = cpu_turn.locks.clone();
        cpu_turn_f32.lock_labels = cpu_turn.lock_labels.clone();
        let mut gpu_turn_f32 = MwGpuSolver::from_solver_with(
            &cpu_turn_f32,
            &MwGpuOptions {
                storage: Some(Storage::F32),
                ..Default::default()
            },
        )
        .unwrap();
        for _ in 0..20 {
            cpu_turn_f32.iterate();
            gpu_turn_f32.iterate().unwrap();
        }
        let (ct_ev, ct_gap) = cpu_turn_f32.exploitability();
        let (gt_ev, gt_gap) = gpu_turn_f32.exploitability().unwrap();
        let tpot = sp_turn.tree.config.starting_pot;
        for p in 0..NP {
            assert!(
                (ct_ev[p] - gt_ev[p]).abs() < 5e-3 * tpot,
                "turn locked F32 trajectory EV mismatch p={p}: cpu={} gpu={}",
                ct_ev[p],
                gt_ev[p]
            );
            assert!(
                (ct_gap[p] - gt_gap[p]).abs() < 5e-3 * tpot,
                "turn locked F32 trajectory gap mismatch p={p}: cpu={} gpu={}",
                ct_gap[p],
                gt_gap[p]
            );
        }

        // Case 2: Exact CPU vs GPU F32 trajectory parity with 2 locked players
        // (P0 + P2) on ICM TURN (15/40/100 bb unequal stacks,
        // symmetric board Ks7s2s9h -> d<->c).
        let mut icm_cfg = MwSpotConfig {
            board: "Ks7s2s9h".into(),
            ranges: ["AA,KK,QQ", "JJ,TT,99", "AKs,AQs,KQs"].map(String::from),
            tree: MwTreeConfig::uniform(
                12.0,
                15.0,
                &parse_sizes("50").unwrap(),
                &parse_sizes("a").unwrap(),
            ),
            seats: None,
        };
        icm_cfg.tree.stacks = [15.0, 40.0, 100.0];
        icm_cfg.tree.icm = Some(PostflopIcm {
            payouts: vec![50.0, 30.0, 20.0],
            behind: None,
            others: vec![50.0],
            field_groups: vec![],
            bounties: None,
        });
        let sp_icm = Arc::new(MwSpot::new(icm_cfg).unwrap());
        let mut cpu_icm = MwSolver::new(sp_icm.clone(), Storage::F32);
        let p0_edits: Vec<HandEdit> = sp_icm.hands[0]
            .iter()
            .map(|h| HandEdit {
                combo: crate::cards::combo_to_string(h.c1, h.c2),
                freqs: vec![0.8, 0.2],
            })
            .collect();
        cpu_icm
            .lock_node(&[], LockMode::Hands { edits: p0_edits }, "p0".into())
            .unwrap();
        let p2_path = [PathStep::Action { index: 0 }, PathStep::Action { index: 0 }];
        cpu_icm
            .lock_node(
                &p2_path,
                LockMode::Range {
                    freqs: vec![0.1, 0.9],
                },
                "p2".into(),
            )
            .unwrap();
        let mut gpu_icm = MwGpuSolver::from_solver_with(
            &cpu_icm,
            &MwGpuOptions {
                storage: Some(Storage::F32),
                ..Default::default()
            },
        )
        .unwrap();
        for _ in 0..40 {
            cpu_icm.iterate();
            gpu_icm.iterate().unwrap();
        }
        assert_eval_matches(&mut gpu_icm, "icm-locked-f32");
        let (c_ev, c_gap) = cpu_icm.exploitability();
        let (g_ev, g_gap) = gpu_icm.exploitability().unwrap();
        let pot = sp_icm.tree.config.starting_pot;
        for p in 0..NP {
            assert!(
                (c_ev[p] - g_ev[p]).abs() < 5e-3 * pot,
                "ICM locked EV mismatch p={p}: cpu={} gpu={}",
                c_ev[p],
                g_ev[p]
            );
            assert!(
                (c_gap[p] - g_gap[p]).abs() < 5e-3 * pot,
                "ICM locked gap mismatch p={p}: cpu={} gpu={}",
                c_gap[p],
                g_gap[p]
            );
        }

        // Case 3: Flop tree (100 bb, symmetric board Ks7h2h) with turn lock,
        // GPU Q16 + restart_after_locks parity vs CPU.
        let sp_flop = spot("Ks7h2h", [100.0; 3], "50", "", 0.0);
        let mut cpu_flop = MwSolver::new(sp_flop.clone(), Storage::Compressed);
        let mut gpu_flop = MwGpuSolver::from_solver_with(
            &cpu_flop,
            &MwGpuOptions {
                storage: Some(Storage::Compressed),
                max_cards_per_group: Some(6),
                ..Default::default()
            },
        )
        .unwrap();
        for _ in 0..30 {
            gpu_flop.iterate().unwrap();
        }
        gpu_flop.sync_to_cpu(&mut cpu_flop).unwrap();
        cpu_flop.ensure_symmetric();
        let turn_path = [
            PathStep::Action { index: 0 },
            PathStep::Action { index: 0 },
            PathStep::Action { index: 0 },
            PathStep::Card { card: "9d".into() }, // mirrored -> canonicalizes to 9c
        ];
        cpu_flop
            .lock_node(
                &turn_path,
                LockMode::Range {
                    freqs: vec![0.0, 1.0],
                },
                "turn-9d".into(),
            )
            .unwrap();
        let mut gpu_re = MwGpuSolver::from_solver_with(
            &cpu_flop,
            &MwGpuOptions {
                storage: Some(Storage::Compressed),
                max_cards_per_group: Some(6),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(gpu_re.restart_after_locks(30).unwrap());
        assert_eq!(gpu_re.iteration, crate::warm::WARM_CLOCK);
        for _ in 0..25 {
            gpu_re.iterate().unwrap();
        }
        assert_eval_matches(&mut gpu_re, "flop-locked-restart");

        // Case 4: Unswept mirrored lock is rejected cleanly by GPU builder.
        let mut bad = MwSolver::new(sp_flop.clone(), Storage::Compressed);
        let mirrored_idx = super::super::query::walk(&bad, &turn_path).unwrap().0;
        let m_node = &sp_flop.tree.nodes[mirrored_idx as usize];
        let m_n = m_node.num_children as usize * sp_flop.hands[m_node.player as usize].len();
        bad.locks.insert(mirrored_idx, vec![0.5; m_n]);
        assert!(MwGpuSolver::from_solver(&bad).is_err());

        // Independent CPU vs GPU restart_after_locks trajectory comparison
        // (proves mw_scale + clock rewind match CPU restart, not just eval).
        let mut cpu_re = MwSolver::new(sp_flop.clone(), Storage::F32);
        let mut gpu_re_base = MwGpuSolver::from_solver_with(
            &cpu_re,
            &MwGpuOptions {
                storage: Some(Storage::F32),
                max_cards_per_group: Some(6),
                ..Default::default()
            },
        )
        .unwrap();
        for _ in 0..25 {
            gpu_re_base.iterate().unwrap();
        }
        gpu_re_base.sync_to_cpu(&mut cpu_re).unwrap();
        cpu_re.ensure_symmetric();
        cpu_re
            .lock_node(
                &turn_path,
                LockMode::Range {
                    freqs: vec![0.0, 1.0],
                },
                "turn-9d-f32".into(),
            )
            .unwrap();
        let mut gpu_re_f32 = MwGpuSolver::from_solver_with(
            &cpu_re,
            &MwGpuOptions {
                storage: Some(Storage::F32),
                max_cards_per_group: Some(6),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(cpu_re.restart_after_locks(25));
        assert!(gpu_re_f32.restart_after_locks(25).unwrap());
        for _ in 0..10 {
            cpu_re.iterate();
            gpu_re_f32.iterate().unwrap();
        }
        let (cr_ev, cr_gap) = cpu_re.exploitability();
        let (gr_ev, gr_gap) = gpu_re_f32.exploitability().unwrap();
        let fpot = sp_flop.tree.config.starting_pot;
        for p in 0..NP {
            assert!(
                (cr_ev[p] - gr_ev[p]).abs() < 5e-3 * fpot,
                "restart_after_locks EV mismatch p={p}: cpu={} gpu={}",
                cr_ev[p],
                gr_ev[p]
            );
            assert!(
                (cr_gap[p] - gr_gap[p]).abs() < 5e-3 * fpot,
                "restart_after_locks gap mismatch p={p}: cpu={} gpu={}",
                cr_gap[p],
                gr_gap[p]
            );
        }

        // Case 4b: Iter-0 lock -> ensure_symmetric -> unlock -> GPU no_isomorphism
        // succeeds cleanly (no debug assert panic) and clears stale redo history.
        let mut s_iso_flip = MwSolver::new(sp_flop.clone(), Storage::Compressed);
        s_iso_flip
            .record_lock_edit(|s| {
                s.lock_node(
                    &turn_path,
                    LockMode::Range {
                        freqs: vec![0.0, 1.0],
                    },
                    "flip".into(),
                )?;
                Ok(((), "flip".into()))
            })
            .unwrap();
        s_iso_flip.ensure_symmetric();
        s_iso_flip.undo_lock_edit().unwrap();
        assert!(s_iso_flip.locks.is_empty());
        let g_no_iso = MwGpuSolver::from_solver_with(
            &s_iso_flip,
            &MwGpuOptions {
                no_isomorphism: true,
                max_cards_per_group: Some(6),
                ..Default::default()
            },
        )
        .unwrap();
        g_no_iso.sync_to_cpu(&mut s_iso_flip).unwrap();
        assert!(s_iso_flip.lock_history().redo.is_empty());

        // Case 5: VRAM accounting and solver estimator include lock_sigma bytes,
        // and F32 solver estimator does NOT promise CompactU8Sqrt memory.
        let base_g = MwGpuSolver::new(sp_turn.clone(), Algorithm::Dcfr).unwrap();
        let lock_g = MwGpuSolver::from_solver(&cpu_turn).unwrap();
        let expected_lock_bytes: u64 = cpu_turn.locks.values().map(|v| v.len() as u64 * 4).sum();
        assert_eq!(
            lock_g.device_bytes() - base_g.device_bytes(),
            expected_lock_bytes
        );
        let est_base = estimate_with_small(&sp_turn, Algorithm::Dcfr);
        let est_lock = estimate_solver_with_small(&cpu_turn);
        assert_eq!(est_lock.0 - est_base.0, expected_lock_bytes);
        let est_f32 = estimate_solver_with_small(&cpu_turn_f32);
        assert_eq!(
            est_f32.2, est_f32.1,
            "F32 solver estimator must not advertise SmallNumbers::ToFit"
        );
    }

    /// An accuracy check prices a player's best answer and his own play in one
    /// walk, his own play in his reach buffer or in a buffer of its own. That
    /// gives what a walk for each gives, launched one by one or as graphs, and
    /// also after a check that was left half way.
    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_one_walk_checks_like_two() {
        let turn = spot("Ks7s2s9h", [40.0; 3], "50", "a", 0.0);
        let mut locked = random_strategies(&turn, 1);
        let root = &turn.tree.nodes[0];
        let (hands, na) = (turn.hands[root.player as usize].len(), root.num_children);
        let even = vec![1.0 / na as f32; hands * na as usize];
        locked.put_lock(0, even, "even".into());
        let river = random_strategies(&eval_cases()[4], 2);
        let from = |s: &MwSolver, o: &MwGpuOptions| MwGpuSolver::from_solver_with(s, o).unwrap();
        let new = |o: &MwGpuOptions| {
            let mut g = MwGpuSolver::with_options(turn.clone(), Algorithm::Dcfr, o).unwrap();
            (0..3).for_each(|_| g.iterate().unwrap());
            g
        };
        let clusters = Some(Clusters {
            turns: 3,
            rivers: 4,
        });
        let grouped = MwGpuOptions {
            clusters,
            ..opts(Storage::F32, None)
        };
        let twins = new(&opts(Storage::Compressed, None));
        let folded = new(&grouped);
        assert!(twins.twins.is_some() && folded.folded.is_some());
        let mut solves = vec![
            from(&river, &opts(Storage::F32, None)),
            from(&locked, &opts(Storage::F32, None)),
            from(&locked, &opts(Storage::F32, Some(5))),
            from(&locked, &opts(Storage::Compressed, Some(3))),
            twins,
            folded,
        ];
        for river in RiverMode::ALL {
            solves.push(new(&small_opts(river, Some(4))));
        }
        for g in &mut solves {
            let slots = g.avg_cfv_slot_host.clone();
            for own in [false, true] {
                let slots = upload(&g.stream, &slots, 1).unwrap();
                let len = |p: usize| g.avg_cfv_slots * g.nh[p] as usize;
                if !own && (0..NP).any(|p| g.bufs.reach[p].len() < len(p)) {
                    continue;
                }
                let one_walk = Some(if own {
                    let most = (0..NP).map(len).max().unwrap();
                    let values = g.stream.alloc_zeros::<f32>(most).unwrap();
                    AvgCfv::Own(slots, values)
                } else {
                    AvgCfv::AliasReach(slots)
                });
                g.cfv_avg_tried = true;
                (g.eval_graphs, g.eval_warmed) = (None, false);
                let mut kept = one_walk;
                for check in 0..3 {
                    g.cfv_avg = None;
                    let two = g.root_values_all().unwrap();
                    g.cfv_avg = kept.take();
                    if check == 2 {
                        g.round_secs = f64::INFINITY;
                        assert!(g.root_values_until(Some(&|| true)).unwrap().is_none());
                        let (asked, parts) = (std::cell::Cell::new(0), g.parts());
                        let late = || asked.replace(asked.get() + 1) == parts;
                        assert!(g.root_values_until(Some(&late)).unwrap().is_none());
                        g.round_secs = 0.0;
                    }
                    let one = g.root_values_all().unwrap();
                    let what = format!("{} {} {check}", g.describe(), g.eval_mode_label());
                    assert_eq!(g.eval_graphs.is_some(), check > 0, "{what}");
                    // (kernels add up in any order: not to the last bit)
                    for (one, two) in [(&one.0, &two.0), (&one.1, &two.1)] {
                        for p in 0..NP {
                            let most = two[p].iter().fold(0f32, |m, v| m.max(v.abs()));
                            for (a, b) in one[p].iter().zip(&two[p]) {
                                assert!((a - b).abs() <= 1e-6 * most, "{what}: {p}, {a} and {b}");
                            }
                        }
                    }
                    kept = g.cfv_avg.take();
                    g.iterate().unwrap();
                }
            }
        }
    }
}
