//! Continue one heads-up line with the play before it held fixed.
//!
//! TreeBuilder allocates nodes and each player's arena in depth-first order.
//! Cut out that interval, keeping every hand index (including zero reaches),
//! contribution, action and terminal price. This is a private working game,
//! never a new save or a betting tree rebuilt from the pot at the decision.
//! Both engines can then run their ordinary sweeps. Only the final exchange
//! writes to the open solver, and leaves the old native blocks as the undo.

use std::{
    ops::Range,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Weak,
    },
};

use crate::{
    cards::{card_from_str, card_mask, card_to_string, cards_to_string, permute_card},
    check_plan::CheckPlan,
    game::{Dealt, RiverBoardEval, RiverTable, Spot},
    icm::postflop::HuIcmPayoffs,
    query::{PathStep, Walk},
    seven_deuce::HandPrize,
    store::{ArenaBuf, Store},
    tree::{Node, Tree, KIND_ACTION, KIND_CHANCE, SENTINEL},
    without_locks::KeepsPlay,
    Algorithm, Solver, Storage,
};

/// Behind a step the range takes less often than this, a line is solved from
/// nothing instead of going on. The regrets kept there date from early rounds,
/// when far more hands came this way, and outweigh the new ones. Over 236 lines
/// of a flop, three turns and a river, going on to 0.05% took 282 rounds behind
/// a step under 5% (36 of 94 lines never got there in 500), 122 from 5 to 10%
/// and 75 from 10 to 15%. From nothing it took 62, 50 and 47, and every line
/// got there. Behind steps over 30% going on was better, 53 rounds against 100.
const RARE: f32 = 0.15;

/// An ordinary solver with an immutable boundary. No reference into an open
/// arena survives extraction, so Browse can read the original during a run.
pub struct Subgame {
    work: Solver,
    parent: Weak<Spot>,
    span: Span,
    twins: Vec<(Span, usize)>,
    pot: f64,
    /// Begin from nothing instead of going on (see `RARE`).
    clean: bool,
    #[cfg(feature = "card")]
    gpu_host_room: bool,
}

/// Only the affected blocks, including the previous scales of compressed
/// nodes and (on PCFR+) the prediction sums. Does not keep the tree alive.
pub struct Undo {
    parent: Weak<Spot>,
    storage: Storage,
    average_epoch: u32,
    was_dirty: bool,
    blocks: Vec<Blocks>,
}

/// The part of each arena under a node. Chance slots are sparse in card
/// order but the branches they point to are contiguous.
struct Span {
    nodes: Range<usize>,
    start: [usize; 2],
    size: [u64; 2],
    children: usize,
    actions: usize,
}

impl Span {
    fn at(spot: &Spot, root: u32) -> Self {
        let tree = &spot.tree;
        let mut last = root as usize;
        loop {
            let n = &tree.nodes[last];
            if n.num_children == 0 {
                break;
            }
            last = tree.children[n.children_start as usize..][..n.num_children as usize]
                .iter()
                .rfind(|&&c| c != SENTINEL)
                .copied()
                .expect("non-terminal has a child") as usize;
        }
        let nodes = root as usize..last + 1;
        let mut start = [0; 2];
        let mut size = [0; 2];
        let (mut children, mut actions) = (0, 0);
        for n in &tree.nodes[nodes.clone()] {
            children += n.num_children as usize;
            if n.kind == KIND_ACTION {
                if n.has_data() {
                    let p = n.player as usize;
                    if size[p] == 0 {
                        start[p] = n.data_offset as usize;
                    }
                    debug_assert_eq!(start[p] as u64 + size[p], n.data_offset);
                    size[p] += n.num_children as u64 * spot.hands[p].len() as u64;
                }
                actions += n.num_children as usize;
            }
        }
        Self {
            nodes,
            start,
            size,
            children,
            actions,
        }
    }

    fn tree(&self, parent: &Tree, dealt: Dealt) -> Tree {
        let mut nodes = parent.nodes[self.nodes.clone()].to_vec();
        let mut children = Vec::with_capacity(self.children);
        let mut actions = Vec::with_capacity(self.actions);
        for n in &mut nodes {
            let count = n.num_children as usize;
            if count == 0 {
                continue;
            }
            let from = n.children_start as usize;
            n.children_start = children.len() as u32;
            for (i, &child) in parent.children[from..][..count].iter().enumerate() {
                // A flop tree has an unused river branch in the turn card's
                // own slot. That turn is now part of the static board.
                children.push(
                    if child == SENTINEL || n.kind == KIND_CHANCE && dealt.contains(i as u8) {
                        SENTINEL
                    } else {
                        child - self.nodes.start as u32
                    },
                );
            }
            if n.kind == KIND_ACTION {
                let first = n.actions_start as usize;
                n.actions_start = actions.len() as u32;
                actions.extend_from_slice(&parent.actions[first..][..count]);
                if n.has_data() {
                    n.data_offset -= self.start[n.player as usize] as u64;
                }
            }
        }
        Tree {
            // Keep the original chip origin: stack behind is effective_stack
            // minus (put[p] - starting_pot/2), also when facing a raise.
            config: parent.config.clone(),
            root_street: parent.root_street + dealt.len,
            nodes,
            children,
            actions,
            data_size: self.size,
            idle_removals: Vec::new(),
        }
    }

    fn spot(&self, src: &Spot, walk: Walk) -> Spot {
        let Walk {
            dealt,
            reach: weights,
            ..
        } = walk;
        let mut board = src.board.clone();
        board.extend_from_slice(&dealt.cards[..dealt.len as usize]);
        let board_mask = board.iter().fold(0, |m, &c| m | card_mask(c));
        let mut config = src.config.clone();
        config.board = cards_to_string(&board);
        let mut hands = src.hands.clone();
        // pair_weight_sum reads HandInfo, while sweeps read weights.
        for (hs, ws) in hands.iter_mut().zip(&weights) {
            for (h, &w) in hs.iter_mut().zip(ws) {
                h.weight = w;
            }
        }
        let tree = self.tree(&src.tree, dealt);
        let root_street = tree.root_street;
        let copy = |r: &RiverBoardEval| {
            Box::new(RiverBoardEval {
                sorted: r.sorted.clone(),
            })
        };
        let entries = match root_street {
            2 => vec![Some(copy(src.river.get(&dealt)))],
            1 => (0..52)
                .map(|c| {
                    (board_mask & card_mask(c) == 0).then(|| copy(src.river.get(&dealt.push(c))))
                })
                .collect(),
            _ => src
                .river
                .entries
                .iter()
                .map(|e| e.as_deref().map(copy))
                .collect(),
        };
        // Only symmetries fixing each previously dealt card survive. A
        // new paired board must never introduce a new symmetry of the ranges.
        let perms = src.perms_fixing(&dealt);
        let cut = |v: &[Vec<f32>; 2]| [0, 1].map(|p| v[p][self.nodes.clone()].to_vec());
        let icm = src.icm.as_ref().map(|pay| {
            Arc::new(HuIcmPayoffs {
                win: cut(&pay.win),
                lose: cut(&pay.lose), // includes Browse's give-up price at decisions
                tie: cut(&pay.tie),
                scale: pay.scale,
                start_equity: pay.start_equity.clone(),
            })
        });
        let prize = config
            .tree
            .seven_deuce
            .as_ref()
            .map(|z| HandPrize::new(z, &hands));
        Spot {
            config,
            board,
            board_mask,
            tree,
            hands,
            weights,
            same_combo: src.same_combo.clone(),
            river: RiverTable::new(root_street, entries),
            suit_perms: perms.iter().map(|&k| src.suit_perms[k]).collect(),
            hand_perm: [0, 1].map(|p| perms.iter().map(|&k| src.hand_perm[p][k].clone()).collect()),
            icm,
            prize,
        }
    }
}

/// Native copies keep even signed zero and the exact 16-bit integers. On
/// commit, exchanging leaves the pre-refinement data in the working buffers.
struct Blocks {
    span: Span,
    regrets: [Store; 2],
    strat: [Store; 2],
    preds: Option<Box<[Store; 2]>>,
}

#[derive(Clone, Copy)]
enum Transfer {
    Read,
    Swap,
}

