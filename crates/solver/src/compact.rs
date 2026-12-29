//! Compact host strategy: the cumulative average-strategy sums of the reached
//! action nodes only (the orbit representatives a suit-isomorphic traversal
//! visits), stored in a caller-chosen layout, plus a per-node view that
//! resolves every action node of the full tree to the representative block
//! `Solver::ensure_symmetric` would have copied into it and the hand
//! permutation of that copy.
//!
//! Reads through the view return exactly the values the fully materialized
//! store holds after `ensure_symmetric` (`copy_branch` is a pure permuted
//! copy), so `average_strategy`, `traverse_avg`, `traverse_br` and
//! everything built on them give bit-identical results without allocating
//! the non-representative branches. Host memory: the reached arenas (1/1.7
//! of the full ones on two-tone flops, 1/3.7 on monotone ones, all of them
//! on rainbow flops) plus 9 bytes per tree node for the view.
//!
//! A `Solver` built with [`crate::Solver::without_arenas`] holds no arenas
//! of its own; a GPU solve fills it with [`crate::Solver::attach_compact`].
//! Such a solver supports the read-only queries (strategies, average and
//! best-response traversals, exploitability, equity), not CPU iterations,
//! saves, locks or fits.

use crate::cards::permute_card;
use crate::game::{Dealt, Spot};
use crate::tree::{Node, KIND_ACTION, KIND_CHANCE, SENTINEL};

/// Host memory holding one contiguous part of a player's compact strategy.
pub trait HostArena: Send + Sync {
    fn as_f32(&self) -> &[f32];
}

impl HostArena for Vec<f32> {
    fn as_f32(&self) -> &[f32] {
        self
    }
}

/// A part of the compact layout: elements `start .. start + len` of the
/// player's layout live in `data`.
pub struct ArenaPart {
    pub start: u64,
    pub data: Box<dyn HostArena>,
}

/// Per player: the parts covering the compact layout, sorted by `start`.
pub type CompactParts = [Vec<ArenaPart>; 2];

/// See the module documentation.
pub struct CompactStrategy {
    parts: CompactParts,
    /// Per tree node: layout offset of the representative block whose data
    /// this action node holds (u64::MAX for non-action nodes and for dead
    /// ones: below the chance slot of a card already dealt, never traversed,
    /// all-zero in the full store).
    off: Vec<u64>,
    /// Per tree node: index into `perms` of the hand permutation (0 = none).
    perm: Vec<u8>,
    /// Hand permutation tables: `perms[k][p][i]` = the hand of the
    /// representative block whose value hand `i` of player `p` reads.
    perms: Vec<[Vec<u16>; 2]>,
    elements: [u64; 2],
}

/// Offsets of the reached action nodes in the default compact layout:
/// node-index order per player, `num_children × hands` elements each — the
/// GPU plan's packing (`gpu::plan::GpuPlan::build_with`). u64::MAX for every
/// other node. Returns the offsets and each player's element count.
pub fn compact_layout(spot: &Spot, use_iso: bool) -> (Vec<u64>, [u64; 2]) {
    let reached = reached_nodes(spot, use_iso);
    let mut off = vec![u64::MAX; spot.tree.nodes.len()];
    let mut next = [0u64; 2];
    for (i, n) in spot.tree.nodes.iter().enumerate() {
        if reached[i] && n.has_data() {
            let p = n.player as usize;
            off[i] = next[p];
            next[p] += n.num_children as u64 * spot.hands[p].len() as u64;
        }
    }
    (off, next)
}