impl Transfer {
    fn region<T: Copy + Default>(
        self,
        local: &mut ArenaBuf<T>,
        parent: &mut ArenaBuf<T>,
        at: usize,
    ) {
        let dst = local.as_mut_slice();
        let src = &mut parent.as_mut_slice()[at..][..dst.len()];
        match self {
            Self::Read => dst.copy_from_slice(src),
            Self::Swap => dst.swap_with_slice(src),
        }
    }

    fn store(self, local: &mut Store, parent: &mut Store, at: usize, first: usize) {
        match (local, parent) {
            (Store::F32(l), Store::F32(p)) => self.region(l, p, at),
            (Store::I16 { q: l, scale: a }, Store::I16 { q: p, scale: b }) => {
                self.region(l, p, at);
                self.region(a, b, first);
            }
            (Store::U16 { q: l, scale: a }, Store::U16 { q: p, scale: b }) => {
                self.region(l, p, at);
                self.region(a, b, first);
            }
            _ => unreachable!("a refinement keeps its parent's storage"),
        }
    }

    fn pair(self, span: &Span, local: &mut [Store; 2], parent: &mut [Store; 2]) {
        for p in 0..2 {
            self.store(
                &mut local[p],
                &mut parent[p],
                span.start[p],
                span.nodes.start,
            );
        }
    }
}

impl Blocks {
    fn swap(&mut self, parent: &mut Solver) {
        Transfer::Swap.pair(&self.span, &mut self.regrets, &mut parent.regrets);
        Transfer::Swap.pair(&self.span, &mut self.strat, &mut parent.strat);
        if let (Some(a), Some(b)) = (&mut self.preds, &mut parent.preds) {
            Transfer::Swap.pair(&self.span, a, b);
        }
    }

    fn bytes(&self) -> u64 {
        self.regrets
            .iter()
            .chain(&self.strat)
            .chain(self.preds.iter().flat_map(|x| x.iter()))
            .map(Store::bytes)
            .sum()
    }
}

impl Undo {
    pub fn bytes(&self) -> u64 {
        self.blocks.iter().map(Blocks::bytes).sum()
    }

    /// The caller serializes strategy/lock edits against this operation.
    pub fn restore(mut self, parent: &mut Solver) -> Result<(), String> {
        if !self.parent.ptr_eq(&Arc::downgrade(&parent.spot)) || self.storage != parent.storage {
            return Err("this refinement belongs to a different spot".into());
        }
        for b in &mut self.blocks {
            b.swap(parent);
        }
        parent.average_epoch = self.average_epoch;
        // Browse may have materialized the twins between commit and undo.
        // Their old copies will need that same refresh on the next read.
        if self.was_dirty {
            parent.mark_sym_dirty();
        }
        Ok(())
    }
}

// A line can have been studied immediately after BUILD. The GPU's first
// pass and blank-upload fast path assume that epoch 0 at round 0 contains
// only zeroes. Epochs are session-only, so reconstruct that distinction
// once when reading a round-zero save, without changing its file format.
pub(crate) fn restore_average_epoch(s: &mut Solver) {
    if s.iteration == 0
        && s.average_epoch == 0
        && s.strat.iter().chain(&s.regrets).any(|a| !a.is_blank())
    {
        s.average_epoch = 1;
    }
}

// A suit orbit is one decision in the open solver. Its other physical
// branches are Browse/save copies, with the original hand and card names.
// Reproduce copy_branch's mapping only for these intervals. Calling
// ensure_symmetric on the whole parent here would also visit unrelated lines.
struct Mirror<'a> {
    parent: &'a Spot,
    work: &'a Solver,
    k: usize,
}

impl Mirror<'_> {
    fn fill(&self, out: &mut Blocks, src: usize, dst: usize) {
        let tree = &self.work.spot.tree;
        let a = &tree.nodes[src];
        let b = &self.parent.tree.nodes[dst];
        let rel = dst - out.span.nodes.start;
        if a.has_data() && !self.work.locks.contains_key(&(src as u32)) {
            let p = a.player as usize;
            let map = &self.parent.hand_perm[p][self.k];
            let copy = |s: &Store, d: &mut Store| {
                mapped(
                    s,
                    d,
                    (src, a.data_offset as usize),
                    (rel, b.data_offset as usize - out.span.start[p]),
                    a.num_children,
                    map,
                );
            };
            copy(&self.work.regrets[p], &mut out.regrets[p]);
            copy(&self.work.strat[p], &mut out.strat[p]);
        }
        for i in 0..b.num_children as usize {
            let j = if b.kind == KIND_CHANCE {
                permute_card(i as u8, &self.parent.suit_perms[self.k]) as usize
            } else {
                i
            };
            let sc = tree.children[a.children_start as usize + j];
            if sc != SENTINEL {
                let dc = self.parent.tree.children[b.children_start as usize + i];
                self.fill(out, sc as usize, dc as usize);
            }
        }
    }
}

/// Copy one action block without decoding.
fn mapped(
    src: &Store,
    dst: &mut Store,
    from: (usize, usize),
    to: (usize, usize),
    na: u8,
    map: &[u16],
) {
    fn permute<T: Copy>(s: &[T], d: &mut [T], na: u8, map: &[u16]) {
        let nh = map.len();
        for a in 0..na as usize {
            for (i, &j) in map.iter().enumerate() {
                d[a * nh + i] = s[a * nh + j as usize];
            }
        }
    }
    let (i, x) = from;
    let (j, y) = to;
    match (src, dst) {
        (Store::F32(s), Store::F32(d)) => {
            permute(&s.as_slice()[x..], &mut d.as_mut_slice()[y..], na, map)
        }
        (Store::I16 { q: s, scale: a }, Store::I16 { q: d, scale: b }) => {
            permute(&s.as_slice()[x..], &mut d.as_mut_slice()[y..], na, map);
            b.as_mut_slice()[j] = a.as_slice()[i];
        }
        (Store::U16 { q: s, scale: a }, Store::U16 { q: d, scale: b }) => {
            permute(&s.as_slice()[x..], &mut d.as_mut_slice()[y..], na, map);
            b.as_mut_slice()[j] = a.as_slice()[i];
        }
        _ => unreachable!("a refinement keeps its parent's storage"),
    }
}

fn twins(
    parent: &Solver,
    canonical: &[PathStep],
    walk: &Walk,
) -> Result<Vec<(Span, usize)>, String> {
    let spot = &parent.spot;
    let mut out: Vec<(Span, usize)> = Vec::new();
    if !parent.use_isomorphism || spot.suit_perms.len() < 2 {
        return Ok(out);
    }

    // Hands locks made through lock_node already check this. Never train
    // mirrored deals through an asymmetric legacy or manually inserted lock.
    if !parent.locks.is_empty() {
        for (i, step) in canonical.iter().enumerate() {
            let PathStep::Action { index } = step else {
                continue;
            };
            let before = parent.walk_path(&canonical[..i])?;
            if let Some(lock) = parent.locks.get(&before.node_idx) {
                let p = spot.tree.nodes[before.node_idx as usize].player as usize;
                let nh = spot.hands[p].len();
                let played = &lock[index * nh..][..nh];
                for k in spot.perms_fixing(&before.dealt) {
                    if spot.hand_perm[p][k]
                        .iter()
                        .enumerate()
                        .any(|(i, &j)| (played[i] - played[j as usize]).abs() > 1e-4)
                    {
                        return Err("a lock on the line breaks suit symmetry".into());
                    }
                }
            }
        }
    }
    if walk.dealt.len == 0 {
        return Ok(out);
    }
    for pm in &spot.suit_perms {
        let mut path = canonical.to_vec();
        for step in &mut path {
            if let PathStep::Card { card } = step {
                *card = card_to_string(permute_card(card_from_str(card)?, pm));
            }
        }
        let root = parent.walk_path(&path)?.node_idx;
        if root == walk.node_idx || out.iter().any(|(s, _)| s.nodes.start == root as usize) {
            continue;
        }
        // This is the composed mapping used by the engine (the inverse of
        // pm need not be the permutation chosen by a nested chance walk).
        let (_, back) = parent.canonical_path_with_perm(&path);
        let k = spot
            .suit_perms
            .iter()
            .position(|&p| p == back)
            .ok_or("cannot map this suit twin back to the solve")?;
        let span = Span::at(spot, root);
        if parent
            .locks
            .keys()
            .any(|&i| span.nodes.contains(&(i as usize)))
        {
            return Err("a separate lock on a suit twin prevents refinement".into());
        }
        out.push((span, k));
    }
    Ok(out)
}