/// Nodes a suit-isomorphic traversal visits (every node when isomorphism is
/// off or the board has no symmetry): the GPU plan's reached set.
pub fn reached_nodes(spot: &Spot, use_iso: bool) -> Vec<bool> {
    let iso = use_iso && spot.suit_perms.len() > 1;
    let tree = &spot.tree;
    let mut reached = vec![false; tree.nodes.len()];
    let mut stack = vec![(0u32, Dealt::default())];
    while let Some((ni, dealt)) = stack.pop() {
        reached[ni as usize] = true;
        let node = &tree.nodes[ni as usize];
        match node.kind {
            KIND_ACTION => {
                for a in 0..node.num_children as usize {
                    stack.push((tree.children[node.children_start as usize + a], dealt));
                }
            }
            KIND_CHANCE => {
                for (c, rep, _) in orbits(spot, node, dealt, iso) {
                    if c == rep {
                        stack.push((
                            tree.children[node.children_start as usize + c as usize],
                            dealt.push(c),
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    reached
}

/// (card, orbit representative, suit perm mapping the card onto it) for the
/// cards of a chance node, exactly as `Solver::chance_node` and
/// `symmetrize_node` compute them.
fn orbits(spot: &Spot, node: &Node, dealt: Dealt, iso: bool) -> Vec<(u8, u8, usize)> {
    let valid: Vec<usize> = if iso {
        spot.perms_fixing(&dealt)
    } else {
        vec![0]
    };
    let mut out = Vec::with_capacity(49);
    for c in 0..52u8 {
        if spot.tree.children[node.children_start as usize + c as usize] == SENTINEL
            || dealt.contains(c)
        {
            continue;
        }
        let mut rep = c;
        let mut k_rep = 0usize;
        for &k in &valid {
            let pc = permute_card(c, &spot.suit_perms[k]);
            if pc < rep {
                rep = pc;
                k_rep = k;
            }
        }
        out.push((c, rep, k_rep));
    }
    out
}

struct Builder<'a> {
    spot: &'a Spot,
    host_off: &'a [u64],
    iso: bool,
    off: Vec<u64>,
    perm: Vec<u8>,
    /// Suit permutation of each entry of `perms`.
    suits: Vec<[u8; 4]>,
    perms: Vec<[Vec<u16>; 2]>,
    /// (view perm, suit perm index) -> composed view perm.
    compose: std::collections::HashMap<(u8, usize), u8>,
    error: Option<String>,
}

impl Builder<'_> {
    /// View perm of `copy_branch(src, dst, k)` applied to data that already
    /// reads representative data through view perm `m`: dst[i] = src[t_k[i]]
    /// and src[j] = base[t_m[j]], so dst[i] = base[t_m[t_k[i]]] (the suit
    /// permutation k, then m).
    fn composed(&mut self, m: u8, k: usize) -> u8 {
        if let Some(&c) = self.compose.get(&(m, k)) {
            return c;
        }
        let spot = self.spot;
        let ks = spot.suit_perms[k];
        let ms = self.suits[m as usize];
        let suits = [
            ms[ks[0] as usize],
            ms[ks[1] as usize],
            ms[ks[2] as usize],
            ms[ks[3] as usize],
        ];
        let tables = [0, 1].map(|p| {
            let tk = &spot.hand_perm[p][k];
            let tm = &self.perms[m as usize][p];
            tk.iter().map(|&j| tm[j as usize]).collect::<Vec<u16>>()
        });
        let c = match self.perms.iter().position(|t| *t == tables) {
            Some(c) => c as u8,
            None => {
                self.suits.push(suits);
                self.perms.push(tables);
                (self.perms.len() - 1) as u8
            }
        };
        self.compose.insert((m, k), c);
        c
    }

    /// A reached node (`symmetrize_node`): its own block, then the
    /// representatives' subtrees before their orbit members are copied.
    fn sym(&mut self, ni: u32, dealt: Dealt) {
        let spot = self.spot;
        let node = &spot.tree.nodes[ni as usize];
        match node.kind {
            KIND_ACTION => {
                let h = self.host_off[ni as usize];
                if node.has_data() && h == u64::MAX && self.error.is_none() {
                    self.error = Some(format!("reached action node {ni} has no compact block"));
                }
                self.off[ni as usize] = h;
                self.perm[ni as usize] = 0;
                for a in 0..node.num_children as usize {
                    self.sym(spot.tree.children[node.children_start as usize + a], dealt);
                }
            }
            KIND_CHANCE => {
                let orbit = orbits(spot, node, dealt, self.iso);
                for &(c, rep, _) in &orbit {
                    if c == rep {
                        self.sym(
                            spot.tree.children[node.children_start as usize + c as usize],
                            dealt.push(c),
                        );
                    }
                }
                for &(c, rep, k) in &orbit {
                    if c != rep {
                        let src = spot.tree.children[node.children_start as usize + rep as usize];
                        let dst = spot.tree.children[node.children_start as usize + c as usize];
                        self.copy(src, dst, k);
                    }
                }
            }
            _ => {}
        }
    }

    /// `copy_branch(src, dst, k)`: dst's blocks read src's representative
    /// blocks through the composed permutation.
    fn copy(&mut self, src: u32, dst: u32, k: usize) {
        let spot = self.spot;
        let s = &spot.tree.nodes[src as usize];
        let d = &spot.tree.nodes[dst as usize];
        debug_assert_eq!(s.kind, d.kind);
        match s.kind {
            KIND_ACTION => {
                let m = self.perm[src as usize];
                self.off[dst as usize] = self.off[src as usize];
                self.perm[dst as usize] = self.composed(m, k);
                for a in 0..s.num_children as usize {
                    let sc = spot.tree.children[s.children_start as usize + a];
                    let dc = spot.tree.children[d.children_start as usize + a];
                    self.copy(sc, dc, k);
                }
            }
            KIND_CHANCE => {
                for x in 0..52u8 {
                    let dc = spot.tree.children[d.children_start as usize + x as usize];
                    if dc == SENTINEL {
                        continue;
                    }
                    let sx = permute_card(x, &spot.suit_perms[k]);
                    let sc = spot.tree.children[s.children_start as usize + sx as usize];
                    self.copy(sc, dc, k);
                }
            }
            _ => {}
        }
    }
}

impl CompactStrategy {
    /// Build the view over `parts`. `host_off[n]`: layout offset of reached
    /// action node n's block (u64::MAX for every other node); the reached set
    /// must be the one of a traversal with `use_iso` (`reached_nodes`).
    pub fn new(
        spot: &Spot,
        use_iso: bool,
        host_off: &[u64],
        mut parts: CompactParts,
    ) -> Result<CompactStrategy, String> {
        let n = spot.tree.nodes.len();
        if host_off.len() != n {
            return Err(format!(
                "compact layout covers {} nodes, the tree has {n}",
                host_off.len()
            ));
        }
        let identity = [0, 1].map(|p| (0..spot.hands[p].len() as u16).collect::<Vec<u16>>());
        let mut b = Builder {
            spot,
            host_off,
            iso: use_iso && spot.suit_perms.len() > 1,
            off: vec![u64::MAX; n],
            perm: vec![0; n],
            suits: vec![[0, 1, 2, 3]],
            perms: vec![identity],
            compose: Default::default(),
            error: None,
        };
        b.sym(0, Dealt::default());
        if let Some(e) = b.error {
            return Err(e);
        }
        if b.perms.len() > 256 {
            return Err("too many composed suit permutations".into());
        }
        let reached = reached_nodes(spot, use_iso);
        let live = reached_nodes(spot, false);
        let mut elements = [0u64; 2];
        for p in 0..2 {
            parts[p].sort_by_key(|x| x.start);
            elements[p] = parts[p].iter().map(|x| x.data.as_f32().len() as u64).sum();
        }
        for (i, node) in spot.tree.nodes.iter().enumerate() {
            let is_action = node.has_data();
            // dead nodes (below a chance slot of an already dealt card) are
            // never traversed; the full store keeps them at zero
            if live[i] && is_action != (b.off[i] != u64::MAX) {
                return Err(format!("view does not cover action node {i}"));
            }
            if (reached[i] && is_action) != (host_off[i] != u64::MAX) {
                return Err(format!(
                    "compact layout and the reached set disagree at node {i}"
                ));
            }
            if is_action && reached[i] {
                let p = node.player as usize;
                let len = node.num_children as u64 * spot.hands[p].len() as u64;
                if !Self::covers(&parts[p], host_off[i], len) {
                    return Err(format!(
                        "block of node {i} (offset {}, {len} elements) is outside the host parts",
                        host_off[i]
                    ));
                }
            }
        }
        Ok(CompactStrategy {
            parts,
            off: b.off,
            perm: b.perm,
            perms: b.perms,
            elements,
        })
    }

    fn covers(parts: &[ArenaPart], off: u64, len: u64) -> bool {
        parts
            .iter()
            .any(|x| x.start <= off && off + len <= x.start + x.data.as_f32().len() as u64)
    }

    /// The `len` elements of player p's layout at `off`.
    #[inline]
    fn block(&self, p: usize, off: u64, len: usize) -> &[f32] {
        let parts = &self.parts[p];
        let i = parts.partition_point(|x| x.start <= off) - 1;
        let part = &parts[i];
        let s = (off - part.start) as usize;
        &part.data.as_f32()[s..s + len]
    }

    /// Normalized cumulative strategy of action node `node_idx` (na × nh,
    /// action-major), bit-identical to `Solver::average_strategy` on the
    /// symmetrized full f32 store.
    pub fn strategy_into(&self, spot: &Spot, node_idx: u32, node: &Node, sigma: &mut [f32]) {
        let p = node.player as usize;
        let nh = spot.hands[p].len();
        let na = node.num_children as usize;
        let off = self.off[node_idx as usize];
        if off == u64::MAX {
            // a dead node: the full store's zero block, i.e. uniform
            sigma[..na * nh].fill(1.0 / na as f32);
            return;
        }
        let strat = self.block(p, off, na * nh);
        let k = self.perm[node_idx as usize] as usize;
        let tbl = (k != 0).then(|| &self.perms[k][p]);
        // the loop of `Solver::strategy_from` (F32), reading hand i's values
        // from the representative block's hand tbl[i]
        for i in 0..nh {
            let j = tbl.map_or(i, |t| t[i] as usize);
            let mut sum = 0f64;
            for a in 0..na {
                sum += strat[a * nh + j].max(0.0) as f64;
            }
            if sum > 1e-12 {
                for a in 0..na {
                    sigma[a * nh + i] = (strat[a * nh + j].max(0.0) as f64 / sum) as f32;
                }
            } else {
                let u = 1.0 / na as f32;
                for a in 0..na {
                    sigma[a * nh + i] = u;
                }
            }
        }
    }

    /// Host bytes: the strategy parts and the per-node view.
    pub fn bytes(&self) -> u64 {
        (self.elements[0] + self.elements[1]) * 4 + self.off.len() as u64 * 9
    }

    /// Strategy elements per player held on the host.
    pub fn elements(&self) -> [u64; 2] {
        self.elements
    }

    /// Distinct hand permutations the view uses (1 = none).
    pub fn num_perms(&self) -> usize {
        self.perms.len()
    }

    /// Bytes of the per-node view (`off` + `perm`) a tree of `nodes` nodes needs.
    pub fn view_bytes(nodes: usize) -> u64 {
        nodes as u64 * 9
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use crate::{parse_sizes, Solver, SpotConfig, StreetSizing, TreeConfig};
    use std::sync::Arc;

    fn spot(board: &str, stack: f64) -> Arc<Spot> {
        let sizing = || StreetSizing {
            bet: parse_sizes("50").unwrap(),
            raise: parse_sizes("2.5x").unwrap(),
            donk: vec![],
        };
        Arc::new(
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
            .unwrap(),
        )
    }

    /// The compact image of a solved full store: the reached blocks, in
    /// `compact_layout` order, split into two parts at a block boundary.
    pub(crate) fn compact_from_full(s: &Solver) -> (Vec<u64>, CompactParts) {
        let spot = &*s.spot;
        let (off, len) = compact_layout(spot, s.use_isomorphism);
        let mut img = [vec![0f32; len[0] as usize], vec![0f32; len[1] as usize]];
        for (i, n) in spot.tree.nodes.iter().enumerate() {
            if off[i] != u64::MAX {
                let p = n.player as usize;
                let cnt = n.num_children as usize * spot.hands[p].len();
                let Store::F32(b) = &s.strat[p] else {
                    unreachable!()
                };
                let src = &b.as_slice()[n.data_offset as usize..n.data_offset as usize + cnt];
                img[p][off[i] as usize..off[i] as usize + cnt].copy_from_slice(src);
            }
        }
        // split each player's image at the first block boundary past half
        let parts = [0, 1].map(|p| {
            let mut cut = 0u64;
            for (i, n) in spot.tree.nodes.iter().enumerate() {
                if off[i] != u64::MAX && n.player as usize == p && off[i] >= len[p] / 2 {
                    cut = if cut == 0 { off[i] } else { cut.min(off[i]) };
                }
            }
            let tail = img[p].split_off(cut as usize);
            vec![
                ArenaPart {
                    start: cut,
                    data: Box::new(tail) as Box<dyn HostArena>,
                },
                ArenaPart {
                    start: 0,
                    data: Box::new(std::mem::take(&mut img[p])) as Box<dyn HostArena>,
                },
            ]
        });
        (off, parts)
    }

    /// Every chance child (turn and river roots, representatives or not):
    /// node, dealt cards.
    fn chance_children(spot: &Spot) -> Vec<(u32, Dealt)> {
        let mut out = Vec::new();
        let mut stack = vec![(0u32, Dealt::default())];
        while let Some((ni, dealt)) = stack.pop() {
            let node = &spot.tree.nodes[ni as usize];
            match node.kind {
                KIND_ACTION => {
                    for a in 0..node.num_children as usize {
                        stack.push((spot.tree.children[node.children_start as usize + a], dealt));
                    }
                }
                KIND_CHANCE => {
                    for c in 0..52u8 {
                        let child = spot.tree.children[node.children_start as usize + c as usize];
                        if child != SENTINEL && !dealt.contains(c) {
                            out.push((child, dealt.push(c)));
                            stack.push((child, dealt.push(c)));
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// Reads through the view equal the symmetrized full store bit for bit:
    /// every action node's average strategy, average-strategy traversals
    /// from the root and from every turn and river root (orbit members
    /// included), and the CPU exploitability.
    #[test]
    fn compact_view_matches_symmetrized_store() {
        // two-tone (2 perms), monotone (6), rainbow (none), paired and trips
        // (setwise: the paired suits swap), a turn root
        for (board, stack, iso) in [
            ("Td9d6h", 40.0, true),
            ("Qs8s3s", 30.0, true),
            ("Ks7h2d", 30.0, true),
            ("7c7dAh", 30.0, true),
            ("7c7d7h", 30.0, true),
            ("KsQs2dJd", 40.0, true),
            ("Td9d6h", 40.0, false),
        ] {
            let sp = spot(board, stack);
            let mut full = Solver::new(sp.clone());
            full.use_isomorphism = iso;
            for _ in 0..12 {
                full.iterate();
            }
            let (off, parts) = compact_from_full(&full);
            full.ensure_symmetric();
            let mut compact = Solver::without_arenas(sp.clone());
            compact.use_isomorphism = iso;
            compact.iteration = full.iteration;
            compact.attach_compact(CompactStrategy::new(&sp, iso, &off, parts).unwrap());
            let c = compact.compact_strategy().unwrap();
            if iso && sp.suit_perms.len() > 1 {
                assert!(
                    c.num_perms() > 1,
                    "{board}: orbit members read permuted blocks"
                );
            }
            let label = format!("{board} iso={iso}");
            for (i, n) in sp.tree.nodes.iter().enumerate() {
                if n.kind == KIND_ACTION {
                    let a = full.average_strategy(i as u32, n);
                    let b = compact.average_strategy(i as u32, n);
                    assert!(
                        a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()),
                        "{label}: node {i}"
                    );
                }
            }
            let mut roots = chance_children(&sp);
            roots.push((0, Dealt::default()));
            for (ni, dealt) in roots {
                for p in 0..2 {
                    let mask = dealt.cards[..dealt.len as usize]
                        .iter()
                        .fold(0u64, |m, &c| m | 1u64 << c);
                    let reach: Vec<f32> = sp.hands[1 - p]
                        .iter()
                        .zip(&sp.weights[1 - p])
                        .map(|(h, &w)| if h.mask & mask != 0 { 0.0 } else { w })
                        .collect();
                    let a = full.traverse_avg(ni, p, &reach, dealt);
                    let b = compact.traverse_avg(ni, p, &reach, dealt);
                    assert!(
                        a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()),
                        "{label}: traverse_avg at {ni} for {p}"
                    );
                }
            }
            assert_eq!(
                full.exploitability().to_bits(),
                compact.exploitability().to_bits(),
                "{label}"
            );
            assert!(compact.arena_bytes() < full.arena_bytes() || !iso || sp.suit_perms.len() < 2);
        }
    }

    /// What needs host arenas says so on a solver without them, also what the
    /// engine gained after the compact store was written. A hand lock would
    /// otherwise take, and be missing on the runouts alike by suit: they read
    /// the solved block of the card that was walked.
    #[test]
    fn a_compact_solver_refuses_what_needs_arenas() {
        use crate::query::{HandEdit, PostflopStats};
        use crate::{warm::WARM_CLOCK, LockMode};
        let sp = spot("Td9d6h", 40.0);
        let mut full = Solver::new(sp.clone());
        for _ in 0..2 {
            full.iterate();
        }
        let (off, parts) = compact_from_full(&full);
        let mut c = Solver::without_arenas(sp.clone());
        c.iteration = WARM_CLOCK;
        c.attach_compact(CompactStrategy::new(&sp, true, &off, parts).unwrap());
        let before = c.average_strategy(0, &sp.tree.nodes[0]);

        let na = sp.tree.nodes[0].num_children as usize;
        let mut freqs = vec![0.0; na];
        freqs[0] = 1.0;
        let hands = LockMode::Hands {
            edits: vec![HandEdit {
                combo: "AcKc".into(),
                freqs: freqs.clone(),
            }],
        };
        let range = LockMode::Range {
            freqs: freqs.clone(),
        };
        let fit = LockMode::Fit {
            freqs: freqs.clone(),
        };
        let mut said = Vec::new();
        for mode in [LockMode::Freeze, range, fit, hands] {
            said.push(c.lock_node(&[], mode, "x".into()).unwrap_err());
        }
        said.push(c.add_fit(&[], &freqs, "x".into()).unwrap_err());
        said.push(c.play_sometimes(&[], &[0]).unwrap_err());
        let stats: PostflopStats = serde_json::from_str(
            r#"{"cbet":[0.5,0.5,0.5],"fold_to_bet":[0.5,0.5,0.5],"raise_bet":0.1,"donk":0.1,"bet_size":"min"}"#,
        )
        .unwrap();
        said.push(c.lock_profile(1, &stats, None).unwrap_err());
        said.push(c.fork().err().unwrap());
        said.push(c.save("never.gto").unwrap_err());
        said.push(c.save_small("never.gto", None).unwrap_err());
        for err in said {
            assert!(err.contains("no host arenas"), "{err}");
        }
        assert!(c.locks.is_empty() && !c.has_fits() && !c.locks_moved());
        assert_eq!(before, c.average_strategy(0, &sp.tree.nodes[0]));
        // the start of another solve: the caller would go on to copy regrets
        full.iteration = WARM_CLOCK;
        assert!(full.is_near(&sp) && !c.is_near(&sp));
        assert!(c.can_warm_start(&full.warm_source()).is_err());
    }

    #[test]
    fn compact_layout_rejects_mismatched_offsets() {
        let sp = spot("Td9d6h", 40.0);
        let (mut off, len) = compact_layout(&sp, true);
        let parts = || {
            [
                vec![ArenaPart {
                    start: 0,
                    data: Box::new(vec![0f32; len[0] as usize]) as Box<dyn HostArena>,
                }],
                vec![ArenaPart {
                    start: 0,
                    data: Box::new(vec![0f32; len[1] as usize]) as Box<dyn HostArena>,
                }],
            ]
        };
        assert!(CompactStrategy::new(&sp, true, &off, parts()).is_ok());
        // the non-isomorphic reached set is larger
        assert!(CompactStrategy::new(&sp, false, &off, parts()).is_err());
        let i = off.iter().position(|&o| o != u64::MAX).unwrap();
        off[i] = u64::MAX;
        assert!(CompactStrategy::new(&sp, true, &off, parts()).is_err());
        let (off, _) = compact_layout(&sp, true);
        let short = [
            vec![ArenaPart {
                start: 0,
                data: Box::new(vec![0f32; 4]) as Box<dyn HostArena>,
            }],
            vec![],
        ];
        assert!(CompactStrategy::new(&sp, true, &off, short).is_err());
    }
}