/// `path` on the branch of its suit group that is solved, and what gets there.
/// Refused where there is nothing to solve further, or no fixed ranges for it.
fn line_at(parent: &Solver, path: &[PathStep]) -> Result<(Vec<PathStep>, Walk), String> {
    if path.is_empty() {
        return Err("choose a node below the root, or re-solve the whole spot".into());
    }
    if parent.has_fits() || parent.free_arenas.is_some() || parent.rnr_active().is_some() {
        return Err("finish the fit or turn off Trust the read before refining a line".into());
    }
    let canonical = parent.canonical_path(path);
    let walk = parent.walk_path(&canonical)?;
    let spot = &parent.spot;
    let root = &spot.tree.nodes[walk.node_idx as usize];
    if !matches!(root.kind, KIND_ACTION | KIND_CHANCE) {
        return Err("a terminal node has no play to refine".into());
    }
    if parent.action_free_runout(root) {
        return Err("no decisions remain from here on".into());
    }
    // A nonempty range on each side does not imply a compatible deal.
    // Look for a witness directly, without cancellation in blocker sums.
    if !spot.hands[0].iter().zip(&walk.reach[0]).any(|(a, &x)| {
        x > 0.0
            && spot.hands[1]
                .iter()
                .zip(&walk.reach[1])
                .any(|(b, &y)| y > 0.0 && a.mask & b.mask == 0)
    }) {
        return Err("no compatible hands reach this node (zero compatible pair mass)".into());
    }
    Ok((canonical, walk))
}

impl Subgame {
    /// Extract only this line. `room` is the available additional host memory
    /// in bytes. Check it before building the private tree or any arenas.
    pub fn new(parent: &mut Solver, path: &[PathStep], room: u64) -> Result<Self, String> {
        let (canonical, walk) = line_at(parent, path)?;
        let clean = parent.step_under(path, RARE, true)?.is_some();
        let spot = &parent.spot;
        let root = &spot.tree.nodes[walk.node_idx as usize];
        let pot = root.put[0] + root.put[1];
        let span = Span::at(spot, walk.node_idx);
        let twins = twins(parent, &canonical, &walk)?;
        let entries = span.size.iter().sum::<u64>();
        let nodes = span.nodes.len() as u64;
        let arena = match parent.storage {
            Storage::F32 => entries * 8,
            Storage::Compressed => entries * 4 + nodes * 16,
        };
        let hands = (spot.hands[0].len() + spot.hands[1].len()) as u64;
        let rivers = match spot.board.len() + walk.dealt.len as usize {
            5 => 1,
            4 => 48,
            _ => 1176,
        };
        let locks = parent
            .locks
            .iter()
            .filter(|(i, _)| span.nodes.contains(&(**i as usize)))
            .map(|(_, v)| v.len() as u64 * 4 + 128)
            .sum::<u64>();
        let bytes = arena * (1 + twins.len() as u64)
            + if parent.algo == Algorithm::PcfrPlus {
                arena / 2
            } else {
                0
            }
            + nodes * (size_of::<Node>() as u64 + 24)
            + span.children as u64 * 4
            + span.actions as u64 * size_of::<crate::tree::Action>() as u64
            + (hands * 8 + 128) * rivers
            + hands * 128
            + locks
            + 65536;
        if bytes > room {
            return Err(format!(
                "refining this line needs {:.1} MB of additional memory, {:.1} MB available",
                bytes as f64 / 1e6,
                room as f64 / 1e6
            ));
        }
        let mut work = Solver::with_storage(Arc::new(span.spot(spot, walk)), parent.storage);
        work.algo = parent.algo;
        work.iteration = parent.iteration;
        work.regrets_ahead = parent.regrets_ahead;
        work.use_isomorphism = parent.use_isomorphism;
        for (&idx, lock) in &parent.locks {
            if span.nodes.contains(&(idx as usize)) {
                work.locks
                    .insert(idx - span.nodes.start as u32, lock.clone());
            }
        }
        for (&idx, label) in &parent.lock_labels {
            if span.nodes.contains(&(idx as usize)) {
                work.lock_labels
                    .insert(idx - span.nodes.start as u32, label.clone());
            }
        }
        Transfer::Read.pair(&span, &mut work.regrets, &mut parent.regrets);
        Transfer::Read.pair(&span, &mut work.strat, &mut parent.strat);
        // An edited tree can already hold warm regrets before SOLVE.
        // Start their discount clock only in this private game.
        work.carried = parent.carried;
        work.begin_carried();
        if parent.algo == Algorithm::PcfrPlus {
            if let Some(preds) = &mut parent.preds {
                let mut local = span.size.map(|len| match parent.storage {
                    Storage::F32 => Store::f32(len),
                    Storage::Compressed => Store::i16(len, span.nodes.len()),
                });
                Transfer::Read.pair(&span, &mut local, preds);
                work.preds = Some(Box::new(local));
            }
        }
        work.locks_moved = parent.locks_moved;
        Ok(Self {
            work,
            parent: Arc::downgrade(spot),
            span,
            twins,
            pot,
            clean,
            // Plan arrays, the pinned upload/download buffer, unvisited
            // blocks and the flattened showdown tables live on the host too.
            #[cfg(feature = "card")]
            gpu_host_room: bytes + entries * 16 + nodes * 512 + hands * rivers * 32 + locks <= room,
        })
    }

    /// Number of other displayed runouts sharing this decision.
    pub fn suit_twins(&self) -> usize {
        self.twins.len()
    }

    pub fn pot(&self) -> f64 {
        self.pot
    }

    pub fn entries(&self) -> u64 {
        self.span.size.iter().sum()
    }

    /// Drop what the open solve learned here; its locks stay.
    fn begin_clean(&mut self) {
        let old = &mut self.work;
        let mut new = Solver::with_storage(old.spot.clone(), old.storage);
        new.algo = old.algo;
        new.use_isomorphism = old.use_isomorphism;
        new.locks = std::mem::take(&mut old.locks);
        new.lock_labels = std::mem::take(&mut old.lock_labels);
        *old = new;
    }

    /// Mean of both best-response gains against the entering ranges.
    pub fn exploit_pct(&self) -> Result<f64, String> {
        self.pct(self.work.exploitability())
    }

    fn pct(&self, chips: f64) -> Result<f64, String> {
        let pct = chips * 100.0 / self.pot;
        if !pct.is_finite() {
            return Err("cannot measure accuracy for the ranges reaching this node".into());
        }
        Ok(pct.max(0.0))
    }
}

/// How far the open solve's play from one point on is from perfect: the figure
/// a refinement starts from (`Measurement::before_pct`), read in place. On a
/// big flop that is about the work of Browse's own request, so it comes in
/// parts, and the caller can let others at the solver in between.
pub struct Look {
    walk: Walk,
    pot: f64,
    /// Weight of all pairs of hands that can be held together here.
    pairs: f64,
    general_sum: bool,
}

/// A player's value of a point: at best against the other's play, or as played.
#[derive(Clone, Copy)]
pub struct Part {
    player: usize,
    best: bool,
}

impl Look {
    /// Refuses what `Subgame::new` refuses.
    pub fn new(parent: &Solver, path: &[PathStep]) -> Result<Self, String> {
        let (_, walk) = line_at(parent, path)?;
        let node = &parent.spot.tree.nodes[walk.node_idx as usize];
        let valid = parent.valid_opp_sum(0, &walk.reach[1]);
        let pairs = walk.reach[0]
            .iter()
            .zip(&valid)
            .map(|(&r, &v)| r as f64 * v)
            .sum();
        Ok(Self {
            pot: node.put[0] + node.put[1],
            general_sum: parent.spot.tree.config.general_sum(),
            pairs,
            walk,
        })
    }

    /// In a zero-sum game what the two make as they play cancels out.
    pub fn parts(&self) -> Vec<Part> {
        let of = |best| [0, 1].map(|player| Part { player, best });
        let mut parts = of(true).to_vec();
        if self.general_sum {
            parts.extend(of(false));
        }
        parts
    }

    /// What a part adds to the figure, % of the pot.
    pub fn value(&self, parent: &Solver, part: Part) -> f64 {
        let (at, Part { player: p, best }) = (&self.walk, part);
        let cfv = match best {
            true => parent.traverse_br(at.node_idx, p, &at.reach[1 - p], at.dealt),
            false => parent.traverse_avg(at.node_idx, p, &at.reach[1 - p], at.dealt),
        };
        let sum: f64 = at.reach[p]
            .iter()
            .zip(&cfv)
            .map(|(&r, &v)| r as f64 * v as f64)
            .sum();
        let share = sum / self.pairs * 50.0 / self.pot;
        if best {
            share
        } else {
            -share
        }
    }
}

/// A GPU budget includes the plan, locks, staging and device headroom.
/// Auto can fall back before the first round, never midway through a sweep.
#[derive(Clone, Copy)]
pub enum Engine {
    Cpu,
    #[cfg(feature = "card")]
    Gpu {
        budget: u64,
        fallback: bool,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct Measurement {
    pub iteration: u32,
    pub before_pct: f64,
    pub subtree_exploit_pct: f64,
    pub engine: &'static str,
}

pub struct Refinement {
    pub measurement: Measurement,
    improved: Option<Subgame>,
}

impl Subgame {
    /// The budget counts additional rounds. Stopping throws away the private
    /// work, even between a device sweep and download. A worse final profile
    /// or an already satisfied target likewise leaves the parent alone.
    pub fn solve(
        mut self,
        max_iterations: u32,
        target: f64,
        engine: Engine,
        stop: &AtomicBool,
        mut progress: impl FnMut(Measurement),
    ) -> Result<Refinement, String> {
        if max_iterations == 0 || !target.is_finite() || target < 0.0 {
            return Err("give a positive iteration limit and a non-negative target".into());
        }
        let before = self.exploit_pct()?;
        let mut m = Measurement {
            iteration: 0,
            before_pct: before,
            subtree_exploit_pct: before,
            engine: "cpu",
        };
        let stopped = || stop.load(Ordering::Relaxed);
        progress(m);
        if before <= target || stopped() {
            return Ok(Refinement {
                measurement: m,
                improved: None,
            });
        }
        if self.clean {
            self.begin_clean();
        } else if self.work.locks_moved() {
            self.work.restart_after_locks(self.work.iteration);
        }
        let base = self.work.iteration;
        base.checked_add(self.work.regrets_ahead)
            .and_then(|b| b.checked_add(max_iterations))
            .ok_or("too many iterations for this solve")?;

        #[cfg(not(feature = "card"))]
        let Engine::Cpu = engine;
        #[cfg(feature = "card")]
        let mut gpu = match engine {
            Engine::Cpu => None,
            Engine::Gpu { budget, fallback } => {
                let device = if self.gpu_host_room {
                    crate::gpu::GpuSolver::with_options(
                        &self.work,
                        &crate::gpu::HuGpuOptions {
                            budget_bytes: Some(budget),
                            ..Default::default()
                        },
                    )
                } else {
                    Err("not enough host memory to prepare this line for the GPU".into())
                };
                match device {
                    Ok(g) => {
                        m.engine = "gpu";
                        progress(m);
                        Some(g)
                    }
                    Err(_) if fallback => None,
                    Err(e) => return Err(e),
                }
            }
        };
        let mut checks = CheckPlan::postflop(base, target);
        for i in 1..=max_iterations {
            if stopped() {
                break;
            }
            #[cfg(feature = "card")]
            if let Some(g) = &mut gpu {
                g.iterate()?;
            } else {
                self.work.iterate();
            }
            #[cfg(not(feature = "card"))]
            self.work.iterate();
            m.iteration = i;
            if stopped() {
                break;
            }
            if i == max_iterations || checks.due(base + i) {
                #[cfg(feature = "card")]
                let gap = match &mut gpu {
                    Some(g) => {
                        // A device check can meet the target by less than
                        // the error of encoding a compressed host block.
                        // Confirm on the data Browse will get, and keep
                        // training if the download missed the target.
                        let device = if i < max_iterations {
                            self.pct(g.exploitability(&self.work)?)?
                        } else {
                            f64::INFINITY
                        };
                        if stopped() {
                            break;
                        }
                        if i == max_iterations || device <= target {
                            g.sync_to_cpu(&mut self.work)?;
                            self.exploit_pct()?
                        } else {
                            device
                        }
                    }
                    None => self.exploit_pct()?,
                };
                #[cfg(not(feature = "card"))]
                let gap = self.exploit_pct()?;
                m.subtree_exploit_pct = gap;
                progress(m);
                if gap <= target {
                    break;
                }
                checks.measured(base + i, gap);
            }
        }
        #[cfg(feature = "card")]
        drop(gpu);
        let improved = if !stopped() && m.subtree_exploit_pct < before {
            self.work.ensure_symmetric();
            Some(self)
        } else {
            m.subtree_exploit_pct = before;
            None
        };
        Ok(Refinement {
            measurement: m,
            improved,
        })
    }
}

impl Refinement {
    /// Publish once under the same session's write lock. No betting nodes,
    /// lock tables, global clock, or data outside the selected orbit change.
    pub fn apply(self, parent: &mut Solver) -> Result<Option<Undo>, String> {
        let Some(mut game) = self.improved else {
            return Ok(None);
        };
        if !game.parent.ptr_eq(&Arc::downgrade(&parent.spot)) || game.work.storage != parent.storage
        {
            return Err("this refinement belongs to a different spot".into());
        }
        // Preserve the solved base of a lock even if a restart scaled
        // averages or a GPU round trip re-encoded a compressed block.
        for &idx in game.work.locks.keys() {
            let i = idx as usize;
            let j = game.span.nodes.start + i;
            let n = &game.work.spot.tree.nodes[i];
            if !n.has_data() {
                continue;
            }
            let p = n.player as usize;
            let copy = |s: &Store, d: &mut Store| {
                mapped(
                    s,
                    d,
                    (j, parent.spot.tree.nodes[j].data_offset as usize),
                    (i, n.data_offset as usize),
                    n.num_children,
                    &parent.spot.hand_perm[p][0],
                );
            };
            copy(&parent.strat[p], &mut game.work.strat[p]);
            copy(&parent.regrets[p], &mut game.work.regrets[p]);
        }
        let mut blocks = Vec::with_capacity(game.twins.len() + 1);
        for (span, k) in game.twins {
            let local = Solver::with_storage(game.work.spot.clone(), parent.storage);
            let root = span.nodes.start;
            let mut twin = Blocks {
                span,
                regrets: local.regrets,
                strat: local.strat,
                preds: None,
            };
            // Leave unused card slots and locked bases exactly as found.
            Transfer::Read.pair(&twin.span, &mut twin.regrets, &mut parent.regrets);
            Transfer::Read.pair(&twin.span, &mut twin.strat, &mut parent.strat);
            Mirror {
                parent: &parent.spot,
                work: &game.work,
                k,
            }
            .fill(&mut twin, 0, root);
            blocks.push(twin);
        }
        blocks.push(Blocks {
            span: game.span,
            regrets: game.work.regrets,
            strat: game.work.strat,
            preds: game.work.preds,
        });
        // Everything that can fail or allocate precedes this exchange.
        for block in &mut blocks {
            block.swap(parent);
        }
        parent.solved_with_locks |= parent.has_locks();
        let average_epoch = parent.average_epoch;
        if parent.iteration == 0 && average_epoch == 0 {
            parent.average_epoch = 1;
        }
        Ok(Some(Undo {
            parent: game.parent,
            storage: parent.storage,
            average_epoch,
            was_dirty: parent.is_sym_dirty(),
            blocks,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        icm::{bounty::Bounties, postflop::PostflopIcm},
        parse_sizes,
        query::HandEdit,
        seven_deuce::SevenDeucePrize,
        tree::{KIND_TERM_FOLD, KIND_TERM_SHOWDOWN},
        LockMode, SpotConfig, StreetSizing, TreeConfig,
    };
    use std::time::Instant;

    fn a(index: usize) -> PathStep {
        PathStep::Action { index }
    }
    fn c(card: &str) -> PathStep {
        PathStep::Card { card: card.into() }
    }

    fn config(board: &str) -> SpotConfig {
        let street = |bets: &str, raises: &str| StreetSizing {
            bet: parse_sizes(bets).unwrap(),
            raise: parse_sizes(raises).unwrap(),
            donk: parse_sizes("25").unwrap(),
        };
        let sizes = [street("a", ""), street("50", ""), street("50 100", "a")];
        SpotConfig {
            board: board.into(),
            range_oop: "AA:0.731235,QQ,88,AKs,AQs,QJs,65s,72s".into(),
            range_ip: "KK,JJ,TT,99,66,KQs,AJs,T9s,72o:0.61".into(),
            tree: TreeConfig {
                starting_pot: 10.0,
                effective_stack: 30.0,
                max_raises: 1,
                oop: sizes.clone(),
                ip: sizes,
                ..Default::default()
            },
        }
    }

    /// A turn whose first player has a bet that hardly any hand wants to make.
    fn rarely_bet() -> SpotConfig {
        let mut cfg = config("Ks7h2d5c");
        cfg.range_oop = "22-JJ,A2s+,K9s+,Q9s+,J9s+,T9s,98s,ATo+,KJo+".into();
        cfg.range_ip = "22+,A8s+,KTs+,QTs+,JTs,AJo+,KQo".into();
        let size = StreetSizing {
            bet: parse_sizes("50").unwrap(),
            raise: parse_sizes("60").unwrap(),
            ..Default::default()
        };
        cfg.tree.effective_stack = 40.0;
        cfg.tree.max_raises = 2;
        cfg.tree.oop = [size.clone(), size.clone(), size.clone()];
        cfg.tree.ip = [size.clone(), size.clone(), size];
        cfg
    }

    fn solver(cfg: SpotConfig, storage: Storage, n: u32) -> Solver {
        let mut s = Solver::with_storage(Arc::new(Spot::new(cfg).unwrap()), storage);
        for _ in 0..n {
            s.iterate();
        }
        s.ensure_symmetric();
        s
    }

    // Independent of the cut's interval arithmetic: enumerate actual child
    // pointers. Check every other node, including unreachable card slots, at
    // the level of stored bits (even -0.0 and each quantizer's scale).
    fn descendants(s: &Solver, paths: &[&[PathStep]]) -> Vec<bool> {
        let tree = &s.spot.tree;
        let mut mask = vec![false; tree.nodes.len()];
        let mut todo: Vec<_> = paths
            .iter()
            .map(|p| s.walk_path(p).unwrap().node_idx)
            .collect();
        while let Some(i) = todo.pop() {
            mask[i as usize] = true;
            let n = &tree.nodes[i as usize];
            todo.extend(
                tree.children[n.children_start as usize..][..n.num_children as usize]
                    .iter()
                    .copied()
                    .filter(|&j| j != SENTINEL),
            );
        }
        mask
    }

    fn identical_outside(before: &Solver, after: &Solver, except: &[bool]) {
        assert_eq!(before.iteration, after.iteration);
        assert_eq!(before.locks, after.locks);
        assert_eq!(before.lock_labels, after.lock_labels);
        assert_eq!(before.has_preds(), after.has_preds());
        let mut compared = 0;
        for (i, n) in before.spot.tree.nodes.iter().enumerate() {
            if !n.has_data() || except.get(i) == Some(&true) {
                continue;
            }
            let p = n.player as usize;
            let at = n.data_offset as usize;
            let len = n.num_children as usize * before.spot.hands[p].len();
            let eq = |a: &Store, b: &Store| {
                let r = at..at + len;
                match (a, b) {
                    (Store::F32(a), Store::F32(b)) => assert!(
                        a.as_slice()[r.clone()]
                            .iter()
                            .zip(&b.as_slice()[r])
                            .all(|(x, y)| x.to_bits() == y.to_bits()),
                        "node {i}"
                    ),
                    (Store::I16 { q: a, scale: x }, Store::I16 { q: b, scale: y }) => {
                        assert_eq!(a.as_slice()[r.clone()], b.as_slice()[r], "node {i}");
                        assert_eq!(x.as_slice()[i].to_bits(), y.as_slice()[i].to_bits());
                    }
                    (Store::U16 { q: a, scale: x }, Store::U16 { q: b, scale: y }) => {
                        assert_eq!(a.as_slice()[r.clone()], b.as_slice()[r], "node {i}");
                        assert_eq!(x.as_slice()[i].to_bits(), y.as_slice()[i].to_bits());
                    }
                    _ => panic!("storage changed"),
                }
            };
            eq(&before.regrets[p], &after.regrets[p]);
            eq(&before.strat[p], &after.strat[p]);
            if let (Some(a), Some(b)) = (&before.preds, &after.preds) {
                eq(&a[p], &b[p]);
            }
            compared += 1;
        }
        assert!(compared > 0);
    }

    // Price directly in the *parent* with both actual EVs, including in
    // cash. Normalize by enumerating disjoint pairs, not pair_weight_sum.
    fn independent_gap(s: &Solver, path: &[PathStep]) -> f64 {
        let w = s.walk_path(path).unwrap();
        let pot: f64 = s.spot.tree.nodes[w.node_idx as usize].put.iter().sum();
        let mut mass = 0.;
        for (i, h) in s.spot.hands[0].iter().enumerate() {
            for (j, g) in s.spot.hands[1].iter().enumerate() {
                if h.mask & g.mask == 0 {
                    mass += w.reach[0][i] as f64 * w.reach[1][j] as f64;
                }
            }
        }
        let mut gain = 0.;
        for p in 0..2 {
            let br = s.traverse_br(w.node_idx, p, &w.reach[1 - p], w.dealt);
            let avg = s.traverse_avg(w.node_idx, p, &w.reach[1 - p], w.dealt);
            for (i, &weight) in w.reach[p].iter().enumerate() {
                gain += weight as f64 * (br[i] as f64 - avg[i] as f64);
            }
        }
        gain * 50. / (mass * pot)
    }

    fn refine(s: &mut Solver, path: &[PathStep], engine: Engine) -> (Measurement, Undo) {
        let now = Instant::now();
        let game = Subgame::new(s, path, u64::MAX).unwrap();
        let r = game
            .solve(500, 0.05, engine, &AtomicBool::new(false), |_| {})
            .unwrap();
        let m = r.measurement;
        let undo = r
            .apply(s)
            .unwrap()
            .unwrap_or_else(|| panic!("no improvement: {m:?}"));
        println!(
            "subgame {} {path:?} {m:?} {:.4} ms undo={} B",
            s.spot.config.board,
            now.elapsed().as_secs_f64() * 1000.,
            undo.bytes()
        );
        (m, undo)
    }

    fn priced(kind: &str) -> SpotConfig {
        let mut cfg = config("Ks7s2d9c");
        let tree = &mut cfg.tree;
        match kind {
            "cash" => {}
            "rake" => {
                tree.rake_pct = 0.05;
                tree.rake_cap = 1.3;
            }
            "side" => {
                tree.side_gains = Some(vec![vec![3.0, -1.0], vec![-2.0, 0.5]]);
            }
            "seven" => {
                tree.seven_deuce = Some(SevenDeucePrize {
                    gain: 8.0,
                    pay: 2.0,
                    suited: true,
                });
            }
            "icm" | "pko" => {
                tree.icm = Some(PostflopIcm {
                    before_hand: None,
                    payouts: vec![50., 30., 20.],
                    behind: Some(vec![30., 46.]),
                    others: vec![12., 25.],
                    field_groups: vec![],
                    bounties: (kind == "pko").then(|| Bounties {
                        start: 0.,
                        seats: vec![15., 6.],
                        elsewhere: 12.,
                        paid: 0.5,
                    }),
                });
            }
            _ => panic!(),
        }
        cfg
    }

    #[test]
    fn exact_midstreet_tree_reaches_and_terminal_prices_even_when_facing_a_bet() {
        for kind in ["cash", "rake", "icm", "pko", "side", "seven"] {
            let mut s = solver(priced(kind), Storage::F32, 2);
            // Turn bet and call, river bet. Unmatched contributions, a
            // remaining raise and an all-in showdown paying any knockout.
            let p = [a(1), a(1), c("3s"), a(1)];
            let w = s.walk_path(&p).unwrap();
            let game = Subgame::new(&mut s, &p, u64::MAX).unwrap();
            let g = &game.work;
            assert_eq!(g.spot.config.board, "Ks7s2d9c3s");
            assert_eq!(game.pot(), 30.0);
            assert_eq!(g.spot.weights, w.reach);
            assert_ne!(g.spot.tree.nodes[0].put[0], g.spot.tree.nodes[0].put[1]);
            assert_eq!(g.spot.tree.nodes[0].num_children, 3);
            let mut leaves = [0; 2];
            for (i, n) in g.spot.tree.nodes.iter().enumerate() {
                let j = w.node_idx + i as u32;
                let old = &s.spot.tree.nodes[j as usize];
                assert_eq!(
                    (n.put, n.player, n.street, n.kind),
                    (old.put, old.player, old.street, old.kind)
                );
                if n.kind == KIND_ACTION {
                    let na = n.num_children as usize;
                    assert_eq!(
                        g.spot.tree.actions[n.actions_start as usize..][..na],
                        s.spot.tree.actions[old.actions_start as usize..][..na]
                    );
                }
                for player in 0..2 {
                    assert_eq!(g.given_up(i as u32, player), s.given_up(j, player));
                    match n.kind {
                        KIND_TERM_FOLD => {
                            leaves[0] += 1;
                            assert_eq!(
                                g.spot.fold_payoff(i as u32, n, player),
                                s.spot.fold_payoff(j, old, player)
                            );
                        }
                        KIND_TERM_SHOWDOWN => {
                            leaves[1] += 1;
                            assert_eq!(
                                g.spot.showdown_payoffs(i as u32, n, player),
                                s.spot.showdown_payoffs(j, old, player)
                            );
                        }
                        _ => {}
                    }
                }
            }
            assert!(leaves.iter().all(|&x| x > 0));
            let original = s.node_view(&p).unwrap();
            let cut = g.node_view(&[]).unwrap();
            for player in 0..2 {
                for (h, orig) in cut.players[player]
                    .hands
                    .iter()
                    .zip(&original.players[player].hands)
                {
                    assert_eq!(h.reach, orig.reach);
                    assert_eq!(h.evs, orig.evs);
                    assert_eq!(h.ev, orig.ev);
                }
            }
            assert!((game.exploit_pct().unwrap() - independent_gap(&s, &p)).abs() < 0.0001);
            assert!((looked_at(&s, &p) - independent_gap(&s, &p)).abs() < 0.0001);
            let (m, undo) = refine(&mut s, &p, Engine::Cpu);
            assert!(m.subtree_exploit_pct < m.before_pct);
            assert!((m.subtree_exploit_pct - independent_gap(&s, &p)).abs() < 0.0001);
            let view = s.node_view(&p).unwrap();
            let folds: Vec<f32> = view.players[1]
                .hands
                .iter()
                .filter_map(|h| h.evs.as_ref()?[0])
                .collect();
            assert!(!folds.is_empty());
            assert!(folds.iter().all(|x| x.abs() < 1e-5), "{kind}: {folds:?}");
            if matches!(kind, "pko" | "icm" | "side" | "seven") {
                assert!(folds.iter().all(|x| x.to_bits() == 0));
            }
            undo.restore(&mut s).unwrap();
        }
    }

    fn looked_at(s: &Solver, path: &[PathStep]) -> f64 {
        let look = Look::new(s, path).unwrap();
        look.parts().iter().map(|&part| look.value(s, part)).sum()
    }

    /// A solve that has all but dropped a bet holds stale regrets behind it.
    /// Going on from them runs out of rounds; from nothing it gets there.
    fn a_rare_line_gets_there(engine: Engine) {
        for storage in [Storage::F32, Storage::Compressed] {
            let mut s = solver(rarely_bet(), storage, 100);
            let line = [a(1), a(1), c("As"), a(0)];
            assert!(s.step_under(&line, 0.05, true).unwrap().is_some());
            let before = s.fork().unwrap();
            let run = |s: &mut Solver, clean: bool| {
                let mut game = Subgame::new(s, &line, u64::MAX).unwrap();
                assert!(game.clean);
                game.clean = clean;
                game.solve(500, 0.05, engine, &AtomicBool::new(false), |_| {})
                    .unwrap()
            };
            let on = run(&mut s, false).measurement;
            assert_eq!(on.iteration, 500);
            assert!(on.subtree_exploit_pct > 0.1, "{on:?}");
            let r = run(&mut s, true);
            let m = r.measurement;
            assert!(m.iteration <= 200 && m.subtree_exploit_pct <= 0.05, "{m:?}");
            assert_eq!(m.before_pct, on.before_pct);
            assert!((m.before_pct - looked_at(&s, &line)).abs() < 1e-3);
            let undo = r.apply(&mut s).unwrap().unwrap();
            assert!((m.subtree_exploit_pct - looked_at(&s, &line)).abs() < 1e-3);
            undo.restore(&mut s).unwrap();
            identical_outside(&before, &s, &[]);
            // a line that is played goes on from the solve
            assert!(!Subgame::new(&mut s, &[a(0)], u64::MAX).unwrap().clean);
        }
    }

    #[test]
    fn a_rare_line_gets_there_from_nothing() {
        a_rare_line_gets_there(Engine::Cpu);
    }

    #[cfg(feature = "card")]
    #[test]
    #[ignore = "requires a graphics card"]
    fn gpu_rare_line_gets_there_from_nothing() {
        a_rare_line_gets_there(Engine::Gpu {
            budget: 4_000_000_000,
            fallback: false,
        });
    }

    #[test]
    fn all_hard_locks_and_their_undo_history_survive_refine() {
        let mut s = solver(priced("pko"), Storage::Compressed, 3);
        let root = [a(0), a(0)];
        let locks = [
            (
                vec![a(0)],
                LockMode::Range {
                    freqs: vec![0.61, 0.39],
                },
            ),
            (vec![a(0), a(0), c("3s")], LockMode::Freeze),
            (
                vec![a(0), a(0), c("Th")],
                LockMode::Range {
                    freqs: vec![0.4, 0.2, 0.4],
                },
            ),
            (
                vec![a(0), a(0), c("Ah")],
                LockMode::Hands {
                    edits: vec![HandEdit {
                        combo: "QcQd".into(),
                        freqs: vec![0., 1., 0.],
                    }],
                },
            ),
        ];
        for (i, (path, mode)) in locks.into_iter().enumerate() {
            s.record_lock_edit(|s| {
                s.lock_node(&path, mode, format!("line {i}"))?;
                Ok(((), format!("edit {i}")))
            })
            .unwrap();
        }
        s.ensure_symmetric();
        let before = s.fork().unwrap();
        let mut mask = descendants(&s, &[&root]);
        for &idx in s.locks.keys() {
            mask[idx as usize] = false;
        }
        let mut game = Subgame::new(&mut s, &root, u64::MAX).unwrap();
        assert_eq!(game.work.locks.len(), 3);
        // from nothing too, the locks stand and what they hold is not written
        game.clean = true;
        let r = game
            .solve(500, 0.05, Engine::Cpu, &AtomicBool::new(false), |_| {})
            .unwrap();
        assert!(r.measurement.subtree_exploit_pct <= 0.05);
        let undo = r.apply(&mut s).unwrap().unwrap();
        identical_outside(&before, &s, &mask);
        undo.restore(&mut s).unwrap();
        identical_outside(&before, &s, &[]);
        let (m, undo) = refine(&mut s, &root, Engine::Cpu);
        assert!(m.subtree_exploit_pct <= 0.05);
        assert!((m.subtree_exploit_pct - independent_gap(&s, &root)).abs() < 1e-4);
        assert!((m.subtree_exploit_pct - looked_at(&s, &root)).abs() < 1e-4);
        identical_outside(&before, &s, &mask);
        undo.restore(&mut s).unwrap();
        identical_outside(&before, &s, &[]);
        assert_eq!(s.undo_lock_edit().unwrap().as_deref(), Some("edit 3"));
        assert_eq!(s.locks.len(), 3);
    }

    #[test]
    fn rejects_invalid_terminal_mutually_blocked_and_unaffordable_lines_without_writes() {
        let mut cfg = config("Ks7s2d9c3h");
        cfg.range_oop = "AcJc,AhJh".into();
        cfg.range_ip = "AcTc".into();
        let mut s = solver(cfg, Storage::Compressed, 0);
        s.lock_node(
            &[],
            LockMode::Hands {
                edits: vec![
                    HandEdit {
                        combo: "AhJh".into(),
                        freqs: vec![0., 1., 0.],
                    },
                    HandEdit {
                        combo: "AcJc".into(),
                        freqs: vec![1., 0., 0.],
                    },
                ],
            },
            "block".into(),
        )
        .unwrap();
        let before = s.fork().unwrap();
        for (p, msg) in [
            (vec![], "root"),
            (vec![a(200)], "range"),
            (vec![c("As")], "match"),
            (vec![a(1), a(0)], "terminal"),
            (vec![a(0)], "zero compatible"),
            (vec![a(2)], "zero compatible"),
        ] {
            let e = Subgame::new(&mut s, &p, u64::MAX).err().unwrap();
            assert!(e.contains(msg), "{e}");
        }
        assert!(Subgame::new(&mut s, &[a(1)], 1)
            .err()
            .unwrap()
            .contains("memory"));
        identical_outside(&before, &s, &[]);
    }

    #[test]
    fn stop_and_already_accurate_never_publish() {
        let mut s = solver(priced("cash"), Storage::F32, 2);
        let before = s.fork().unwrap();
        for target in [0., 10000.] {
            let stop = AtomicBool::new(false);
            let game = Subgame::new(&mut s, &[a(0)], u64::MAX).unwrap();
            let r = game
                .solve(500, target, Engine::Cpu, &stop, |m| {
                    if m.iteration > 0 {
                        stop.store(true, Ordering::Relaxed);
                    }
                })
                .unwrap();
            assert_eq!(r.measurement.iteration > 0, target == 0.);
            assert!(r.apply(&mut s).unwrap().is_none());
            identical_outside(&before, &s, &[]);
        }
    }

    #[test]
    fn iso_off_supports_an_asymmetric_lock_and_preserves_the_other_suit() {
        let mut s = solver(config("Ks7s2d"), Storage::F32, 0);
        let lock = LockMode::Hands {
            edits: vec![HandEdit {
                combo: "AcQc".into(),
                freqs: vec![1., 0.],
            }],
        };
        assert!(s.lock_node(&[], lock.clone(), "one suit".into()).is_err());
        s.use_isomorphism = false;
        s.lock_node(&[], lock, "one suit".into()).unwrap();
        for _ in 0..3 {
            s.iterate();
        }
        let p = [a(0), a(0), c("9h")];
        let before = s.fork().unwrap();
        let mask = descendants(&s, &[&p]);
        let (_, undo) = refine(&mut s, &p, Engine::Cpu);
        identical_outside(&before, &s, &mask);
        undo.restore(&mut s).unwrap();
        identical_outside(&before, &s, &[]);
        // Simulate an inconsistent legacy lock table, bypassing lock_node.
        s.use_isomorphism = true;
        assert!(Subgame::new(&mut s, &p, u64::MAX)
            .err()
            .unwrap()
            .contains("symmetry"));
    }

    #[test]
    fn pcfr_predictions_and_flop_decisions_are_local_too() {
        let mut s = solver(config("Ks7s2d"), Storage::Compressed, 0);
        s.algo = Algorithm::PcfrPlus;
        s.iterate();
        s.ensure_symmetric();
        let p = [a(1)]; // facing a flop shove, only one player has decisions
        let before = s.fork().unwrap();
        let mask = descendants(&s, &[&p]);
        let (_, undo) = refine(&mut s, &p, Engine::Cpu);
        identical_outside(&before, &s, &mask);
        undo.restore(&mut s).unwrap();
        identical_outside(&before, &s, &[]);
    }

    #[cfg(feature = "card")]
    #[test]
    #[ignore = "requires a graphics card"]
    fn gpu_turn_river_and_chance_use_original_prices_and_downloaded_gap() {
        let engine = Engine::Gpu {
            budget: 4_000_000_000,
            fallback: false,
        };
        for (kind, path) in [
            ("pko", vec![a(0), a(0)]),
            ("seven", vec![a(0), a(0), c("3s")]),
            ("rake", vec![a(1)]),
        ] {
            let mut s = solver(priced(kind), Storage::Compressed, 2);
            s.lock_node(
                &[a(0), a(0), c("3s"), a(0)],
                LockMode::Freeze,
                "keep".into(),
            )
            .unwrap();
            s.ensure_symmetric();
            let before = s.fork().unwrap();
            let mask = descendants(&s, &[&path]);
            let (m, undo) = refine(&mut s, &path, engine);
            assert_eq!(m.engine, "gpu");
            assert!(m.subtree_exploit_pct < m.before_pct / 5. && m.subtree_exploit_pct <= 0.05);
            assert!((m.subtree_exploit_pct - independent_gap(&s, &path)).abs() < 1e-4);
            identical_outside(&before, &s, &mask);
            undo.restore(&mut s).unwrap();
            identical_outside(&before, &s, &[]);
        }
        let mut s = solver(config("Ks7s2d"), Storage::Compressed, 4);
        let path = [a(0), a(0), c("9d")];
        let (m, _) = refine(&mut s, &path, engine);
        assert!(m.subtree_exploit_pct <= 0.05 && m.engine == "gpu");
        let game = Subgame::new(&mut s, &[a(0), a(0), c("9s")], u64::MAX).unwrap();
        assert!(game
            .solve(
                100,
                0.0,
                Engine::Gpu {
                    budget: 1,
                    fallback: false
                },
                &AtomicBool::new(false),
                |_| {}
            )
            .is_err());
    }

    fn lightly_solved_flop() -> Solver {
        let mut s = solver(config("Ks7s2d"), Storage::Compressed, 0);
        let pct = loop {
            s.iterate();
            if s.iteration.is_multiple_of(2) {
                let pct = s.exploitability() * 100.0 / s.spot.tree.config.starting_pot;
                if pct <= 2.0 || s.iteration == 120 {
                    break pct;
                }
            }
        };
        println!("parent {} rounds, {pct:.10}% of starting pot", s.iteration);
        assert!((1.5..=2.0).contains(&pct));
        s.ensure_symmetric();
        s
    }

    #[test]
    fn two_percent_flop_to_five_hundredths_of_the_turn_pot() {
        let mut s = lightly_solved_flop();
        let path = [a(0), a(0), c("9d")];
        let before = s.fork().unwrap();
        let mask = descendants(&s, &[&path]);
        let (m, undo) = refine(&mut s, &path, Engine::Cpu);
        assert!(m.subtree_exploit_pct < m.before_pct / 10.0 && m.subtree_exploit_pct <= 0.05);
        assert!((m.before_pct - independent_gap(&before, &path)).abs() < 0.0001);
        assert!((m.subtree_exploit_pct - independent_gap(&s, &path)).abs() < 0.0001);
        identical_outside(&before, &s, &mask);
        undo.restore(&mut s).unwrap();
        identical_outside(&before, &s, &[]);
    }

    #[cfg(feature = "card")]
    #[test]
    #[ignore = "timing run, requires a graphics card"]
    fn time_turn_and_river_from_the_same_flop() {
        let mut s = lightly_solved_flop();
        let before = s.fork().unwrap();
        let gpu = Engine::Gpu {
            budget: 4_000_000_000,
            fallback: false,
        };
        for path in [
            vec![a(0), a(0), c("9d")],
            vec![a(0), a(0), c("9d"), a(0), a(0), c("3s")],
        ] {
            let mask = descendants(&s, &[&path]);
            for _ in 0..5 {
                for engine in [Engine::Cpu, gpu] {
                    let (m, undo) = refine(&mut s, &path, engine);
                    assert!((m.subtree_exploit_pct - independent_gap(&s, &path)).abs() < 0.0001);
                    identical_outside(&before, &s, &mask);
                    undo.restore(&mut s).unwrap();
                    identical_outside(&before, &s, &[]);
                }
            }
        }
    }

    #[test]
    fn monotone_flop_per_card_lock_and_six_ordered_runouts_stay_symmetric() {
        let mut s = solver(config("Ks7s2s"), Storage::Compressed, 4);
        let turn = vec![a(0), a(0), c("9h")];
        let mut river = turn.clone();
        river.extend([a(0), a(0), c("6d")]);
        s.lock_node(
            &river,
            LockMode::Range {
                freqs: vec![0.6, 0.2, 0.2],
            },
            "same bet".into(),
        )
        .unwrap();
        s.ensure_symmetric();
        for path in [turn, river] {
            let mut paths = Vec::new();
            for t in ["9c", "9d", "9h"] {
                let check = vec![a(0), a(0), c(t)];
                if path.len() == 3 {
                    paths.push(check);
                    continue;
                }
                for r in ["6c", "6d", "6h"] {
                    if r.as_bytes()[1] == t.as_bytes()[1] {
                        continue;
                    }
                    let mut p = check.clone();
                    p.extend([a(0), a(0), c(r)]);
                    paths.push(p);
                }
            }
            let orbit: Vec<_> = paths.iter().map(Vec::as_slice).collect();
            let mask = descendants(&s, &orbit);
            let before = s.fork().unwrap();
            let game = Subgame::new(&mut s, &path, u64::MAX).unwrap();
            assert_eq!(game.suit_twins(), orbit.len() - 1);
            let (m, undo) = refine(&mut s, &path, Engine::Cpu);
            let canonical = s.canonical_path(&path);
            assert!((m.subtree_exploit_pct - independent_gap(&s, &canonical)).abs() < 1e-4);
            identical_outside(&before, &s, &mask);
            let published = s.fork().unwrap();
            s.mark_sym_dirty();
            s.ensure_symmetric();
            identical_outside(&published, &s, &[]);
            undo.restore(&mut s).unwrap();
            identical_outside(&before, &s, &[]);
        }
    }

    #[test]
    fn undo_after_browse_of_a_previously_dirty_suit_copy() {
        let mut s = solver(config("Ks7s2d9s"), Storage::Compressed, 3);
        s.iterate();
        assert!(s.is_sym_dirty());
        let before = s.fork().unwrap();
        let path = [a(0), a(0), c("Th")];
        let (_, undo) = refine(&mut s, &path, Engine::Cpu);
        s.ensure_symmetric();
        undo.restore(&mut s).unwrap();
        assert!(s.is_sym_dirty());
        let mut expected = before;
        expected.ensure_symmetric();
        s.ensure_symmetric();
        identical_outside(&expected, &s, &[]);
    }

    #[test]
    fn dealing_the_turn_keeps_the_flop_and_rejects_an_all_in_runout() {
        let mut s = solver(config("Ks7s2d"), Storage::Compressed, 2);
        let before = s.fork().unwrap();
        let p = [a(0), a(0)];
        let game = Subgame::new(&mut s, &p, u64::MAX).unwrap();
        assert_eq!(game.work.spot.tree.nodes[0].kind, KIND_CHANCE);
        assert_eq!(game.work.spot.board, s.spot.board);
        assert!((game.exploit_pct().unwrap() - independent_gap(&s, &p)).abs() < 1e-4);
        let result = game
            .solve(8, 0.0, Engine::Cpu, &AtomicBool::new(false), |_| {})
            .unwrap();
        let m = result.measurement;
        let undo = result.apply(&mut s).unwrap().unwrap();
        assert_eq!(m.iteration, 8);
        assert!(m.subtree_exploit_pct < m.before_pct);
        assert!((m.subtree_exploit_pct - independent_gap(&s, &p)).abs() < 1e-4);
        identical_outside(&before, &s, &descendants(&before, &[&p]));
        undo.restore(&mut s).unwrap();
        assert!(Subgame::new(&mut s, &[a(1), a(1)], u64::MAX)
            .err()
            .unwrap()
            .contains("no decisions remain"));
        identical_outside(&before, &s, &[]);
    }

    #[test]
    fn uniterated_parent_keeps_its_play_on_gpu_resume_and_reload() {
        let path = [a(0)];
        let mut s = solver(config("Ks7s2d9c3h"), Storage::Compressed, 0);
        let before = s.fork().unwrap();
        let (_, undo) = refine(&mut s, &path, Engine::Cpu);
        let file = std::env::temp_dir().join(format!("gtopen-line-{}.gto", std::process::id()));
        assert!(!file.exists());
        s.save(file.to_str().unwrap()).unwrap();
        let loaded = Solver::load_with_storage(file.to_str().unwrap(), s.storage);
        std::fs::remove_file(file).unwrap();
        let loaded = loaded.unwrap();
        for learned in [&s, &loaded] {
            assert_eq!(learned.iteration, 0);
            assert!(learned.strat.iter().any(|a| !a.is_blank()));
            assert_ne!(learned.average_epoch, 0, "a GPU upload would assume zeroes");
            #[cfg(feature = "card")]
            assert!(crate::gpu::GpuReady::of_new(learned).is_none());
        }
        undo.restore(&mut s).unwrap();
        assert_eq!(s.average_epoch, before.average_epoch);
        identical_outside(&before, &s, &[]);
    }

    #[test]
    fn carried_regrets_start_the_local_clock_only() {
        let cfg = config("Ks7s2d9c3h");
        let from = solver(cfg.clone(), Storage::F32, 24).into_warm_source();
        let mut s = solver(cfg, Storage::F32, 0);
        s.carry_regrets(&from).unwrap();
        let before = s.fork().unwrap();
        let path = [a(0)];
        let game = Subgame::new(&mut s, &path, u64::MAX).unwrap();
        assert_eq!(game.work.iteration, crate::warm::WARM_CLOCK);
        assert!(!game.work.carried);
        assert!(s.carried);
        assert_eq!(s.iteration, 0);
        let (_, undo) = refine(&mut s, &path, Engine::Cpu);
        identical_outside(&before, &s, &descendants(&before, &[&path]));
        undo.restore(&mut s).unwrap();
        assert!(s.carried);
        identical_outside(&before, &s, &[]);
    }

    #[test]
    fn flop_to_turn_tightens_only_the_chosen_branch_and_undo_is_bit_exact() {
        let path = [a(0), a(0), c("9d")];
        for storage in [Storage::Compressed, Storage::F32] {
            let mut s = solver(config("Ks7s2d"), storage, 4);
            let before = s.fork().unwrap();
            let mask = descendants(&s, &[&path]);
            let (m, undo) = refine(&mut s, &path, Engine::Cpu);
            assert!(m.subtree_exploit_pct < m.before_pct / 10.0 && m.subtree_exploit_pct <= 0.05);
            assert!((m.before_pct - independent_gap(&before, &path)).abs() < 0.0001);
            assert!((m.subtree_exploit_pct - independent_gap(&s, &path)).abs() < 0.0001);
            assert!(undo.bytes() < s.arena_bytes() / 20);
            s.ensure_symmetric();
            identical_outside(&before, &s, &mask);
            undo.restore(&mut s).unwrap();
            identical_outside(&before, &s, &[]);
        }
    }

    #[test]
    fn deals_use_only_their_own_orbit_including_composed_river_swaps() {
        let mut s = solver(config("Ks7s2d"), Storage::Compressed, 3);
        for tail in [vec![], vec![a(0), a(0), c("Th")]] {
            let mut p = vec![a(0), a(0), c("9h")];
            p.extend(tail);
            let canon = s.canonical_path(&p);
            let before = s.fork().unwrap();
            let mask = descendants(&s, &[&p, &canon]);
            let game = Subgame::new(&mut s, &p, u64::MAX).unwrap();
            assert_eq!(game.suit_twins(), 1);
            assert_eq!(game.work.spot.weights, s.walk_path(&canon).unwrap().reach);
            assert!(game.work.spot.config.board.starts_with("Ks7s2d9c"));
            let (m, undo) = refine(&mut s, &p, Engine::Cpu);
            assert!(m.subtree_exploit_pct < m.before_pct);
            identical_outside(&before, &s, &mask);
            // The engine's full-tree materialization must be a bitwise no-op.
            let expected = s.fork().unwrap();
            s.mark_sym_dirty();
            s.ensure_symmetric();
            identical_outside(&expected, &s, &[]);
            assert!((independent_gap(&s, &p) - independent_gap(&s, &canon)).abs() < 0.0001);
            undo.restore(&mut s).unwrap();
            identical_outside(&before, &s, &[]);
        }
    }
}
