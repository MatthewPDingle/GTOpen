//! Large-game mode: the normal plan's kernels, run over the tree one part at
//! a time, for games whose per-node tables do not fit the card at once.
//!
//! The normal plan holds a reach block for every node and a value block for
//! every terminal at the same time. Here the tree is cut below its first few
//! decisions into parts (runs of whole subtrees). The few nodes above the cut
//! keep their own blocks; every part reuses one shared range of reach and
//! value blocks. The kernels are the normal plan's, unchanged: they read
//! blocks through `reach_src` and `val_slot`, so only those two tables, the
//! launch order and the per-part terminal lists differ. Pots with three or
//! more players are priced by the usual packed-table kernels: a shared CDF
//! for equal reaches, or the compact rows read by side pots. Each node sees the
//! same inputs in the same order, so a solve matches the normal plan bit for
//! bit when both use the same sample batch and equity-cache choice.
//!
//! The first half of this file is the host-side plan (no CUDA); the order
//! of work and the launches follow it.
use super::{leafnet::Refresh, *};

/// How finely the tree may be cut: a part holds at most 1/k of the nodes.
pub(super) const LADDER: [usize; 12] = [2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96];

/// Context, launch tables and allocator slack outside the counted arrays.
const SLACK_BYTES: usize = 64_000_000;

/// One part's slot tables, as offsets into the concatenated device arrays.
#[derive(Clone, Debug, Default)]
pub(super) struct Tables {
    /// Reach block -> slot; `nblocks` entries from `slots_at`.
    pub slots_at: usize,
    pub nblocks: usize,
    /// Slot -> reach block; `union` entries from `blocks_at`.
    pub blocks_at: usize,
    pub union: usize,
    /// Per-traverser work lists (and the union as the last span), relative
    /// to `work_at`.
    pub work_at: usize,
    pub work_len: usize,
    pub spans: Vec<(u32, u32)>,
    /// The compact map (traverser x union -> its own slot), when it pays.
    pub compact_at: usize,
    pub compact_len: usize,
    pub compact: bool,
    /// Slots a traverser's CDFs or normalized reaches occupy.
    pub capacity: usize,
}

/// One part of the tree: a run of whole subtrees hanging off the top.
#[derive(Clone, Debug, Default)]
pub(super) struct Chunk {
    /// Level spans into `Plan::act_nodes`, top-down.
    pub spans: Vec<(u32, u32)>,
    /// Ranges (start, count) into the node-ordered terminal lists.
    pub terms: (u32, u32),
    pub hu: (u32, u32),
    pub leaf: (u32, u32),
    pub leaf3: (u32, u32),
    pub mw_terms: (u32, u32),
    /// Two node-ordered runs in SidePots: sampled pots first, then the rest.
    pub sp: [(u32, u32); 2],
    pub seven: (u32, u32),
    /// Position of this part in `Plan::chunks`.
    pub index: usize,
    /// Reach blocks this part writes, from `Plan::chunk_base`.
    pub blocks: u32,
    /// Value slots (start, count) of this part's roots, which the top reads.
    pub frontier: (u32, u32),
    pub nodes: u32,
    pub mw: Tables,
    pub eq: Tables,
}

/// The node-ordered terminal lists the kernels take.
pub(super) struct Lists {
    pub terms: Vec<u32>,
    /// Heads-up single-pot pot-share terminals (blockers reprice them).
    pub hu: Vec<u32>,
    /// Learned flop terminals.
    pub leaf: Vec<u32>,
    /// Flops three players see, when the three-player net prices them.
    pub leaf3: Vec<u32>,
    /// Ordinary coupled terminals. Side pots have their own reader.
    pub mw: Vec<u32>,
    pub sp: SidePots,
    prize_bytes: usize,
    /// One selection tries several cuts of the same policies. In particular
    /// the dial's free layout should only be counted once across them.
    policy: std::cell::OnceCell<Result<usize, String>>,
    /// Floats of one packed CDF row by samples per batch (static_cdf.rs);
    /// zeros without multiway terminals.
    pub mw_rows: [u32; 33],
}

impl Lists {
    pub(super) fn build(s: &PreflopSolver) -> Result<Self, String> {
        let pick = |keep: &dyn Fn(&super::super::PNode) -> bool| -> Vec<u32> {
            s.nodes
                .iter()
                .enumerate()
                .filter(|(_, nd)| keep(nd))
                .map(|(i, _)| i as u32)
                .collect()
        };
        let leaf = s
            .leaf_terminals()
            .map_or(Vec::new(), |(nodes, _, _)| nodes.to_vec());
        let leaf3 = super::leaf3::Leaf3Gpu::nodes(s);
        if leaf.windows(2).any(|w| w[0] >= w[1]) || leaf3.windows(2).any(|w| w[0] >= w[1]) {
            return Err("learned terminals are not in tree order".into());
        }
        let mw = pick(&|nd| coupled_terminal(s, nd) && nd.side_pots.is_empty());
        let sp = SidePots::build(s, true);
        let mw_rows = match s.multiway.as_ref() {
            Some(deck) if !mw.is_empty() || sp.coupled != 0 => static_cdf::row_strides(deck),
            _ => [0; 33],
        };
        Ok(Self {
            terms: pick(&|nd| nd.kind != KIND_ACTION),
            hu: pick(&|nd| {
                nd.kind == KIND_POT_SHARE && nd.live.count_ones() == 2 && nd.side_pots.is_empty()
            }),
            leaf,
            leaf3,
            mw,
            sp,
            policy: std::cell::OnceCell::new(),
            // Up to 24 one-element placeholders for empty ICM arrays, in
            // addition to the normal ICM table bound.
            prize_bytes: icm::IcmGpu::bytes(s)
                + usize::from(s.icm.is_some()) * 24 * 4
                + seven_deuce::SevenDeuceGpu::bytes(s),
            mw_rows,
        })
    }
}

pub(super) struct Plan {
    /// The ladder step this plan was cut at.
    pub parts: usize,
    pub reach_src: Vec<u32>,
    pub reach_blocks: usize,
    /// The first reach block the parts share; below it are the roots and the
    /// blocks of the nodes at and just under the top.
    pub chunk_base: usize,
    pub val_slot: Vec<u32>,
    pub value_blocks: usize,
    /// Value slots (start, count) of every part's roots.
    pub frontier: (u32, u32),
    pub act_nodes: Vec<u32>,
    /// Level spans of the top, top-down.
    pub top_spans: Vec<(u32, u32)>,
    pub chunks: Vec<Chunk>,
    pub mw_slots: Vec<u32>,
    pub mw_blocks: Vec<u32>,
    pub mw_work: Vec<u32>,
    pub mw_compact: Vec<u32>,
    pub eq_slots: Vec<u32>,
    pub eq_blocks: Vec<u32>,
    pub eq_work: Vec<u32>,
    /// Scratch sizes: the largest part's.
    pub mw_union_max: usize,
    pub mw_capacity_max: usize,
    pub mw_terms_max: usize,
    pub sp_terms_max: usize,
    pub eq_union_max: usize,
    pub levels_total: usize,
}

/// What a plan takes on the card under a budget.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Fit {
    /// Samples per multiway CDF batch (0 without multiway terminals).
    pub batch: usize,
    pub eq_cache: bool,
    /// The learned nets are on the card too, so their refreshes run there
    /// (false: there was no room, and a refresh downloads the solve and runs
    /// on the host).
    pub nets: bool,
    /// Floats of the packed multiway CDFs, the largest part's.
    pub cdf_len: usize,
    pub need_bytes: usize,
    /// Kernel launches per traverser sweep, the cost of cutting finer.
    pub launches: usize,
}

/// Nodes in each node's subtree, itself included. Nodes are stored
/// parent-first and depth-first, so a subtree is the index range
/// `i .. i + size[i]`.
fn subtree_sizes(s: &PreflopSolver) -> Result<Vec<u32>, String> {
    let n = s.nodes.len();
    let mut size = vec![1u32; n];
    for i in (0..n).rev() {
        let nd = &s.nodes[i];
        if nd.kind != KIND_ACTION {
            continue;
        }
        let mut next = i + 1;
        for a in 0..nd.actions.len() {
            let c = s.child(i, a);
            if c != next {
                return Err("tree is not stored depth-first".into());
            }
            next += size[c] as usize;
        }
        size[i] = (next - i) as u32;
    }
    Ok(size)
}

/// Start and count in a node-ordered list (or a sorted list of offsets).
fn range_in(list: &[u32], lo: usize, hi: usize) -> (u32, u32) {
    let a = list.partition_point(|&x| (x as usize) < lo);
    let b = list.partition_point(|&x| (x as usize) < hi);
    (a as u32, (b - a) as u32)
}

impl Plan {
    /// Cut the tree so that no part holds more than 1/`parts` of the nodes.
    pub(super) fn build(s: &PreflopSolver, lists: &Lists, parts: usize) -> Result<Self, String> {
        let n = s.nodes.len();
        let np = s.n;
        if n < 2 || s.nodes[0].kind != KIND_ACTION {
            return Err("large-game mode needs a tree with a decision at the root".into());
        }
        let size = subtree_sizes(s)?;
        let target = n.div_ceil(parts.max(1)).max(1);
        // The top: the root and every decision whose subtree is too big for
        // one part. Its children that are not top are the parts' roots.
        let mut top = vec![false; n];
        let mut frontier_of = vec![false; n];
        let mut depth = vec![0u32; n];
        top[0] = true;
        for i in 0..n {
            let nd = &s.nodes[i];
            if nd.kind != KIND_ACTION {
                continue;
            }
            for a in 0..nd.actions.len() {
                let c = s.child(i, a);
                depth[c] = depth[i] + 1;
                if top[i] {
                    if s.nodes[c].kind == KIND_ACTION && size[c] as usize > target {
                        top[c] = true;
                    } else {
                        frontier_of[c] = true;
                    }
                }
            }
        }
        // Group consecutive roots into parts of at most `target` nodes.
        let roots: Vec<usize> = (0..n).filter(|&i| frontier_of[i]).collect();
        let mut groups: Vec<(usize, usize)> = Vec::new(); // ranges into `roots`
        let (mut start, mut held) = (0usize, 0usize);
        for (k, &r) in roots.iter().enumerate() {
            let sz = size[r] as usize;
            if held > 0 && held + sz > target {
                groups.push((start, k));
                start = k;
                held = 0;
            }
            held += sz;
        }
        if held > 0 {
            groups.push((start, roots.len()));
        }

        // Reach blocks: roots, then the nodes at and just under the top,
        // then one range every part reuses.
        let mut block = vec![u32::MAX; n];
        let mut next = np;
        for i in 1..n {
            if top[i] || frontier_of[i] {
                block[i] = next as u32;
                next += 1;
            }
        }
        let chunk_base = next;
        // Value slots: the root, the other top decisions, the parts' roots
        // (each part's together), then the shared range.
        let mut val_slot = vec![0u32; n];
        let mut next_val = 1usize;
        for i in 1..n {
            if top[i] {
                val_slot[i] = next_val as u32;
                next_val += 1;
            }
        }
        let frontier_start = next_val;
        for &r in &roots {
            val_slot[r] = next_val as u32;
            next_val += 1;
        }
        let shared_val = next_val;

        let max_depth = depth.iter().copied().max().unwrap_or(0) as usize;
        let mut act_nodes: Vec<u32> = Vec::new();
        let mut top_levels = vec![Vec::new(); max_depth + 1];
        for i in 0..n {
            if top[i] {
                top_levels[depth[i] as usize].push(i as u32);
            }
        }
        let mut top_spans = Vec::new();
        for level in &top_levels {
            if level.is_empty() {
                continue;
            }
            top_spans.push((act_nodes.len() as u32, level.len() as u32));
            act_nodes.extend_from_slice(level);
        }
        let mut levels_total = top_spans.len();

        // Per part: local reach blocks, terminal slots and level lists.
        let mut chunks: Vec<Chunk> = Vec::with_capacity(groups.len());
        let mut inner_action: Vec<Vec<u32>> = Vec::new(); // per part, its inner decisions
        let (mut max_blocks, mut max_terms) = (0usize, 0usize);
        let mut widths = [0usize; 2];
        let sp = &lists.sp;
        let mut frontier_at = frontier_start;
        for &(ga, gb) in &groups {
            let lo = roots[ga];
            let last = roots[gb - 1];
            let hi = last + size[last] as usize;
            let (start, count) = range_in(&sp.terms[sp.coupled..sp.count], lo, hi);
            let mut chunk = Chunk {
                terms: range_in(&lists.terms, lo, hi),
                hu: range_in(&lists.hu, lo, hi),
                leaf: range_in(&lists.leaf, lo, hi),
                leaf3: range_in(&lists.leaf3, lo, hi),
                mw_terms: range_in(&lists.mw, lo, hi),
                sp: [
                    range_in(&sp.terms[..sp.coupled], lo, hi),
                    (sp.coupled as u32 + start, count),
                ],
                seven: s.seven_deuce.as_ref().map_or((0, 0), |g| {
                    let at = |i| g.stakes.partition_point(|x| (x.node as usize) < i) as u32;
                    (at(lo), at(hi) - at(lo))
                }),
                index: chunks.len(),
                frontier: (frontier_at as u32, (gb - ga) as u32),
                ..Default::default()
            };
            frontier_at += gb - ga;
            let mut levels = vec![Vec::new(); max_depth + 1];
            let (mut local, mut terms) = (0usize, 0usize);
            let mut inner = Vec::new();
            for &r in &roots[ga..gb] {
                chunk.nodes += size[r];
                for i in r..r + size[r] as usize {
                    let action = s.nodes[i].kind == KIND_ACTION;
                    if action {
                        levels[depth[i] as usize].push(i as u32);
                    }
                    if i == r {
                        continue;
                    }
                    block[i] = (chunk_base + local) as u32;
                    local += 1;
                    if action {
                        inner.push(i as u32);
                    } else {
                        val_slot[i] = (shared_val + terms) as u32;
                        terms += 1;
                    }
                }
            }
            for (d, level) in levels.iter().enumerate() {
                if level.is_empty() {
                    continue;
                }
                chunk
                    .spans
                    .push((act_nodes.len() as u32, level.len() as u32));
                act_nodes.extend_from_slice(level);
                let inner_count = level.iter().filter(|&&i| !frontier_of[i as usize]).count();
                widths[d % 2] = widths[d % 2].max(inner_count);
            }
            levels_total += chunk.spans.len();
            chunk.blocks = local as u32;
            max_blocks = max_blocks.max(local);
            max_terms = max_terms.max(terms);
            inner_action.push(inner);
            chunks.push(chunk);
        }
        // Inner decisions: scratch that alternate depths share, as ValuePlan.
        let bases = [shared_val + max_terms, shared_val + max_terms + widths[0]];
        for inner in &inner_action {
            let mut offset = vec![0usize; max_depth + 1];
            for &i in inner {
                let d = depth[i as usize] as usize;
                val_slot[i as usize] = (bases[d % 2] + offset[d]) as u32;
                offset[d] += 1;
            }
        }
        let value_blocks = shared_val + max_terms + widths[0] + widths[1];
        let reach_blocks = chunk_base + max_blocks;
        if reach_blocks > u32::MAX as usize || value_blocks > u32::MAX as usize {
            return Err("large-game tables beyond 32-bit block indexing".into());
        }

        // reach_src as reach_sources(), with the blocks above.
        let mut reach_src = vec![0u32; n * np];
        for q in 0..np {
            reach_src[q] = q as u32;
        }
        for (i, node) in s.nodes.iter().enumerate() {
            if node.kind != KIND_ACTION {
                continue;
            }
            for a in 0..node.actions.len() {
                let c = s.child(i, a);
                reach_src.copy_within(i * np..(i + 1) * np, c * np);
                reach_src[c * np + node.actor as usize] = block[c];
            }
        }

        let mut plan = Self {
            parts,
            reach_src,
            reach_blocks,
            chunk_base,
            val_slot,
            value_blocks,
            frontier: (frontier_start as u32, roots.len() as u32),
            act_nodes,
            top_spans,
            chunks,
            mw_slots: Vec::new(),
            mw_blocks: Vec::new(),
            mw_work: Vec::new(),
            mw_compact: Vec::new(),
            eq_slots: Vec::new(),
            eq_blocks: Vec::new(),
            eq_work: Vec::new(),
            mw_union_max: 0,
            mw_capacity_max: 0,
            mw_terms_max: 0,
            sp_terms_max: 0,
            eq_union_max: 0,
            levels_total,
        };
        plan.slot_tables(s, lists)?;
        Ok(plan)
    }

    /// Each part's own multiway CDF and heads-up equity-cache slots: the
    /// distinct opponent reach blocks its terminals read, as
    /// `EquityCachePlan::build_for` over that part alone.
    fn slot_tables(&mut self, s: &PreflopSolver, lists: &Lists) -> Result<(), String> {
        let np = s.n;
        for k in 0..self.chunks.len() {
            let nblocks = self.chunk_base + self.chunks[k].blocks as usize;
            let (t0, tn) = self.chunks[k].terms;
            let terms = &lists.terms[t0 as usize..(t0 + tn) as usize];
            for multiway in [true, false] {
                let mut needed = vec![false; np * nblocks];
                let mut any = false;
                for &i in terms {
                    let node = &s.nodes[i as usize];
                    if node.kind != KIND_POT_SHARE || coupled_terminal(s, node) != multiway {
                        continue;
                    }
                    for p in 0..np {
                        if (node.live >> p) & 1 == 0 {
                            continue;
                        }
                        for q in 0..np {
                            if q != p && (node.live >> q) & 1 != 0 {
                                needed
                                    [p * nblocks + self.reach_src[i as usize * np + q] as usize] =
                                    true;
                                any = true;
                            }
                        }
                    }
                }
                let mut tables = Tables {
                    nblocks,
                    ..Default::default()
                };
                let (slots_all, blocks_all, work_all) = if multiway {
                    (&mut self.mw_slots, &mut self.mw_blocks, &mut self.mw_work)
                } else {
                    (&mut self.eq_slots, &mut self.eq_blocks, &mut self.eq_work)
                };
                tables.slots_at = slots_all.len();
                tables.blocks_at = blocks_all.len();
                tables.work_at = work_all.len();
                if !any {
                    // Kernels never read a slot here; keep one entry so the
                    // device slices are not empty.
                    tables.nblocks = 1;
                    slots_all.push(0);
                    blocks_all.push(0);
                    work_all.push(0);
                    tables.work_len = 1;
                    tables.spans = vec![(0, 0); np + 1];
                } else {
                    slots_all.resize(tables.slots_at + nblocks, u32::MAX);
                    let mut blocks: Vec<u32> = Vec::new();
                    for block in 0..nblocks {
                        if (0..np).any(|p| needed[p * nblocks + block]) {
                            slots_all[tables.slots_at + block] = blocks.len() as u32;
                            blocks.push(block as u32);
                        }
                    }
                    let mut work: Vec<u32> = Vec::new();
                    for p in 0..=np {
                        let start = work.len() as u32;
                        for (slot, &block) in blocks.iter().enumerate() {
                            if p == np || needed[p * nblocks + block as usize] {
                                work.push(slot as u32);
                            }
                        }
                        tables.spans.push((start, work.len() as u32 - start));
                    }
                    tables.union = blocks.len();
                    tables.work_len = work.len();
                    tables.capacity = tables.union;
                    if multiway {
                        let view = EquityCachePlan {
                            slots: Vec::new(),
                            blocks: blocks.clone(),
                            work: work.clone(),
                            spans: tables.spans.clone(),
                        };
                        // The side-pot writer indexes by position in this seat's
                        // work list, even if a tiny part would save no space.
                        let compact =
                            MultiwayCompactPlan::build_for(&view, np, lists.sp.coupled > 0)?;
                        if compact.enabled {
                            tables.compact = true;
                            tables.capacity = compact.capacity;
                            tables.compact_at = self.mw_compact.len();
                            tables.compact_len = compact.map.len();
                            self.mw_compact.extend_from_slice(&compact.map);
                        }
                    }
                    blocks_all.extend_from_slice(&blocks);
                    work_all.extend_from_slice(&work);
                }
                if multiway {
                    self.mw_union_max = self.mw_union_max.max(tables.union);
                    self.mw_capacity_max = self.mw_capacity_max.max(tables.capacity);
                    self.mw_terms_max = self.mw_terms_max.max(self.chunks[k].mw_terms.1 as usize);
                    self.sp_terms_max = self.sp_terms_max.max(self.chunks[k].sp[0].1 as usize);
                    self.chunks[k].mw = tables;
                } else {
                    self.eq_union_max = self.eq_union_max.max(tables.union);
                    self.chunks[k].eq = tables;
                }
            }
        }
        if self.mw_compact.is_empty() {
            self.mw_compact.push(0);
        }
        Ok(())
    }

    /// Device bytes of everything but the multiway CDF scratch, the optional
    /// heads-up equity cache and the learned nets.
    pub(super) fn fixed_bytes(&self, s: &PreflopSolver, lists: &Lists) -> Result<usize, String> {
        let policy = lists.policy.get_or_init(|| policy_bytes(s)).clone()?;
        self.tree_bytes(s, lists)?
            .checked_add(policy)
            .ok_or_else(|| "large-game allocation size overflow".to_string())
    }

    /// `fixed_bytes` without the locked and profiled strategies, which
    /// change with the table and not with the tree.
    fn tree_bytes(&self, s: &PreflopSolver, lists: &Lists) -> Result<usize, String> {
        let (n, np, nc) = (s.nodes.len(), s.n, NUM_CLASSES);
        let eq_channels = if super::super::balanced_family(&s.cfg.realization) {
            3usize
        } else {
            1
        };
        // every u32/i32/f32 array the constructor uploads or allocates
        let mut words = 0usize;
        words += 11 * n + 3 * n * np; // tree: kind..calib, inv, rw, reach_src
        words += s.children.len() + 3 * n; // children, src, foff, val_slot
        words += self.act_nodes.len() + lists.terms.len().max(1);
        words += 2 * s.arena_len; // regrets and strategy sums
        words += nc + nc; // cbase, cprob
        words += eq_channels * nc * nc; // equity tables
        words += self.reach_blocks * (nc + 1); // reach and its totals
        words += self.value_blocks * nc;
        words += 2 * np * nc; // evaluation roots
        words += 2 * np * (self.frontier.1 as usize).max(1) * nc; // the parts' roots per evaluation pass
        words += self.eq_slots.len() + self.eq_blocks.len() + self.eq_work.len();
        if s.cfg.card_removal {
            words += self.reach_blocks * 13 + eq_channels * nc * nc + lists.hu.len().max(1);
        }
        words += match s.leaf_terminals() {
            Some((nodes, _, _)) => {
                nodes.len().max(1) + 2 * nodes.len() + 2 * nc * nodes.len().max(1)
            }
            None => 4,
        };
        words += 3; // unused three-way table and its terminal list
        words += 1; // cache placeholder, replaced when the cache fits
        words += lists.leaf3.len() * (1 + 3 + 3 * nc); // nodes, seats, corrections
        let sides = lists.sp.coupled != 0;
        if !sides {
            words += 3 * super::super::multiway::SAMPLES * nc; // order, lower, upper
        }
        words +=
            self.mw_slots.len() + self.mw_blocks.len() + self.mw_work.len() + self.mw_compact.len();
        words += lists.mw.len().max(1);
        words += self.mw_union_max.max(1) + self.mw_terms_max.max(1);
        words += (self.mw_capacity_max * nc).max(1);
        if !lists.mw.is_empty() || sides {
            words += static_cdf::TABLE_WORDS; // packed row tables
            if !sides {
                words += self.mw_capacity_max + share_table_len(self.mw_capacity_max);
            }
        } else {
            words += 1; // CDF placeholder
        }
        // Only this part's coupled side-pot probabilities are live at once.
        let sp_bytes = lists.sp.bytes() - 4 * (lists.sp.coupled.max(1) - self.sp_terms_max.max(1));
        words
            .checked_mul(4)
            .and_then(|b| b.checked_add(sp_bytes))
            .and_then(|b| b.checked_add(self.prize_bytes(s, lists)))
            .and_then(|b| b.checked_add(SLACK_BYTES))
            .ok_or_else(|| "large-game allocation size overflow".to_string())
    }

    /// Upper bound on prize tables for this cut: the normal bound plus
    /// per-part work-list alignment padding (`Lists::fill_up`).
    fn prize_bytes(&self, s: &PreflopSolver, lists: &Lists) -> usize {
        lists.prize_bytes + usize::from(s.icm.is_some()) * 2 * self.chunks.len() * icm::RANGES * 4
    }

    /// The multiway CDFs a sample at a time, the least they can take.
    pub(super) fn least_cdf_bytes(&self, lists: &Lists) -> usize {
        self.mw_capacity_max * lists.mw_rows[1] as usize * 4
    }

    /// What this plan can take in `budget_bytes`: the learned nets first
    /// (a refresh on the host costs more than a smaller batch does), then the
    /// batch, then the cache. None when even its least does not fit. `forced`
    /// pins the batch and the cache choice (tests compare against a normal
    /// plan with the same).
    pub(super) fn fit(
        &self,
        s: &PreflopSolver,
        lists: &Lists,
        budget_bytes: usize,
        forced: Option<(usize, bool)>,
    ) -> Result<Option<Fit>, String> {
        let nc = NUM_CLASSES;
        let eq_channels = if super::super::balanced_family(&s.cfg.realization) {
            3usize
        } else {
            1
        };
        let fixed = self.fixed_bytes(s, lists)?;
        let cdf_len = |batch: usize| self.mw_capacity_max * lists.mw_rows[batch] as usize;
        // the kernels index the CDFs with 32 bits
        let indexed = |batch: usize| cdf_len(batch) <= u32::MAX as usize;
        let one_sample = self.least_cdf_bytes(lists);
        let eq_cache_bytes = (self.eq_union_max * nc * eq_channels).saturating_sub(1) * 4;
        // The dial prices learned flops on the host from the mixed strategies.
        let can_refresh = s.rnr_active().is_none();
        let net_bytes = if can_refresh {
            leafnet::LeafNetGpu::bytes(s) + leaf3::Leaf3Gpu::net_bytes(s)
        } else {
            0
        };
        let samples = super::super::multiway::SAMPLES;
        let (batch, eq_cache) = match forced {
            Some((batch, eq_cache)) => {
                let batch = if one_sample == 0 {
                    0
                } else {
                    batch.clamp(1, 32)
                };
                (batch, eq_cache && self.eq_union_max > 0)
            }
            None => {
                if fixed + one_sample > budget_bytes {
                    return Ok(None);
                }
                let mut left = budget_bytes - fixed;
                if one_sample + net_bytes <= left {
                    left -= net_bytes;
                }
                // a rotating share is made of whole batches (sample_rotation.rs)
                let batch = if one_sample == 0 {
                    0
                } else {
                    BATCHES
                        .into_iter()
                        .find(|&b| indexed(b) && cdf_len(b) * 4 <= left)
                        .unwrap_or(1)
                };
                let eq_cache = self.eq_union_max > 0 && cdf_len(batch) * 4 + eq_cache_bytes <= left;
                (batch, eq_cache)
            }
        };
        let mut need_bytes = fixed + cdf_len(batch) * 4 + if eq_cache { eq_cache_bytes } else { 0 };
        if need_bytes > budget_bytes || !indexed(batch) {
            return Ok(None);
        }
        let nets = can_refresh && need_bytes + net_bytes <= budget_bytes;
        if nets {
            need_bytes += net_bytes;
        }
        // per traverser sweep: every level down and up, a dozen terminal
        // kernels per part, two per multiway batch
        let batches = if batch == 0 {
            0
        } else {
            samples.div_ceil(batch)
        };
        let launches = 2 * self.levels_total + self.chunks.len() * (12 + 2 * batches);
        Ok(Some(Fit {
            batch,
            eq_cache,
            nets,
            cdf_len: cdf_len(batch),
            need_bytes,
            launches,
        }))
    }
}

/// Samples per multiway batch a plan may pick, largest first.
const BATCHES: [usize; 6] = [32, 16, 8, 4, 2, 1];

/// Entries of the hash table that finds equal reaches among `capacity` slots.
fn share_table_len(capacity: usize) -> usize {
    (2 * capacity).next_power_of_two()
}

/// The coarsest cut `choose` picks by itself. Measured on a 32 GB card
/// (5.8M and 11.5M nodes, 8 seats): 16 and 24 parts ran as fast as or faster
/// than 4 to 12, and held far less.
const FIRST_CHOICE: usize = 16;

/// Share of the budget a cut should stay under when a finer one can: a plan
/// that filled the card to the last few hundred MB spilled into shared
/// system memory under Windows and ran two to three times slower.
const ROOMY: f64 = 0.9;

/// The cut for `budget_mb`: from `FIRST_CHOICE` towards finer cuts, the
/// first that affords full 32-sample multiway batches, the heads-up equity
/// cache and the learned nets within `ROOMY` of the budget; failing that, the
/// one with the nets, then the largest batches (then the cache, then the
/// least memory).
/// `PREFLOP_GPU_LARGE_PARTS` pins the cut for experiments.
pub(super) fn choose(
    s: &PreflopSolver,
    lists: &Lists,
    budget_mb: u64,
) -> Result<(Plan, Fit), String> {
    let budget = (budget_mb as usize).saturating_mul(1_000_000);
    let roomy = (budget as f64 * ROOMY) as usize;
    let forced_parts = std::env::var("PREFLOP_GPU_LARGE_PARTS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok());
    let mut best: Option<(Plan, Fit)> = None;
    let mut least = usize::MAX;
    for &parts in LADDER.iter() {
        match forced_parts {
            Some(forced) => {
                if forced != parts {
                    continue;
                }
            }
            None => {
                if parts < FIRST_CHOICE {
                    continue;
                }
            }
        }
        let plan = Plan::build(s, lists, parts)?;
        least = least.min(plan.fixed_bytes(s, lists)? + plan.least_cdf_bytes(lists));
        let Some(fit) = plan.fit(s, lists, budget, None)? else {
            continue;
        };
        let full = (fit.batch == 0 || fit.batch >= 32)
            && (fit.eq_cache || plan.eq_union_max == 0)
            && (fit.nets || s.rnr_active().is_some());
        let done = full && fit.need_bytes <= roomy;
        let rank = |f: &Fit| (f.nets, f.batch, f.eq_cache, std::cmp::Reverse(f.need_bytes));
        if done || best.as_ref().is_none_or(|(_, b)| rank(&fit) > rank(b)) {
            best = Some((plan, fit));
        }
        if done {
            break;
        }
    }
    best.ok_or_else(|| {
        format!(
            "needs ~{:.0} MB VRAM even in large-game mode (budget {budget_mb} MB)",
            least as f64 / 1e6
        )
    })
}

/// The least GPU memory (MB) large-game mode needs for this built game, or
/// infinity when the mode does not cover it: `large_tree_need_mb` plus
/// `large_policy_need_mb`.
pub fn large_need_mb(s: &PreflopSolver) -> f64 {
    large_tree_need_mb(s) + large_policy_need_mb(s)
}

/// The part of `large_need_mb` fixed by the built tree and its model.
pub fn large_tree_need_mb(s: &PreflopSolver) -> f64 {
    if supported(s).is_err() {
        return f64::INFINITY;
    }
    let Ok(lists) = Lists::build(s) else {
        return f64::INFINITY;
    };
    let mut least = f64::INFINITY;
    // the finest cuts need the least; two steps bound the cost on big trees
    for &parts in LADDER.iter().rev().take(2) {
        let Ok(plan) = Plan::build(s, &lists, parts) else {
            continue;
        };
        let Ok(fixed) = plan.tree_bytes(s, &lists) else {
            continue;
        };
        least = least.min((fixed + plan.least_cdf_bytes(&lists)) as f64 / 1e6);
    }
    least
}

fn policy_bytes(s: &PreflopSolver) -> Result<usize, String> {
    forced_storage_bytes(forced_policy_elements(s)?)?
        .checked_add(rnr::bytes(s))
        // The six per-decision columns and read reaches need a placeholder
        // even when a profiled seat has no decisions in this tree.
        .and_then(|b| b.checked_add(usize::from(s.rnr_active().is_some()) * 7 * 4))
        .ok_or_else(|| "large-game policy size overflow".into())
}

/// Locks, profiled strategies and the trust dial, including its free arenas.
pub fn large_policy_need_mb(s: &PreflopSolver) -> f64 {
    match policy_bytes(s) {
        Ok(bytes) => bytes as f64 / 1e6,
        Err(_) => f64::INFINITY,
    }
}

/// Upper bound on winner assignments when these seats play for all their
/// chips. From the deepest pot up, the next pot goes to the same winner or
/// to one of the seats just joining it. A smaller price can only merge levels.
fn winner_bound(cfg: &super::super::PreflopConfig, live: usize) -> usize {
    let mut stacks: Vec<_> = (0..cfg.positions.len())
        .filter(|&p| live & (1 << p) != 0)
        .map(|p| cfg.stack_of(p))
        .collect();
    stacks.sort_unstable_by(f64::total_cmp);
    stacks.chunk_by(|a, b| a == b).rev().fold(0, |wins, group| {
        if wins == 0 {
            group.len()
        } else {
            (1 + group.len()) * wins
        }
    })
}

/// The size walk doesn't retain the live masks. Only recount them when
/// charging every multiway pot for the whole table would materially inflate
/// the prize tables. Prune heads-up subtrees and never build any ICM tables.
fn multiway_prices(
    cfg: &super::super::PreflopConfig,
    st: super::super::BuildState,
    counts: &mut [usize],
) {
    use super::super::{legal_actions_of, next_actor_of, next_state_of};
    let n = cfg.positions.len();
    let live = ((1usize << n) - 1) & !(st.folded as usize);
    if live.count_ones() < 3 {
        return;
    }
    let Some(p) = next_actor_of(cfg, n, &st) else {
        counts[live] += 1;
        return;
    };
    for action in legal_actions_of(cfg, &st, p) {
        multiway_prices(cfg, next_state_of(cfg, n, &st, p, &action), counts);
    }
}

/// `large_need_mb` for a game that is not built yet, from the counts of the
/// size walk: a fresh game with no locked strategies. The walk has neither
/// the actual cut nor the prize outcomes. Bound those separately; once built
/// the constructor uses the actual counts and refuses any cut over budget.
pub fn large_need_of(cfg: &super::super::PreflopConfig, est: &super::super::TreeEstimate) -> f64 {
    let (nc, np) = (NUM_CLASSES as f64, cfg.positions.len() as f64);
    let (n, arena, g) = (est.nodes as f64, est.arena_len as f64, &est.gpu);
    if est.truncated || n + np > u32::MAX as f64 || arena > u32::MAX as f64 {
        return f64::INFINITY;
    }
    let actions = est.action_nodes as f64;
    let channels = if super::super::balanced_family(&cfg.realization) {
        3.0
    } else {
        1.0
    };
    // the blocks one part holds at the finest cuts, with room to spare
    let part = n / 48.0 + 1000.0;
    let hu = g.heads_up_terminals as f64;
    let side_mw = g.side_pot_multiway as f64;
    let side_hu = g.side_pot_terminals as f64 - side_mw;
    let mw = g.multiway_terminals as f64;
    let terms = n - actions;
    let mut words = 11.0 * n + 3.0 * n * np; // tree
    words += n + 3.0 * n + actions + (n - actions); // children, src, foff, val_slot, level and terminal lists
    words += 2.0 * arena;
    words += 2.0 * nc + channels * nc * nc + 2.0 * np * nc;
    words += part * (nc + 1.0) + part * nc; // reach with totals, values
    words += 2.0 * np * 1000.0 * nc; // the parts' roots per evaluation pass
                                     // Each part's heads-up slots, blocks and work lists.
    let eq_blocks = n.min(2.0 * (hu + side_hu));
    words += 1.01 * n + 2.0 * (eq_blocks + hu + side_hu);
    if cfg.card_removal {
        words += part * 13.0 + channels * nc * nc + hu.max(1.0);
    }
    if cfg.realization == "leafnet" {
        words += g.leaf_terminals as f64 * (3.0 + 2.0 * nc);
        if cfg.leaf_net_3p.is_some() {
            words += g.leaf3_terminals as f64 * (4.0 + 3.0 * nc);
        }
    }
    if g.side_pot_terminals > 0 {
        words +=
            (2 * g.side_pot_terminals + 1 + 2 * g.side_pots) as f64 + side_mw.max(1.0) + nc * nc;
    }
    if let Some(crate::side_game::SideGame::SevenDeuce { suited, .. }) = &cfg.side_game {
        words += terms * (10.0 + np) + (if *suited { 2.0 } else { 1.0 }) * (1.0 + 2.0 * nc);
    } else if cfg.icm.is_some() || cfg.side_game.is_some() {
        // One winner for folds, two heads up and at most np in one pot.
        let masks = 1 << cfg.positions.len();
        let nested = winner_bound(cfg, masks - 1) as f64;
        let three = g.leaf3_terminals as f64;
        let other = mw - side_mw - three;
        let mut outcomes = terms - mw + hu + side_hu;
        let mut multi = 3.0 * three + other * np + side_mw * nested;
        let mut stack_off = false;
        if let Some(icm) = &cfg.icm {
            if icm.stack_off > 0.0 {
                outcomes += 2.0 * hu;
            }
            stack_off = icm.stack_off > 0.0 || icm.stack_off_3p.unwrap_or_default() > 0.0;
            if stack_off {
                multi += three * nested.min(4.0) + other * nested;
            }
        }
        let max_mw_pairs = np * (np - 1.0) / 2.0;
        let mut mw_pairs = 3.0 * three + (mw - three) * max_mw_pairs;
        let inflate_outcomes = cfg.unequal_stacks() && (multi - 3.0 * mw) * np * 4.0 > 25_000_000.0;
        let inflate_pairs = (mw - three) * (max_mw_pairs - 3.0) * 12.0 * 4.0 > 10_000_000.0;
        if inflate_outcomes || inflate_pairs {
            let mut counts = vec![0; masks];
            multiway_prices(
                cfg,
                super::super::root_state(cfg, cfg.positions.len()),
                &mut counts,
            );
            // Either nested pots, or one pot plus a possible stack-off.
            let (mut bound, mut exact_pairs) = (0usize, 0usize);
            for (live, &k) in counts.iter().enumerate() {
                if k == 0 {
                    continue;
                }
                let c = live.count_ones() as usize;
                let single = if stack_off { c } else { 0 };
                bound += k * (winner_bound(cfg, live) + single);
                exact_pairs += k * (c * (c - 1) / 2);
            }
            multi = multi.min(bound as f64);
            mw_pairs = mw_pairs.min(exact_pairs as f64);
        }
        outcomes += multi;
        let pairs_asked = 2.0 * (hu + side_hu) + mw_pairs;
        let table = nc * icm::ROW as f64;
        let max_chunks = (2 * *LADDER.last().unwrap()) as f64;
        // Matches IcmGpu::bytes plus per-part list padding and empty placeholders.
        // Squid, StandUp, and SeatPrize also route through IcmTables::build_side
        // and allocate split-pot tables whenever 2-player all-ins exist.
        words += terms * (9.0 + 4.0 * np)
            + (4 << 20) as f64 / 4.0
            + outcomes * np
            + pairs_asked * 12.0
            + (np + 1.0) * 2.0 * icm::RANGES as f64 * 2.0
            + 2.0 * max_chunks * icm::RANGES as f64
            + 24.0
            + table
            + terms * (np + 2.0)
            + 3.0 * table;
    }
    if side_mw == 0.0 {
        words += 3.0 * super::super::multiway::SAMPLES as f64 * nc;
    }
    if mw > 0.0 {
        let (union, seats) = (
            1.01 * g.multiway_tables as f64,
            1.01 * g.multiway_seat_tables as f64,
        );
        words += 1.01 * n + union + (union + seats) + union * np; // slots, blocks, work, compact maps
        words += (mw - side_mw).max(1.0) + 2.0 * part; // terminal list, flags and probabilities
        words += part * nc + part * (nc + 1.0); // normalized reaches, one sample of CDFs
        words += static_cdf::TABLE_WORDS as f64;
        if side_mw == 0.0 {
            words += 5.0 * part; // equal reaches
        }
    }
    (words * 4.0 + 4.0 + SLACK_BYTES as f64) / 1e6
}

/// The coupled model uses the same cut with prizes, side pots and the dial.
pub(super) fn supported(s: &PreflopSolver) -> Result<(), String> {
    if s.three_way.is_some() {
        return Err("large-game mode does not cover the exact 3-way table".into());
    }
    if s.multiway.is_none() {
        return Err("large-game mode needs the coupled multiway model".into());
    }
    if s.nodes.len().saturating_add(s.n) > u32::MAX as usize {
        return Err("large-game tables beyond 32-bit block indexing".into());
    }
    if s.nodes.iter().any(|nd| nd.actions.len() > MAX_NA) {
        return Err("a node has more than 16 actions".into());
    }
    if s.arena_len > u32::MAX as usize {
        return Err("arenas beyond the GPU engine's 32-bit arena indexing".into());
    }
    Ok(())
}

/// What large-game mode would do with `budget_mb` for this built game, one
/// row per cut that fits (diagnostics; no CUDA).
pub fn large_plan_report(s: &PreflopSolver, budget_mb: u64) -> serde_json::Value {
    let mut rows = Vec::new();
    if let Err(reason) = supported(s) {
        return serde_json::json!({ "supported": false, "reason": reason });
    }
    let lists = match Lists::build(s) {
        Ok(l) => l,
        Err(reason) => return serde_json::json!({ "supported": false, "reason": reason }),
    };
    let budget = (budget_mb as usize).saturating_mul(1_000_000);
    for &parts in LADDER.iter() {
        let plan = match Plan::build(s, &lists, parts) {
            Ok(p) => p,
            Err(reason) => {
                rows.push(serde_json::json!({"parts": parts, "error": reason}));
                continue;
            }
        };
        let fixed = match plan.fixed_bytes(s, &lists) {
            Ok(bytes) => bytes,
            Err(reason) => return serde_json::json!({ "supported": false, "reason": reason }),
        };
        let fit = plan.fit(s, &lists, budget, None).ok().flatten();
        rows.push(serde_json::json!({
            "parts": parts, "chunks": plan.chunks.len(),
            "top_nodes": plan.top_spans.iter().map(|x| x.1 as usize).sum::<usize>(),
            "part_roots": plan.frontier.1,
            "largest_part_nodes": plan.chunks.iter().map(|c| c.nodes).max().unwrap_or(0),
            "reach_blocks": plan.reach_blocks, "value_blocks": plan.value_blocks,
            "mw_union_max": plan.mw_union_max, "mw_capacity_max": plan.mw_capacity_max,
            "side_pot_terms_max": plan.sp_terms_max,
            "eq_union_max": plan.eq_union_max, "levels": plan.levels_total,
            "table_words": [plan.eq_slots.len(), plan.eq_blocks.len(), plan.eq_work.len(),
                plan.mw_slots.len(), plan.mw_blocks.len(), plan.mw_work.len(), plan.mw_compact.len()],
            "chunk_base": plan.chunk_base, "mw_terms_max": plan.mw_terms_max, "fixed_mb": fixed as f64 / 1e6,
            "least_mb": (fixed + plan.least_cdf_bytes(&lists)) as f64 / 1e6,
            "fit": fit.map(|f| serde_json::json!({"batch": f.batch, "eq_cache": f.eq_cache, "nets": f.nets, "need_mb": f.need_bytes as f64 / 1e6, "launches": f.launches})),
        }));
    }
    serde_json::json!({ "supported": true, "nodes": s.nodes.len(), "budget_mb": budget_mb,
        "prize_bytes": lists.prize_bytes, "side_pot_terms": lists.sp.count,
        "coupled_side_pot_terms": lists.sp.coupled, "policy_mb": large_policy_need_mb(s),
        "normal_least_mb": minimum_need_mb(s), "rows": rows })
}

// ---- the order of work ------------------------------------------------------

/// The steps a pass is made of. The card runs them (`OnDevice`); the plan
/// tests run the same order on a model of what each step reads and writes.
pub(super) trait Steps {
    fn init_root(&mut self) -> Result<(), String>;
    /// One level of decisions: each writes its children's reach blocks.
    fn down(&mut self, start: u32, count: u32, mode: i32) -> Result<(), String>;
    /// Totals of `count` reach blocks from `first`.
    fn mass(&mut self, first: usize, count: usize) -> Result<(), String>;
    fn eq_cache(&mut self, chunk: &Chunk, which: usize) -> Result<(), String>;
    fn icm_project(&mut self, _chunk: &Chunk) -> Result<(), String> {
        Ok(())
    }
    fn terminals(&mut self, chunk: &Chunk, p: i32, gate: i32) -> Result<(), String>;
    /// Run a learned net at the part's flops, on the average strategies'
    /// reaches, totals and equity cache.
    fn leaves(&mut self, chunk: &Chunk) -> Result<(), String>;
    /// One level of decisions: each reads its children's values.
    fn up(&mut self, start: u32, count: u32, p: i32, mode: i32) -> Result<(), String>;
    /// Keep the values of a part's roots for evaluation pass `seat_pass`.
    fn keep_roots(&mut self, plan: &Plan, chunk: &Chunk, seat_pass: usize) -> Result<(), String>;
    /// Put every part's roots of `seat_pass` back before the top runs.
    fn restore_roots(&mut self, plan: &Plan, seat_pass: usize) -> Result<(), String>;
    fn root_copy(&mut self, seat_pass: usize) -> Result<(), String>;
}

/// One full pass for traverser `p`, as `sweep`: the top's reaches, then
/// each part down, priced and back up, then the top's values.
pub(super) fn run_sweep<S: Steps>(
    plan: &Plan,
    steps: &mut S,
    np: usize,
    p: i32,
    mode: i32,
) -> Result<(), String> {
    steps.init_root()?;
    for &(start, count) in &plan.top_spans {
        steps.down(start, count, mode)?;
    }
    steps.mass(0, plan.chunk_base)?;
    let which = if mode == 0 { p as usize } else { np };
    for chunk in &plan.chunks {
        for &(start, count) in &chunk.spans {
            steps.down(start, count, mode)?;
        }
        steps.mass(plan.chunk_base, chunk.blocks as usize)?;
        steps.eq_cache(chunk, which)?;
        steps.icm_project(chunk)?;
        steps.terminals(chunk, p, 1)?;
        for &(start, count) in chunk.spans.iter().rev() {
            steps.up(start, count, p, mode)?;
        }
    }
    for &(start, count) in plan.top_spans.iter().rev() {
        steps.up(start, count, p, mode)?;
    }
    Ok(())
}

/// `queue_evaluation` in parts. Reaches of the average strategy are built
/// once per part; every seat's best response (`best[p]`: mode 2 or 3) and
/// average values run on them, and the part's root values wait until the
/// top is finished per seat and pass.
pub(super) fn run_evaluation<S: Steps>(
    plan: &Plan,
    steps: &mut S,
    np: usize,
    best: &[i32],
) -> Result<(), String> {
    average_top(plan, steps)?;
    evaluate_parts(plan, steps, np, best, 0..np)?;
    for (p, &br) in best.iter().enumerate() {
        for mode in [br, 1] {
            evaluate_top(plan, steps, p, mode)?;
            steps.root_copy(2 * p + usize::from(mode == 1))?;
        }
    }
    Ok(())
}

fn average_top<S: Steps>(plan: &Plan, steps: &mut S) -> Result<(), String> {
    steps.init_root()?;
    for &(start, count) in &plan.top_spans {
        steps.down(start, count, 1)?;
    }
    steps.mass(0, plan.chunk_base)
}

fn evaluate_parts<S: Steps>(
    plan: &Plan,
    steps: &mut S,
    np: usize,
    best: &[i32],
    seats: std::ops::Range<usize>,
) -> Result<(), String> {
    for chunk in &plan.chunks {
        for &(start, count) in &chunk.spans {
            steps.down(start, count, 1)?;
        }
        steps.mass(plan.chunk_base, chunk.blocks as usize)?;
        steps.eq_cache(chunk, np)?;
        steps.icm_project(chunk)?;
        for p in seats.clone() {
            // Average reaches are typically dense: avoid mask atomics here.
            steps.terminals(chunk, p as i32, 0)?;
            for (pass, mode) in [best[p], 1].into_iter().enumerate() {
                for &(start, count) in chunk.spans.iter().rev() {
                    steps.up(start, count, p as i32, mode)?;
                }
                steps.keep_roots(plan, chunk, 2 * p + pass)?;
            }
        }
    }
    Ok(())
}

fn evaluate_top<S: Steps>(plan: &Plan, steps: &mut S, p: usize, mode: i32) -> Result<(), String> {
    steps.restore_roots(plan, 2 * p + usize::from(mode == 1))?;
    for &(start, count) in plan.top_spans.iter().rev() {
        steps.up(start, count, p as i32, mode)?;
    }
    Ok(())
}

/// The average strategies' reaches part by part, for a refresh of a learned
/// net: `down(1, -1)` of the normal plan, with the net run at each part's
/// flops before the next part takes its blocks.
pub(super) fn run_average<S: Steps>(plan: &Plan, steps: &mut S, np: usize) -> Result<(), String> {
    average_top(plan, steps)?;
    for chunk in &plan.chunks {
        if chunk.leaf.1 == 0 && chunk.leaf3.1 == 0 {
            continue;
        }
        for &(start, count) in &chunk.spans {
            steps.down(start, count, 1)?;
        }
        steps.mass(plan.chunk_base, chunk.blocks as usize)?;
        steps.eq_cache(chunk, np)?;
        steps.leaves(chunk)?;
    }
    Ok(())
}

struct OnDevice<'a> {
    gpu: &'a mut PreflopGpu,
    prizes: &'a mut Prizes,
    stash: &'a mut CudaSlice<f32>,
    /// The net `leaves` runs; only a refresh has one.
    refresh: Option<Refresh>,
}

impl Steps for OnDevice<'_> {
    fn init_root(&mut self) -> Result<(), String> {
        self.gpu.lg_init_root()
    }
    fn down(&mut self, start: u32, count: u32, mode: i32) -> Result<(), String> {
        self.gpu.lg_down(start, count, mode)
    }
    fn mass(&mut self, first: usize, count: usize) -> Result<(), String> {
        self.gpu.lg_mass(first, count)
    }
    fn eq_cache(&mut self, chunk: &Chunk, which: usize) -> Result<(), String> {
        self.gpu.lg_eq_cache(&chunk.eq, which)
    }
    fn icm_project(&mut self, chunk: &Chunk) -> Result<(), String> {
        if let Prizes::Icm(icm) = self.prizes {
            icm.project(self.gpu, chunk)?;
        }
        Ok(())
    }
    fn terminals(&mut self, chunk: &Chunk, p: i32, gate: i32) -> Result<(), String> {
        self.gpu.lg_terminals(chunk, p, gate, self.prizes)
    }
    fn leaves(&mut self, chunk: &Chunk) -> Result<(), String> {
        let (leaf, leaf3) = (chunk.leaf, chunk.leaf3);
        match self.refresh {
            Some(Refresh::HeadsUp { replace, weight }) => self.gpu.eval_leaf_net(
                leaf.0 as usize,
                leaf.1 as usize,
                Some(&chunk.eq),
                replace,
                weight,
            ),
            Some(Refresh::ThreePlayers) => {
                self.gpu.eval_leaf3_net(leaf3.0 as usize, leaf3.1 as usize)
            }
            None => Err("no net to refresh in this pass".into()),
        }
    }
    fn up(&mut self, start: u32, count: u32, p: i32, mode: i32) -> Result<(), String> {
        self.gpu.lg_up(start, count, p, mode)
    }
    fn keep_roots(&mut self, plan: &Plan, chunk: &Chunk, seat_pass: usize) -> Result<(), String> {
        self.gpu.lg_stash(
            self.stash,
            plan,
            chunk.frontier.0 as usize,
            chunk.frontier.1 as usize,
            seat_pass,
            false,
        )
    }
    fn restore_roots(&mut self, plan: &Plan, seat_pass: usize) -> Result<(), String> {
        self.gpu.lg_stash(
            self.stash,
            plan,
            plan.frontier.0 as usize,
            plan.frontier.1 as usize,
            seat_pass,
            true,
        )
    }
    fn root_copy(&mut self, seat_pass: usize) -> Result<(), String> {
        self.gpu.lg_root_copy(seat_pass)
    }
}

// ---- device side -----------------------------------------------------------

/// A plan chosen for a budget, handed to the constructor.
pub(super) struct Selected {
    pub plan: Plan,
    pub fit: Fit,
    pub lists: Lists,
}

impl Plan {
    /// The value layout in the normal plan's shape. The level spans are the
    /// top's, then each part's.
    pub(super) fn take_values(&mut self) -> ValuePlan {
        let mut spans = self.top_spans.clone();
        for chunk in &self.chunks {
            spans.extend_from_slice(&chunk.spans);
        }
        ValuePlan {
            slots: std::mem::take(&mut self.val_slot),
            blocks: self.value_blocks,
            action_nodes: std::mem::take(&mut self.act_nodes),
            spans,
        }
    }

    /// Every part's heads-up cache and multiway slot tables, one after
    /// another (each part reads its own slice).
    pub(super) fn take_slot_tables(&mut self, np: usize) -> (EquityCachePlan, EquityCachePlan) {
        let eq = EquityCachePlan {
            slots: std::mem::take(&mut self.eq_slots),
            blocks: std::mem::take(&mut self.eq_blocks),
            work: std::mem::take(&mut self.eq_work),
            spans: vec![(0, 0); np + 1],
        };
        let mw = EquityCachePlan {
            slots: std::mem::take(&mut self.mw_slots),
            blocks: std::mem::take(&mut self.mw_blocks),
            work: std::mem::take(&mut self.mw_work),
            spans: vec![(0, 0); np + 1],
        };
        (eq, mw)
    }
}

/// Whole-tree prize passes would read other parts' reused reach blocks
/// and add corrections to reused value slots. Keep the immutable columns
/// resident and give the existing kernels views of the current part only.
enum Prizes {
    Chips,
    Icm(Box<Payouts>),
    Seven(Box<Seven>),
}

fn prize_module(
    gpu: &PreflopGpu,
    arch: &'static str,
    seven: bool,
) -> Result<Arc<crate::device::driver::CudaModule>, String> {
    use crate::device::nvrtc;
    static PTX: [std::sync::OnceLock<Result<nvrtc::Ptx, String>>; 2] =
        [const { std::sync::OnceLock::new() }; 2];
    let ptx = PTX[seven as usize]
        .get_or_init(|| {
            let source = if seven {
                include_str!("seven_deuce.cu")
            } else {
                icm::kernels(false)
            };
            nvrtc::compile_ptx_with_opts(
                source,
                nvrtc::CompileOptions {
                    arch: Some(arch),
                    ..Default::default()
                },
            )
            .map_err(e)
        })
        .clone()?;
    gpu._ctx.load_module(ptx).map_err(e)
}

/// The precompiled ICM tables of `gpu/icm.rs`, sliced per part so every
/// kernel only reads the live reach blocks of the current part. Pair odds
/// are worked out once per part into `d_odds` (reused across parts) without
/// caching inner sums across reused blocks.
struct Payouts {
    project: CudaFunction,
    prepare: CudaFunction,
    split: CudaFunction,
    d_order: CudaSlice<u32>,
    d_program: CudaSlice<u32>,
    d_step_start: CudaSlice<u32>,
    d_steps: CudaSlice<u32>,
    d_kinds: CudaSlice<i32>,
    d_sp_base: CudaSlice<u32>,
    d_way_start: CudaSlice<u32>,
    d_values: CudaSlice<f32>,
    d_weight: CudaSlice<f32>,
    d_pot: CudaSlice<f32>,
    d_gross: CudaSlice<f32>,
    d_commit: CudaSlice<f32>,
    d_wins: CudaSlice<f32>,
    d_pair_start: CudaSlice<u32>,
    d_pairs: CudaSlice<u32>,
    d_tie: CudaSlice<u32>,
    d_seconds: CudaSlice<u32>,
    d_odds: CudaSlice<f32>,
    d_keys: CudaSlice<u32>,
    d_from: CudaSlice<u32>,
    d_list: CudaSlice<u32>,
    order_starts: Vec<usize>,
    key_spans: Vec<std::ops::Range<usize>>,
    sec_spans: Vec<std::ops::Range<usize>>,
    split_count: u32,
    d_split_terms: CudaSlice<u32>,
    split_spans: Vec<std::ops::Range<usize>>,
    d_split: CudaSlice<f32>,
    d_bal: CudaSlice<f32>,
    d_ties: CudaSlice<f32>,
    d_deals: CudaSlice<f32>,
    d_tied: CudaSlice<f32>,
}

impl Payouts {
    #[cfg(test)]
    fn uploaded(&self) -> usize {
        let whole = [
            &self.d_order,
            &self.d_program,
            &self.d_step_start,
            &self.d_steps,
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
            &self.d_ties,
            &self.d_deals,
            &self.d_tied,
        ];
        let numbers = whole.iter().map(|d| d.len()).sum::<usize>()
            + real.iter().map(|d| d.len()).sum::<usize>()
            + self.d_kinds.len();
        numbers * 4
    }

    fn new(
        gpu: &PreflopGpu,
        s: &PreflopSolver,
        plan: &Plan,
        sources: &[u32],
        arch: &'static str,
        sp: &SidePots,
        flat: crate::preflop::icm::IcmFlat,
    ) -> Result<Self, String> {
        if plan.reach_blocks > icm::NONE as usize / 2 {
            return Err("too many ranges to number in 32 bits; solving on CPU".into());
        }
        let module = prize_module(gpu, arch, false)?;
        // Merge the two sorted side-pot runs with the ordered ICM list.
        let mut next = [0, sp.coupled];
        let mut sp_base = vec![0u32; flat.nodes.len()];
        for (t, &nd) in flat.nodes.iter().enumerate() {
            if flat.kinds[t] == 2 {
                let i = &mut next[usize::from(!coupled_terminal(s, &s.nodes[nd as usize]))];
                if sp.terms.get(*i) != Some(&nd) {
                    return Err("ICM side pots are not in terminal order".into());
                }
                sp_base[t] = sp.start[*i];
                *i += 1;
            }
        }
        let mut ranges = Vec::with_capacity(plan.chunks.len());
        let mut order_starts = Vec::with_capacity(plan.chunks.len());
        let mut order_at = 0usize;
        for c in &plan.chunks {
            let (at, count) = (c.terms.0 as usize, c.terms.1 as usize);
            ranges.push(at..at + count);
            order_starts.push(order_at);
            order_at += count * s.n;
        }
        let work = icm::Work::for_ranges(s, &flat, &ranges)?;
        debug_assert!(
            (work.steps.all.len() + work.steps.start.len()) * 4 <= (4 << 20),
            "ICM steps table exceeded the 4 MB budget in IcmGpu::bytes"
        );
        let (way_start, values) = icm::pack_values(s, &flat);

        // Pair plans are built per part so reused reach blocks never alias
        // across parts, while `d_odds` only holds the largest part's pairs.
        let mut pair_start = Vec::with_capacity(flat.nodes.len());
        let mut pairs = Vec::new();
        let mut tie = Vec::with_capacity(flat.nodes.len());
        let mut seconds = Vec::new();
        let mut lists = icm::Lists::default();
        let mut key_spans = Vec::with_capacity(plan.chunks.len());
        let mut sec_spans = Vec::with_capacity(plan.chunks.len());
        let mut max_chunk_pairs = 0usize;
        for range in &ranges {
            let cp = icm::PairPlan::new_range(s, &flat, sources, range.clone());
            let pair_base = pairs.len() as u32;
            pair_start.extend(cp.start.iter().map(|&x| x + pair_base));
            pairs.extend_from_slice(&cp.pairs);
            tie.extend_from_slice(&cp.tie);
            let sec_start = seconds.len();
            seconds.extend_from_slice(&cp.seconds);
            sec_spans.push(sec_start..seconds.len());
            max_chunk_pairs = max_chunk_pairs.max(cp.seconds.len());
            key_spans.push(lists.push_all(&cp));
        }
        lists.finish();

        let (mut ties, mut deals, mut tied) = (vec![0f32], vec![0f32], vec![0f32]);
        let mut split_terms = Vec::new();
        let mut split_spans = vec![0..0; plan.chunks.len() * s.n];
        if !flat.split_terms.is_empty() {
            let (n, chance) = (NUM_CLASSES, &crate::preflop::equity::TieTable::standard().t);
            let weights = s
                .cfg
                .card_removal
                .then(crate::preflop::removal::weights_by_opponent);
            let deal = |j: usize, h: usize| weights.map_or(1.0, |w| w[j * n + h]);
            ties = icm::padded(|h, j| chance[j * n + h]);
            deals = icm::padded(deal);
            tied = icm::padded(|j, h| chance[j * n + h] * deal(j, h));
            for (ci, range) in ranges.iter().enumerate() {
                let (sa, sn) = range_in(&flat.split_terms, range.start, range.end);
                let chunk_splits = &flat.split_terms[sa as usize..(sa + sn) as usize];
                for p in 0..s.n {
                    let start = split_terms.len();
                    split_terms.extend(chunk_splits.iter().copied().filter(|&t| {
                        let live = s.nodes[flat.nodes[t as usize] as usize].live;
                        live & (1 << p) != 0 && flat.split[t as usize * s.n + p] != 0.
                    }));
                    split_spans[ci * s.n + p] = start..split_terms.len();
                }
            }
        }
        let u = |x: &[u32]| {
            gpu.stream
                .clone_htod(if x.is_empty() { &[0u32][..] } else { x })
                .map_err(e)
        };
        let f = |x: &[f32]| {
            gpu.stream
                .clone_htod(if x.is_empty() { &[0f32][..] } else { x })
                .map_err(e)
        };
        Ok(Self {
            project: module.load_function("pf_icm_project").map_err(e)?,
            prepare: module.load_function("pf_icm_prepare").map_err(e)?,
            split: module.load_function("pf_icm_split").map_err(e)?,
            d_order: u(&work.order)?,
            d_program: u(&work.program)?,
            d_step_start: u(&work.steps.start)?,
            d_steps: u(&work.steps.all)?,
            d_kinds: gpu
                .stream
                .clone_htod(if flat.kinds.is_empty() {
                    &[0i32][..]
                } else {
                    &flat.kinds
                })
                .map_err(e)?,
            d_sp_base: u(&sp_base)?,
            d_way_start: u(&way_start)?,
            d_values: f(&values)?,
            d_weight: f(&flat.weight)?,
            d_pot: f(&flat.pot)?,
            d_gross: f(&flat.gross)?,
            d_commit: f(&flat.commit)?,
            d_wins: f(&flat.wins)?,
            d_pair_start: u(&pair_start)?,
            d_pairs: u(&pairs)?,
            d_tie: u(&tie)?,
            d_seconds: u(&seconds)?,
            d_odds: gpu.stream.alloc_zeros(max_chunk_pairs.max(1)).map_err(e)?,
            d_keys: u(&lists.keys)?,
            d_from: u(&lists.from)?,
            d_list: u(&lists.list)?,
            order_starts,
            key_spans,
            sec_spans,
            split_count: flat.split_terms.len() as u32,
            d_split_terms: u(&split_terms)?,
            split_spans,
            d_split: f(&flat.split)?,
            d_bal: f(&icm::padded(|h, j| flat.bal[j * NUM_CLASSES + h]))?,
            d_ties: f(&ties)?,
            d_deals: f(&deals)?,
            d_tied: f(&tied)?,
        })
    }

    fn project(&mut self, g: &mut PreflopGpu, c: &Chunk) -> Result<(), String> {
        let span = self.key_spans[c.index].clone();
        if span.is_empty() {
            return Ok(());
        }
        let sec = self.sec_spans[c.index].clone();
        let count = span.len() as i32;
        let keys = self.d_keys.slice(span.clone());
        let from = self.d_from.slice(span.start..span.end + 1);
        let seconds = self.d_seconds.slice(sec);
        unsafe {
            g.stream
                .launch_builder(&self.project)
                .arg(&count)
                .arg(&keys)
                .arg(&from)
                .arg(&self.d_list)
                .arg(&seconds)
                .arg(&self.d_bal)
                .arg(&self.d_ties)
                .arg(&g.d_reach)
                .arg(&g.d_reach_mass)
                .arg(&mut self.d_odds)
                .launch(LaunchConfig {
                    grid_dim: (span.len().div_ceil(icm::RANGES) as u32, 1, 1),
                    block_dim: (192, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
        }
        Ok(())
    }

    fn prepare(&self, g: &mut PreflopGpu, p: i32, c: &Chunk) -> Result<(), String> {
        let count = c.terms.1;
        if count == 0 {
            return Ok(());
        }
        let first = self.order_starts[c.index] + p as usize * count as usize;
        let order = self.d_order.slice(first..first + count as usize);
        let program = self.d_program.slice(first..first + count as usize);
        let count_i = count as i32;
        let has_split = i32::from(self.split_count > 0);
        unsafe {
            g.stream
                .launch_builder(&self.prepare)
                .arg(&count_i)
                .arg(&p)
                .arg(&g.np)
                .arg(&order)
                .arg(&program)
                .arg(&self.d_step_start)
                .arg(&self.d_steps)
                .arg(&g.d_terms)
                .arg(&self.d_kinds)
                .arg(&self.d_sp_base)
                .arg(&self.d_way_start)
                .arg(&self.d_values)
                .arg(&g.d_live)
                .arg(&g.d_reach_src)
                .arg(&g.d_reach_mass)
                .arg(&self.d_weight)
                .arg(&self.d_pot)
                .arg(&self.d_commit)
                .arg(&self.d_wins)
                .arg(&has_split)
                .arg(&self.d_split)
                .arg(&self.d_gross)
                .arg(&self.d_pair_start)
                .arg(&self.d_pairs)
                .arg(&self.d_tie)
                .arg(&self.d_odds)
                .arg(&mut g.d_pots)
                .arg(&mut g.d_potg)
                .arg(&mut g.d_inv)
                .arg(&mut g.d_sp_amount)
                .launch(LaunchConfig {
                    grid_dim: (count.div_ceil(128), 1, 1),
                    block_dim: (128, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
        }
        Ok(())
    }

    fn split(&self, g: &mut PreflopGpu, p: i32, c: &Chunk) -> Result<(), String> {
        let span = self.split_spans[c.index * g.np as usize + p as usize].clone();
        if span.is_empty() {
            return Ok(());
        }
        let count = span.len() as i32;
        let terms = self.d_split_terms.slice(span.clone());
        unsafe {
            g.stream
                .launch_builder(&self.split)
                .arg(&terms)
                .arg(&count)
                .arg(&p)
                .arg(&g.np)
                .arg(&g.d_terms)
                .arg(&self.d_split)
                .arg(&g.d_live)
                .arg(&self.d_deals)
                .arg(&self.d_tied)
                .arg(&g.d_reach_src)
                .arg(&g.d_reach)
                .arg(&g.d_reach_mass)
                .arg(&g.d_val_slot)
                .arg(&mut g.d_val)
                .launch(LaunchConfig {
                    grid_dim: (span.len().div_ceil(icm::RANGES) as u32, 1, 1),
                    block_dim: (192, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
        }
        Ok(())
    }
}

/// Seven-deuce is the card-dependent side game. The prize kernel reads
/// global correction offsets, including the three-player net's high bit.
struct Seven {
    prize: CudaFunction,
    amount: f32,
    classes: CudaSlice<i32>,
    beats: CudaSlice<f32>,
    weight: CudaSlice<f32>,
    nodes: CudaSlice<u32>,
    decided: CudaSlice<i32>,
    live: CudaSlice<u32>,
    payers: CudaSlice<u32>,
    corr_at: CudaSlice<u32>,
    gain: CudaSlice<f32>,
    pot: CudaSlice<f32>,
    play: CudaSlice<f32>,
}

impl Seven {
    fn new(gpu: &PreflopGpu, s: &PreflopSolver, arch: &'static str) -> Result<Self, String> {
        let game = s.seven_deuce.as_ref().ok_or("seven-deuce game missing")?;
        let module = prize_module(gpu, arch, true)?;
        let weight = if s.cfg.card_removal {
            let w = crate::preflop::removal::weights();
            game.classes
                .iter()
                .flat_map(|&k| &w[k * NUM_CLASSES..(k + 1) * NUM_CLASSES])
                .copied()
                .collect()
        } else {
            vec![1.; game.classes.len() * NUM_CLASSES]
        };
        let corr = |node, q| {
            s.leaf_correction_start(node, q)
                .map(|x| x as u32)
                .or_else(|| {
                    s.leaf3_correction_start(node, q)
                        .map(|x| x as u32 | (1 << 31))
                })
                .unwrap_or(u32::MAX)
        };
        let stakes = &game.stakes;
        let u = |x: Vec<u32>| gpu.stream.clone_htod(&x).map_err(e);
        let i = |x: Vec<i32>| gpu.stream.clone_htod(&x).map_err(e);
        let f = |x: Vec<f32>| gpu.stream.clone_htod(&x).map_err(e);
        Ok(Self {
            prize: module.load_function("pf_seven_deuce").map_err(e)?,
            amount: game.amount,
            classes: i(game.classes.iter().map(|&x| x as i32).collect())?,
            beats: gpu.stream.clone_htod(&game.beats).map_err(e)?,
            weight: f(weight)?,
            nodes: u(stakes.iter().map(|x| x.node).collect())?,
            decided: i(stakes.iter().map(|x| x.decided as i32).collect())?,
            live: u(stakes.iter().map(|x| x.live).collect())?,
            payers: u(stakes.iter().map(|x| x.payers).collect())?,
            corr_at: u(stakes
                .iter()
                .flat_map(|x| (0..s.n).map(move |q| corr(x.node as usize, q)))
                .collect())?,
            gain: f(stakes.iter().map(|x| x.gain).collect())?,
            pot: f(stakes
                .iter()
                .map(|x| s.nodes[x.node as usize].pot as f32)
                .collect())?,
            play: f(stakes
                .iter()
                .flat_map(|x| [x.flop.lift, x.flop.learned, x.flop.extra, x.flop.slope])
                .collect())?,
        })
    }

    fn add(&self, g: &mut PreflopGpu, p: i32, c: &Chunk) -> Result<(), String> {
        let (at, count) = c.seven;
        if count == 0 {
            return Ok(());
        }
        let (a, b) = (at as usize, (at + count) as usize);
        let np = g.np as usize;
        let rank = g
            .removal
            .as_ref()
            .map_or(&g.d_reach_mass, |r| &r.d_rank_mass);
        let corr3 = g.leaf3.as_ref().map_or(&g.d_leaf_corr, |l| &l.d_corr);
        unsafe {
            g.stream
                .launch_builder(&self.prize)
                .arg(&count)
                .arg(&p)
                .arg(&g.np)
                .arg(&self.amount)
                .arg(&(self.classes.len() as i32))
                .arg(&i32::from(g.removal.is_some()))
                .arg(&self.classes)
                .arg(&self.beats)
                .arg(&self.weight)
                .arg(&self.nodes.slice(a..b))
                .arg(&self.decided.slice(a..b))
                .arg(&self.live.slice(a..b))
                .arg(&self.payers.slice(a..b))
                .arg(&self.corr_at.slice(a * np..b * np))
                .arg(&g.d_leaf_corr)
                .arg(corr3)
                .arg(&self.gain.slice(a..b))
                .arg(&self.pot.slice(a..b))
                .arg(&self.play.slice(4 * a..4 * b))
                .arg(&g.d_inv)
                .arg(&g.d_reach_src)
                .arg(&g.d_reach)
                .arg(&g.d_reach_mass)
                .arg(rank)
                .arg(&g.d_val_slot)
                .arg(&mut g.d_val)
                .launch(LaunchConfig {
                    block_dim: (192, 1, 1),
                    ..PreflopGpu::cfg(count)
                })
                .map_err(e)?;
        }
        Ok(())
    }
}

/// What a large-game engine keeps beside the normal plan's buffers.
pub(super) struct Device {
    /// The cut: spans, per-part ranges and slot-table offsets. Its big
    /// tables were moved to the card by the constructor.
    pub(super) plan: Plan,
    pub(super) fit: Fit,
    /// The parts' root values per evaluation pass: [2 x seat + pass][root][class].
    d_stash: CudaSlice<f32>,
    prizes: Prizes,
    /// Constrained best response for locks and for a modelled seat's free role.
    best: Vec<i32>,
}

/// The kernels that build the CDF of equal opponent reaches once (exact_reuse.rs),
/// on the packed tables (static_cdf.rs), with room for the largest part.
pub(super) struct Sharing {
    classify: CudaFunction,
    writer: CudaFunction,
    terminal: CudaFunction,
    d_table: CudaSlice<u32>,
    d_aliases: CudaSlice<u32>,
}

impl PreflopGpu {
    /// Put the packed CDF tables and their kernels beside a large-game engine
    /// (the constructor sized its CDF buffer for them). They do the normal
    /// kernels' arithmetic in the same order, so values keep every bit.
    pub(super) fn pack_large(&mut self, s: &PreflopSolver) -> Result<(), String> {
        if self.use_multiway == 0 {
            return Ok(());
        }
        let deck = s.multiway.as_ref().ok_or("sample tables missing")?;
        let sides = self.sp_ncoupled > 0;
        let batch = self.mw_batch as usize;
        let (prefix, hand, offsets, stride) = if sides {
            static_cdf::ordinary::side_pot_tables(deck, batch)
        } else {
            static_cdf::host_tables(deck, batch)
        };
        let capacity = self.d_mw_normalized.len() / NUM_CLASSES;
        if self.d_mw_cdf.len() != capacity * stride as usize {
            return Err("large-game mode: the CDF buffer does not hold the packed rows".into());
        }
        let module = self
            ._ctx
            .load_module(static_cdf::ordinary::compiled(&self._ctx, sides)?)
            .map_err(e)?;
        let func = |name: &str| module.load_function(name).map_err(e);
        // The side-pot reader has no alias argument. Both readers must
        // find the same physical row at every compact slot.
        if !sides {
            self.large_sharing = Some(Sharing {
                classify: func("pf_exact_reuse_classify")?,
                writer: func("pf_static_cdf")?,
                terminal: func("pf_static_terminal")?,
                d_table: self
                    .stream
                    .alloc_zeros(share_table_len(capacity))
                    .map_err(e)?,
                d_aliases: self.stream.alloc_zeros(capacity).map_err(e)?,
            });
        }
        self.static_cdf = Some(static_cdf::Packed {
            side_pots: sides
                .then(|| func("pf_ordinary_static_side_pots"))
                .transpose()?,
            prefix: self.stream.clone_htod(&prefix).map_err(e)?,
            hand: self.stream.clone_htod(&hand).map_err(e)?,
            offsets: self.stream.clone_htod(&offsets).map_err(e)?,
            writer: func(if sides {
                "pf_side_pot_cdf"
            } else {
                "pf_ordinary_static_cdf"
            })?,
            terminal: func("pf_ordinary_static_terminal")?,
            stride,
            original_bytes: capacity * self.mw_batch as usize * (NUM_CLASSES + 1) * 4,
        });
        Ok(())
    }
}

impl Device {
    pub(super) fn new(
        gpu: &PreflopGpu,
        selected: Selected,
        s: &PreflopSolver,
        arch: &'static str,
        sp: &SidePots,
        sources: &[u32],
    ) -> Result<Self, String> {
        let prizes = if let Some(icm) = &s.icm {
            let flat = icm
                .flat(s)
                .ok_or("an ICM terminal has more than eight pots")?;
            if flat.nodes != selected.lists.terms {
                return Err("ICM terminals are not in tree order".into());
            }
            Prizes::Icm(Box::new(Payouts::new(
                gpu,
                s,
                &selected.plan,
                sources,
                arch,
                sp,
                flat,
            )?))
        } else if s.seven_deuce.as_ref().is_some_and(|g| !g.stakes.is_empty()) {
            Prizes::Seven(Box::new(Seven::new(gpu, s, arch)?))
        } else {
            Prizes::Chips
        };
        let roots = (selected.plan.frontier.1 as usize).max(1);
        let d_stash = gpu
            .stream
            .alloc_zeros::<f32>(2 * gpu.np as usize * roots * NUM_CLASSES)
            .map_err(e)?;
        Ok(Self {
            plan: selected.plan,
            fit: selected.fit,
            d_stash,
            prizes,
            best: (0..gpu.np as usize)
                .map(|p| {
                    if gpu.constrained_br[p]
                        || gpu.rnr.as_ref().is_some_and(|r| r.seats.contains(&p))
                    {
                        3
                    } else {
                        2
                    }
                })
                .collect(),
        })
    }
}

/// How a large-game engine was cut, for logs and tests.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LargeGameInfo {
    pub parts: usize,
    pub chunks: usize,
    pub multiway_batch: usize,
    pub hu_equity_cache: bool,
    /// Refreshes of the learned nets run on the card.
    pub nets_on_card: bool,
    pub need_mb: f64,
}

impl PreflopGpu {
    /// Large-game mode for a game the normal plan cannot hold in
    /// `budget_mb`: the same kernels, the tree worked through in parts.
    pub fn new_large(s: &PreflopSolver, budget_mb: u64) -> Result<Self, String> {
        Self::new_large_with(s, budget_mb, None, None)
    }

    /// `parts` pins the cut and `forced` the multiway batch and heads-up
    /// cache choice, so a test can compare with a normal plan of the same.
    pub(super) fn new_large_with(
        s: &PreflopSolver,
        budget_mb: u64,
        parts: Option<usize>,
        forced: Option<(usize, bool)>,
    ) -> Result<Self, String> {
        supported(s)?;
        let lists = Lists::build(s)?;
        let (plan, fit) = match parts {
            Some(parts) => {
                let plan = Plan::build(s, &lists, parts)?;
                let budget = (budget_mb as usize).saturating_mul(1_000_000);
                let fit = plan.fit(s, &lists, budget, forced)?.ok_or_else(|| {
                    format!("large-game mode in {parts} parts does not fit {budget_mb} MB")
                })?;
                (plan, fit)
            }
            None => choose(s, &lists, budget_mb)?,
        };
        println!(
            "preflop gpu: large-game mode, tree in {} parts (largest {} of {} nodes), {}-sample multiway batches, HU cache {}, learned nets on the {}, ~{:.0} MB VRAM",
            plan.chunks.len(), plan.chunks.iter().map(|c| c.nodes).max().unwrap_or(0), s.nodes.len(),
            fit.batch, fit.eq_cache, if fit.nets { "card" } else { "host" }, fit.need_bytes as f64 / 1e6
        );
        Self::construct(
            s,
            budget_mb,
            true,
            false,
            false,
            false,
            None,
            false,
            WholeTree::Plain,
            Some(Selected { plan, fit, lists }),
        )
    }

    /// Large-game mode with the cut, the multiway batch and the heads-up
    /// cache choice pinned (benchmarks; like-for-like checks against a
    /// normal plan, whose choices `layout` reports).
    pub fn new_large_pinned(
        s: &PreflopSolver,
        budget_mb: u64,
        parts: Option<usize>,
        pinned: Option<(usize, bool)>,
    ) -> Result<Self, String> {
        Self::new_large_with(s, budget_mb, parts, pinned)
    }

    /// Samples per multiway CDF batch and whether the heads-up equity cache
    /// is on: the two choices that set the rounding of a solve.
    pub fn layout(&self) -> (usize, bool) {
        (self.mw_batch as usize, self.use_eq_cache != 0)
    }

    /// Some when this engine runs in large-game mode.
    pub fn large_game(&self) -> Option<LargeGameInfo> {
        self.large.as_ref().map(|l| LargeGameInfo {
            parts: l.plan.parts,
            chunks: l.plan.chunks.len(),
            multiway_batch: l.fit.batch,
            hu_equity_cache: l.fit.eq_cache,
            nets_on_card: l.fit.nets,
            need_mb: l.fit.need_bytes as f64 / 1e6,
        })
    }

    fn with_large(
        &mut self,
        run: impl FnOnce(&Plan, &mut OnDevice<'_>, &[i32]) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut large = self.large.take().ok_or("large-game state missing")?;
        let mut steps = OnDevice {
            gpu: self,
            prizes: &mut large.prizes,
            stash: &mut large.d_stash,
            refresh: None,
        };
        let result = run(&large.plan, &mut steps, &large.best);
        self.large = Some(large);
        result
    }

    pub(super) fn large_sweep(&mut self, p: i32, mode: i32) -> Result<(), String> {
        self.with_large(|plan, steps, best| run_sweep(plan, steps, best.len(), p, mode))
    }

    pub(super) fn large_refresh(&mut self, refresh: Refresh) -> Result<(), String> {
        self.with_large(|plan, steps, best| {
            steps.refresh = Some(refresh);
            run_average(plan, steps, best.len())
        })
    }

    pub(super) fn large_queue_evaluation(&mut self) -> Result<(), String> {
        self.with_large(|plan, steps, best| run_evaluation(plan, steps, best.len(), best))
    }

    // The trust dial swaps policies for each role. Its evaluation asks for
    // individual seats and reads d_val at the root after each up pass.
    pub(super) fn large_role_down(&mut self) -> Result<(), String> {
        self.with_large(|plan, steps, _| average_top(plan, steps))
    }

    pub(super) fn large_role_terminals(&mut self, p: usize) -> Result<(), String> {
        self.with_large(|plan, steps, best| evaluate_parts(plan, steps, best.len(), best, p..p + 1))
    }

    pub(super) fn large_role_up(&mut self, p: usize, mode: i32) -> Result<(), String> {
        self.with_large(|plan, steps, best| {
            debug_assert!(mode == 1 || mode == best[p]);
            evaluate_top(plan, steps, p, mode)
        })
    }

    /// Keep (or put back) the values of `count` part roots from value slot
    /// `first`, for one seat's evaluation pass.
    fn lg_stash(
        &mut self,
        stash: &mut CudaSlice<f32>,
        plan: &Plan,
        first: usize,
        count: usize,
        seat_pass: usize,
        restore: bool,
    ) -> Result<(), String> {
        let nc = NUM_CLASSES;
        let (roots_at, roots) = (plan.frontier.0 as usize, plan.frontier.1 as usize);
        let at = (seat_pass * roots + (first - roots_at)) * nc;
        if restore {
            let kept = stash.slice(at..at + count * nc);
            let mut values = self.d_val.slice_mut(first * nc..(first + count) * nc);
            self.stream.memcpy_dtod(&kept, &mut values).map_err(e)
        } else {
            let values = self.d_val.slice(first * nc..(first + count) * nc);
            let mut keep = stash.slice_mut(at..at + count * nc);
            self.stream.memcpy_dtod(&values, &mut keep).map_err(e)
        }
    }

    fn lg_root_copy(&mut self, seat_pass: usize) -> Result<(), String> {
        let nc = NUM_CLASSES;
        let root = self.d_val.slice(0..nc);
        let mut dst = self
            .d_eval_roots
            .slice_mut(seat_pass * nc..(seat_pass + 1) * nc);
        self.stream.memcpy_dtod(&root, &mut dst).map_err(e)
    }

    fn lg_init_root(&mut self) -> Result<(), String> {
        unsafe {
            self.stream
                .launch_builder(&self.f_init)
                .arg(&self.d_cprob)
                .arg(&mut self.d_reach)
                .arg(&self.np)
                .launch(Self::cfg(4))
                .map_err(e)?;
        }
        Ok(())
    }

    /// `down` for one level span.
    fn lg_down(&mut self, start: u32, count: u32, mode: i32) -> Result<(), String> {
        if count == 0 {
            return Ok(());
        }
        let (start, count) = (start as i32, count as i32);
        unsafe {
            self.stream
                .launch_builder(&self.f_down)
                .arg(&self.d_act_nodes)
                .arg(&start)
                .arg(&count)
                .arg(&self.d_actor)
                .arg(&self.d_na)
                .arg(&self.d_off)
                .arg(&self.d_cstart)
                .arg(&self.d_children)
                .arg(&self.d_regrets)
                .arg(&self.d_strat)
                .arg(&self.d_src)
                .arg(&self.d_foff)
                .arg(&self.d_forced)
                .arg(&self.d_reach_src)
                .arg(&mut self.d_reach)
                .arg(&self.np)
                .arg(&mode)
                .launch(Self::cfg(count as u32))
                .map_err(e)?;
        }
        Ok(())
    }

    /// Reach totals (and the blockers' rank masses) of `count` blocks from
    /// `first`: the top's once per pass, a part's after its down sweep.
    fn lg_mass(&mut self, first: usize, count: usize) -> Result<(), String> {
        if count == 0 {
            return Ok(());
        }
        let nc = NUM_CLASSES;
        let reach = self.d_reach.slice(first * nc..(first + count) * nc);
        let mut mass = self.d_reach_mass.slice_mut(first..first + count);
        unsafe {
            self.stream
                .launch_builder(&self.f_reach_mass)
                .arg(&reach)
                .arg(&mut mass)
                .launch(LaunchConfig {
                    block_dim: (128, 1, 1),
                    ..Self::cfg(count as u32)
                })
                .map_err(e)?;
            if let Some(r) = &mut self.removal {
                let blocks = count as u32;
                let mut rank = r.d_rank_mass.slice_mut(first * 13..(first + count) * 13);
                self.stream
                    .launch_builder(&r.f_rank_mass)
                    .arg(&reach)
                    .arg(&blocks)
                    .arg(&mut rank)
                    .launch(LaunchConfig {
                        grid_dim: (blocks.div_ceil(4), 1, 1),
                        block_dim: (128, 1, 1),
                        shared_mem_bytes: 0,
                    })
                    .map_err(e)?;
            }
        }
        Ok(())
    }

    /// `refresh_eq_cache` for one part's slots.
    fn lg_eq_cache(&mut self, t: &Tables, which: usize) -> Result<(), String> {
        if self.use_eq_cache == 0 {
            return Ok(());
        }
        let (start, count) = t.spans[which];
        if count == 0 {
            return Ok(());
        }
        let nc = NUM_CLASSES;
        let stride = t.union * nc;
        let work = self.d_eq_work.slice(t.work_at..t.work_at + t.work_len);
        let blocks = self.d_eq_blocks.slice(t.blocks_at..t.blocks_at + t.union);
        unsafe {
            for channel in 0..self.eq_channels {
                let at = channel * nc * nc;
                let tables = self.removal.as_ref().map_or(&self.d_eq, |r| &r.d_eq_w);
                let table = tables.slice(at..at + nc * nc);
                let mut cache = self
                    .d_eq_cache
                    .slice_mut(channel * stride..(channel + 1) * stride);
                self.stream
                    .launch_builder(&self.f_equities)
                    .arg(&work)
                    .arg(&start)
                    .arg(&blocks)
                    .arg(&table)
                    .arg(&self.d_reach)
                    .arg(&self.d_reach_mass)
                    .arg(&mut cache)
                    .launch(Self::cfg(count))
                    .map_err(e)?;
            }
        }
        Ok(())
    }

    /// `terminals_masked` for one part's terminals, in the same order:
    /// payout coefficients, ordinary and side pots, split correction,
    /// multiway, three-player net, seven-deuce, blockers' rescale.
    fn lg_terminals(
        &mut self,
        chunk: &Chunk,
        p: i32,
        gate: i32,
        prizes: &Prizes,
    ) -> Result<(), String> {
        let nc = NUM_CLASSES;
        let (t0, tn) = (chunk.terms.0 as usize, chunk.terms.1 as usize);
        if tn == 0 {
            return Ok(());
        }
        if let Prizes::Icm(icm) = prizes {
            icm.prepare(self, p, chunk)?;
        }
        let terms = self.d_terms.slice(t0..t0 + tn);
        let tcount = tn as i32;
        let eq_slots = self
            .d_eq_slots
            .slice(chunk.eq.slots_at..chunk.eq.slots_at + chunk.eq.nblocks);
        let stride = (chunk.eq.union * nc) as u64;
        let term_flags = self.use_multiway | if self.removal.is_some() { 2 } else { 0 };
        unsafe {
            self.stream
                .launch_builder(&self.f_terminal)
                .arg(&terms)
                .arg(&tcount)
                .arg(&p)
                .arg(&self.np)
                .arg(&self.d_kind)
                .arg(&self.d_live)
                .arg(&self.d_winner)
                .arg(&self.d_potf)
                .arg(&self.d_pots)
                .arg(&self.d_inv)
                .arg(&self.d_rw)
                .arg(&self.d_potg)
                .arg(&self.d_calib)
                .arg(&self.d_cbase)
                .arg(&self.clip_lo)
                .arg(&self.clip_hi)
                .arg(&self.d_eq)
                .arg(&self.d_reach_src)
                .arg(&self.d_reach)
                .arg(&self.d_reach_mass)
                .arg(&eq_slots)
                .arg(&self.d_eq_cache)
                .arg(&self.use_eq_cache)
                .arg(&stride)
                .arg(&term_flags)
                .arg(&self.d_val_slot)
                .arg(&mut self.d_val)
                .launch(Self::cfg(tn as u32))
                .map_err(e)?;
            if let Some(r) = &self.removal {
                let (h0, hn) = (chunk.hu.0 as usize, chunk.hu.1 as usize);
                if hn > 0 {
                    let hu = r.d_hu_terms.slice(h0..h0 + hn);
                    let count = hn as i32;
                    self.stream
                        .launch_builder(&r.f_heads_up)
                        .arg(&hu)
                        .arg(&count)
                        .arg(&p)
                        .arg(&self.np)
                        .arg(&self.d_live)
                        .arg(&self.d_pots)
                        .arg(&self.d_inv)
                        .arg(&self.d_rw)
                        .arg(&self.d_potg)
                        .arg(&self.d_calib)
                        .arg(&self.d_cbase)
                        .arg(&self.clip_lo)
                        .arg(&self.clip_hi)
                        .arg(&r.d_eq_w)
                        .arg(&self.d_reach_src)
                        .arg(&self.d_reach)
                        .arg(&self.d_reach_mass)
                        .arg(&r.d_rank_mass)
                        .arg(&eq_slots)
                        .arg(&self.d_eq_cache)
                        .arg(&self.use_eq_cache)
                        .arg(&stride)
                        .arg(&self.d_val_slot)
                        .arg(&mut self.d_val)
                        .launch(LaunchConfig {
                            grid_dim: (hn as u32, 1, 1),
                            block_dim: (192, 1, 1),
                            shared_mem_bytes: 0,
                        })
                        .map_err(e)?;
                }
            }
            // SidePots::start is absolute. Slice it together with its node
            // list, including the sentinel, but leave amounts and masks whole.
            for (at, count) in chunk.sp {
                if count == 0 {
                    continue;
                }
                let first = at as usize;
                let end = first + count as usize;
                let nodes = self.d_sp_terms.slice(first..end);
                let starts = self.d_sp_start.slice(first..end + 1);
                self.stream
                    .launch_builder(&self.f_side_pot_terminal)
                    .arg(&nodes)
                    .arg(&p)
                    .arg(&self.np)
                    .arg(&self.d_live)
                    .arg(&self.d_inv)
                    .arg(&starts)
                    .arg(&self.d_sp_amount)
                    .arg(&self.d_sp_mask)
                    .arg(&self.d_sp_bal)
                    .arg(&self.d_eq)
                    .arg(&self.d_reach_src)
                    .arg(&self.d_reach)
                    .arg(&self.d_reach_mass)
                    .arg(&self.use_multiway)
                    .arg(&self.use_tw)
                    .arg(&self.d_tw_ew)
                    .arg(&self.d_tw_w)
                    .arg(&self.d_val_slot)
                    .arg(&mut self.d_val)
                    .launch(LaunchConfig {
                        block_dim: (192, 1, 1),
                        ..Self::cfg(count)
                    })
                    .map_err(e)?;
            }
            let (l0, ln) = (chunk.leaf.0 as usize, chunk.leaf.1 as usize);
            if ln > 0 && self.leaf_nterms > 0 {
                let leaves = self.d_leaf_terms.slice(l0..l0 + ln);
                let seats = self.d_leaf_seats.slice(2 * l0..2 * (l0 + ln));
                let corr = self.d_leaf_corr.slice(l0 * 2 * nc..(l0 + ln) * 2 * nc);
                let count = ln as u32;
                self.stream
                    .launch_builder(&self.f_leaf_terminal)
                    .arg(&leaves)
                    .arg(&count)
                    .arg(&p)
                    .arg(&self.np)
                    .arg(&seats)
                    .arg(&self.d_potg)
                    .arg(&self.d_reach_src)
                    .arg(&self.d_reach_mass)
                    .arg(&corr)
                    .arg(&self.d_val_slot)
                    .arg(&mut self.d_val)
                    .launch(LaunchConfig {
                        grid_dim: (count, 1, 1),
                        block_dim: (192, 1, 1),
                        shared_mem_bytes: 0,
                    })
                    .map_err(e)?;
            }
        }
        if let Prizes::Icm(icm) = prizes {
            icm.split(self, p, chunk)?;
        }
        self.lg_multiway(chunk, p, gate)?;
        self.leaf3_terminals_in(p, chunk.leaf3.0 as usize, chunk.leaf3.1 as usize)?;
        if let Prizes::Seven(seven) = prizes {
            seven.add(self, p, chunk)?;
        }
        if let Some(r) = &self.removal {
            let terms = self.d_terms.slice(t0..t0 + tn);
            unsafe {
                self.stream
                    .launch_builder(&r.f_scale)
                    .arg(&terms)
                    .arg(&tcount)
                    .arg(&p)
                    .arg(&self.np)
                    .arg(&self.d_reach_src)
                    .arg(&self.d_reach)
                    .arg(&self.d_reach_mass)
                    .arg(&r.d_rank_mass)
                    .arg(&self.d_val_slot)
                    .arg(&mut self.d_val)
                    .launch(LaunchConfig {
                        grid_dim: (tn as u32, 1, 1),
                        block_dim: (192, 1, 1),
                        shared_mem_bytes: 0,
                    })
                    .map_err(e)?;
            }
        }
        Ok(())
    }

    /// `multiway_terminals` (prepared, normalized path) for one part: its
    /// own CDF slots, built and read a sample batch at a time.
    fn lg_multiway(&mut self, chunk: &Chunk, p: i32, gate: i32) -> Result<(), String> {
        if self.use_multiway == 0 {
            return Ok(());
        }
        let t = &chunk.mw;
        let (work_start, work_count) = t.spans[p as usize];
        let (m0, mn) = (chunk.mw_terms.0 as usize, chunk.mw_terms.1);
        let (s0, sn) = (chunk.sp[0].0 as usize, chunk.sp[0].1);
        if work_count == 0 || (mn == 0 && sn == 0) {
            return Ok(());
        }
        let slot_count = t.union as u32;
        let compact = t.compact as i32;
        let work = self.d_mw_work.slice(t.work_at..t.work_at + t.work_len);
        let blocks = self.d_mw_blocks.slice(t.blocks_at..t.blocks_at + t.union);
        let slots = self.d_mw_slots.slice(t.slots_at..t.slots_at + t.nblocks);
        let map = if t.compact {
            self.d_mw_compact
                .slice(t.compact_at..t.compact_at + t.compact_len)
        } else {
            self.d_mw_compact.slice(0..1)
        };
        let terms = (mn > 0).then(|| self.d_mw_terms.slice(m0..m0 + mn as usize));
        let sides = (sn > 0).then(|| {
            (
                self.d_sp_terms.slice(s0..s0 + sn as usize),
                self.d_sp_start.slice(s0..s0 + sn as usize + 1),
            )
        });
        // all 1,024, or a learning pass's rotating share (sample_rotation.rs)
        let samples = self.mw_samples;
        unsafe {
            if gate != 0 {
                self.stream
                    .launch_builder(&self.f_multiway_clear_active)
                    .arg(&mut self.d_mw_active)
                    .arg(&slot_count)
                    .launch(LaunchConfig {
                        grid_dim: (slot_count.div_ceil(256), 1, 1),
                        block_dim: (256, 1, 1),
                        shared_mem_bytes: 0,
                    })
                    .map_err(e)?;
            }
            // Both lists contribute to the active flags before normalization.
            for (nodes, count, prob) in [
                (terms.as_ref(), mn, &mut self.d_mw_prob),
                (
                    sides.as_ref().map(|(nodes, _)| nodes),
                    sn,
                    &mut self.d_sp_prob,
                ),
            ] {
                let Some(nodes) = nodes else { continue };
                self.stream
                    .launch_builder(&self.f_multiway_prepare)
                    .arg(nodes)
                    .arg(&count)
                    .arg(&p)
                    .arg(&self.np)
                    .arg(&self.d_live)
                    .arg(&self.d_reach_src)
                    .arg(&self.d_reach_mass)
                    .arg(&slots)
                    .arg(&mut self.d_mw_active)
                    .arg(prob)
                    .arg(&gate)
                    .launch(LaunchConfig {
                        grid_dim: (count.div_ceil(256), 1, 1),
                        block_dim: (256, 1, 1),
                        shared_mem_bytes: 0,
                    })
                    .map_err(e)?;
            }
            self.stream
                .launch_builder(&self.f_multiway_normalize)
                .arg(&work)
                .arg(&work_start)
                .arg(&blocks)
                .arg(&self.d_reach)
                .arg(&self.d_reach_mass)
                .arg(&self.d_mw_active)
                .arg(&gate)
                .arg(&compact)
                .arg(&mut self.d_mw_normalized)
                .launch(LaunchConfig {
                    grid_dim: (work_count, 1, 1),
                    block_dim: (192, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
            let k = self.static_cdf.as_ref().ok_or("packed tables missing")?;
            let mut sharing = self.large_sharing.as_mut().filter(|_| t.compact);
            // Equal reaches share one CDF where a slot is its place in the
            // seat's work list, which only the compact map gives.
            if let Some(sharing) = sharing.as_deref_mut() {
                let table_len = share_table_len(work_count as usize) as u32;
                let mask = table_len - 1;
                self.stream
                    .launch_builder(&self.f_multiway_clear_active)
                    .arg(&mut sharing.d_table)
                    .arg(&table_len)
                    .launch(LaunchConfig {
                        grid_dim: (table_len.div_ceil(256), 1, 1),
                        block_dim: (256, 1, 1),
                        shared_mem_bytes: 0,
                    })
                    .map_err(e)?;
                self.stream
                    .launch_builder(&sharing.classify)
                    .arg(&work)
                    .arg(&work_start)
                    .arg(&blocks)
                    .arg(&self.d_reach_mass)
                    .arg(&self.d_mw_active)
                    .arg(&gate)
                    .arg(&self.d_mw_normalized)
                    .arg(&mut sharing.d_table)
                    .arg(&mask)
                    .arg(&mut sharing.d_aliases)
                    .launch(LaunchConfig {
                        grid_dim: (work_count, 1, 1),
                        block_dim: (32, 1, 1),
                        shared_mem_bytes: 0,
                    })
                    .map_err(e)?;
            }
            let (writer, terminal) = if let Some(sharing) = &sharing {
                (&sharing.writer, &sharing.terminal)
            } else {
                (&k.writer, &k.terminal)
            };
            for sample_start in (0..samples).step_by(self.mw_batch as usize) {
                let sample_count = self.mw_batch.min(samples - sample_start);
                let mut launch = self.stream.launch_builder(writer);
                launch
                    .arg(&work)
                    .arg(&work_start)
                    .arg(&blocks)
                    .arg(&self.d_mw_order)
                    .arg(&self.d_mw_normalized)
                    .arg(&self.d_reach_mass)
                    .arg(&self.d_mw_active)
                    .arg(&gate)
                    .arg(&compact)
                    .arg(&mut self.d_mw_cdf)
                    .arg(&sample_start)
                    .arg(&sample_count)
                    .arg(&self.mw_batch);
                if let Some(sharing) = &sharing {
                    launch.arg(&sharing.d_aliases);
                }
                launch
                    .arg(&k.stride)
                    .arg(&k.prefix)
                    .arg(&k.offsets)
                    .launch(LaunchConfig {
                        // one block per slot takes the whole batch
                        grid_dim: (work_count, 1, 1),
                        block_dim: (128, 1, 1),
                        shared_mem_bytes: 0,
                    })
                    .map_err(e)?;
                if let Some((nodes, starts)) = &sides {
                    let reader = k
                        .side_pots
                        .as_ref()
                        .ok_or("packed side-pot reader missing")?;
                    self.stream
                        .launch_builder(reader)
                        .arg(nodes)
                        .arg(&p)
                        .arg(&self.np)
                        .arg(starts)
                        .arg(&self.d_sp_amount)
                        .arg(&self.d_sp_mask)
                        .arg(&self.d_reach_src)
                        .arg(&self.d_sp_prob)
                        .arg(&slots)
                        .arg(&map)
                        .arg(&slot_count)
                        .arg(&self.d_mw_cdf)
                        .arg(&k.hand)
                        .arg(&k.stride)
                        .arg(&k.offsets)
                        .arg(&sample_start)
                        .arg(&sample_count)
                        .arg(&samples)
                        .arg(&self.d_val_slot)
                        .arg(&mut self.d_val)
                        .launch(LaunchConfig {
                            block_dim: (192, 1, 1),
                            ..Self::cfg(sn)
                        })
                        .map_err(e)?;
                }
                let Some(terms) = &terms else { continue };
                let mut launch = self.stream.launch_builder(terminal);
                launch
                    .arg(terms)
                    .arg(&p)
                    .arg(&self.np)
                    .arg(&self.d_live)
                    .arg(&self.d_pots)
                    .arg(&self.d_inv)
                    .arg(&self.d_reach_src)
                    .arg(&self.d_mw_prob)
                    .arg(&slots)
                    .arg(&map)
                    .arg(&slot_count)
                    .arg(&compact)
                    .arg(&self.d_mw_cdf)
                    .arg(&k.hand)
                    .arg(&self.d_mw_upper)
                    .arg(&sample_start)
                    .arg(&sample_count)
                    .arg(&self.mw_batch)
                    .arg(&samples)
                    .arg(&self.d_val_slot)
                    .arg(&mut self.d_val);
                if let Some(sharing) = &sharing {
                    launch.arg(&sharing.d_aliases);
                }
                launch
                    .arg(&k.stride)
                    .arg(&k.offsets)
                    .arg(&0i32)
                    .launch(LaunchConfig {
                        block_dim: (192, 1, 1),
                        ..Self::cfg(mn)
                    })
                    .map_err(e)?;
            }
        }
        Ok(())
    }

    /// `up` for one level span.
    fn lg_up(&mut self, start: u32, count: u32, p: i32, mode: i32) -> Result<(), String> {
        if count == 0 {
            return Ok(());
        }
        let (start, count) = (start as i32, count as i32);
        unsafe {
            self.stream
                .launch_builder(&self.f_up)
                .arg(&self.d_act_nodes)
                .arg(&start)
                .arg(&count)
                .arg(&p)
                .arg(&self.np)
                .arg(&mode)
                .arg(&self.d_actor)
                .arg(&self.d_na)
                .arg(&self.d_off)
                .arg(&self.d_cstart)
                .arg(&self.d_children)
                .arg(&self.d_src)
                .arg(&self.d_foff)
                .arg(&self.d_forced)
                .arg(&self.d_reach_src)
                .arg(&self.d_reach)
                .arg(&mut self.d_regrets)
                .arg(&mut self.d_strat)
                .arg(&self.d_val_slot)
                .arg(&mut self.d_val)
                .launch(Self::cfg(count as u32))
                .map_err(e)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod prize_tests {
    use super::*;
    use crate::preflop::{
        equity::EquityTable, BucketPolicy, PreflopConfig, SeatProfile, NUM_BUCKETS,
    };
    use serde_json::json;

    const CASES: [&str; 8] = [
        "icm",
        "pko",
        "squid",
        "seven",
        "unequal",
        "icm+unequal",
        "dial",
        "icm+unequal+dial",
    ];

    fn game(case: &str) -> PreflopSolver {
        static TABLE: std::sync::OnceLock<Arc<EquityTable>> = std::sync::OnceLock::new();
        let mut cfg: PreflopConfig = serde_json::from_value(json!({
            "positions":["CO","BTN","SB","BB"],"posts":[0,0,0.5,1],"stack":30,
            "limp":true,"open_raises":[2.25],"raise_mults":[2.7],"max_raises":3,
            "add_allin":true,"card_removal":case != "squid","realization":"leafnet",
            "leaf_net":"v4","leaf_net_3p":"v1"
        }))
        .unwrap();
        if case.contains("unequal") || matches!(case, "pko" | "squid" | "seven") {
            // A short SB can leave side pots even heads up.
            let sb = if case == "icm+unequal" { 0.75 } else { 18.0 };
            cfg.stacks = Some(vec![30., 8., sb, 30.]);
        }
        if case.starts_with("icm") || case == "pko" {
            let mut prizes = json!({"payouts":[50,30,20]});
            if case == "pko" {
                prizes["bounties"] = json!({"seats":[5,2,6,8],"elsewhere":0,"paid":0.5});
            }
            cfg.icm = Some(serde_json::from_value(prizes).unwrap());
            cfg.leaf_net_icm = Some("v1".into());
        }
        cfg.side_game = match case {
            "squid" => {
                serde_json::from_value(json!({"kind":"squid","amount":2,"held":[0,2,0,1]})).unwrap()
            }
            "seven" => serde_json::from_value(json!({"kind":"seven_deuce","amount":1})).unwrap(),
            _ => None,
        };
        let eq = TABLE.get_or_init(|| Arc::new(EquityTable::build(300)));
        let mut s = PreflopSolver::new(cfg, eq.clone()).unwrap();
        s.set_leaf_schedule(u32::MAX, Some(0.3));
        if case.contains("dial") {
            let mut profiles = vec![None; s.n];
            for q in [1, 3] {
                let policy: BucketPolicy = serde_json::from_value(json!({
                    "call":vec![0.1 * q as f32;NUM_CLASSES],"raise":vec![0.3;NUM_CLASSES],
                    "jam":vec![0.1;NUM_CLASSES],"raise_size":"max"
                }))
                .unwrap();
                profiles[q] = Some(SeatProfile {
                    name: format!("seat {q}"),
                    buckets: vec![Some(policy); NUM_BUCKETS],
                    vs_raise_bands: None,
                    limp_defense: None,
                    postflop: None,
                    response: None,
                });
            }
            s.set_table(vec![false; s.n], profiles).unwrap();
            // Hero mode freezes the unprofiled seat at its table average.
            s.iterate();
            s.set_hero(Some(0)).unwrap();
            s.set_trust(Some(0.6)).unwrap();
            assert_eq!(s.trust_seats(), [1, 3]);
        }
        s
    }

    #[test]
    fn prize_tables_and_free_arenas_fit_before_allocating() {
        for case in CASES {
            let s = game(case);
            let lists = Lists::build(&s).unwrap();
            let plan = Plan::build(&s, &lists, 16).unwrap();
            let fixed = plan.fixed_bytes(&s, &lists).unwrap();
            let least = fixed + plan.least_cdf_bytes(&lists);
            assert!(
                plan.fit(&s, &lists, least - 1, None).unwrap().is_none(),
                "{case}"
            );
            let fit = plan.fit(&s, &lists, least, None).unwrap().unwrap();
            assert_eq!(fit.need_bytes, least, "{case}");
            let paid = s.pays_beyond_chips();
            assert_eq!(lists.prize_bytes > 0, paid);
            assert!(
                lists.prize_bytes >= icm::IcmGpu::bytes(&s) + seven_deuce::SevenDeuceGpu::bytes(&s)
            );
            assert_eq!(plan.sp_terms_max > 0, s.cfg.unequal_stacks(), "{case}");
            assert!(case != "icm+unequal" || lists.sp.count > lists.sp.coupled);
            for i in [0, 1] {
                let count = plan
                    .chunks
                    .iter()
                    .map(|c| c.sp[i].1 as usize)
                    .sum::<usize>();
                assert_eq!(
                    count,
                    [lists.sp.coupled, lists.sp.count - lists.sp.coupled][i]
                );
            }
            assert_eq!(rnr::bytes(&s) > 0, case.contains("dial"));
            assert!(fixed >= plan.tree_bytes(&s, &lists).unwrap() + rnr::bytes(&s));
            let report = large_plan_report(&s, 4000);
            assert_eq!(report["supported"], true, "{case}");
            assert!(report["rows"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["fit"].is_object()));
            let estimate = crate::preflop::estimate_tree(&s.cfg).unwrap();
            if case == "pko" {
                let mut counts = vec![0; 1 << s.n];
                multiway_prices(&s.cfg, crate::preflop::root_state(&s.cfg, s.n), &mut counts);
                for nd in s.nodes.iter().filter(|nd| coupled_terminal(&s, nd)) {
                    counts[nd.live as usize] -= 1;
                }
                assert!(counts.iter().all(|&k| k == 0));
                assert_eq!(winner_bound(&s.cfg, 0b1111), 8);
            }
            let before = large_need_of(&s.cfg, &estimate);
            assert!(
                before.is_finite() && before >= large_tree_need_mb(&s),
                "{case}"
            );
        }
        // Side games (Squid / StandUp / SeatPrize) allocate split-pot tables too;
        // verify large_need_of never underestimates large_tree_need_mb on a
        // HU-heavy 9-max Squid tree without ICM.
        let sq9: PreflopConfig = serde_json::from_value(json!({
            "positions": ["UTG","UTG1","LJ","HJ","CO","BTN","SB","BB","STR"],
            "posts": [0,0,0,0,0,0,0.5,1,2], "stack": 30,
            "limp": false, "open_raises": [4.5], "raise_mults": [2.5], "max_raises": 4,
            "add_allin": true, "card_removal": false, "realization": "raw",
            "call_only_seats": [0,1,2,3,4,5,6],
            "side_game": {"kind": "squid", "amount": 2, "held": [0,1,0,2,0,1,0,0,1]}
        }))
        .unwrap();
        let sq9_est = crate::preflop::estimate_tree(&sq9).unwrap();
        let sq9_solver = PreflopSolver::new(sq9, Arc::new(EquityTable::build(300))).unwrap();
        let before = large_need_of(&sq9_solver.cfg, &sq9_est);
        let after = large_tree_need_mb(&sq9_solver);
        assert!(
            before.is_finite() && before >= after,
            "9-max squid estimate {before} < built {after}"
        );
    }

    mod on_the_card {
        use super::*;

        fn bits(g: &PreflopGpu, d: &CudaSlice<f32>) -> Vec<u32> {
            g.stream
                .clone_dtoh(d)
                .unwrap()
                .into_iter()
                .map(f32::to_bits)
                .collect()
        }

        fn refresh(g: &mut PreflopGpu, s: &mut PreflopSolver, it: u32) {
            let on_card = s.rnr_active().is_none();
            assert_eq!(g.refresh_leaf_on_gpu(s, it).unwrap(), on_card);
            assert_eq!(g.refresh_leaf3_on_gpu(s, it).unwrap(), on_card);
            if !on_card {
                g.sync_to_cpu(s).unwrap();
                s.iteration = it;
                s.refresh_leaf_values().unwrap();
                s.refresh_leaf3_values().unwrap();
                g.upload_leaf_corr(s).unwrap();
                g.upload_leaf3_corr(s).unwrap();
            }
        }

        fn check(g: &mut PreflopGpu) -> Vec<u64> {
            let (gaps, mut evs) = g.gaps_and_evs().unwrap();
            evs.extend(gaps);
            if let Some(readout) = g.trust_readout() {
                let r = readout.unwrap();
                assert_eq!((r.hero, r.seats), (0, vec![1, 3]));
                evs.extend([
                    r.trust,
                    r.hero_ev_vs_read,
                    r.hero_ev_vs_mixture,
                    r.hero_ev_vs_adapting,
                ]);
            }
            assert!(evs.iter().all(|v| v.is_finite()));
            evs.into_iter().map(f64::to_bits).collect()
        }

        #[test]
        fn prizes_sides_and_dial_match_every_bit() {
            for case in CASES {
                let mut a = game(case);
                let mut b = game(case);
                let mut normal = PreflopGpu::new(&a, 4000).unwrap();
                if a.cfg.icm.is_some() {
                    assert!(normal.icm.as_ref().unwrap().split_count > 0);
                    assert!(a.leaf_payout_net().is_some());
                }
                let mut large =
                    PreflopGpu::new_large_pinned(&b, 4000, Some(16), Some(normal.layout()))
                        .unwrap();
                if let Some(Prizes::Icm(payouts)) = large.large.as_ref().map(|d| &d.prizes) {
                    let lists = Lists::build(&b).unwrap();
                    let bound = large.large.as_ref().unwrap().plan.prize_bytes(&b, &lists);
                    assert!(
                        payouts.uploaded() <= bound,
                        "{case}: uploaded {} > bound {bound}",
                        payouts.uploaded()
                    );
                }
                assert_eq!(large.layout(), normal.layout());
                assert_eq!(large.rnr.is_some(), case.contains("dial"));
                assert!(large.large_game().unwrap().chunks > 1);
                if case == "pko" {
                    for g in [&mut normal, &mut large] {
                        g.learn_on_samples(&a, LEARN_SAMPLES, LEARN_SEED).unwrap();
                    }
                }
                let (mut i, mut j) = (a.iteration, b.iteration);
                for round in 1..=4 {
                    if case == "pko" && round == 3 {
                        normal.set_rotating(false).unwrap();
                        large.set_rotating(false).unwrap();
                    }
                    let at = format!("{case}, round {round}");
                    assert!(normal.try_iterate_counter(&mut i, None).unwrap());
                    assert!(large.try_iterate_counter(&mut j, None).unwrap());
                    if round % 2 == 0 {
                        refresh(&mut normal, &mut a, i);
                        refresh(&mut large, &mut b, j);
                    }
                    assert_eq!(check(&mut large), check(&mut normal), "{at}");
                    let state = |g: &PreflopGpu| {
                        [
                            bits(g, &g.d_regrets),
                            bits(g, &g.d_strat),
                            bits(g, &g.d_eval_roots),
                            bits(g, &g.d_leaf_corr),
                            bits(g, g.leaf3.as_ref().unwrap().corrections()),
                        ]
                    };
                    for (k, (x, y)) in state(&normal).into_iter().zip(state(&large)).enumerate() {
                        assert_eq!(x.len(), y.len());
                        let diff = x.iter().zip(&y).position(|(a, b)| a != b);
                        assert_eq!(diff, None, "{at}, buffer {k}");
                        if round >= 2 && k >= 3 {
                            assert!(x.iter().any(|&v| f32::from_bits(v) != 0.), "{at}, net {k}");
                        }
                    }
                }
            }
        }

        #[test]
        fn auto_uses_parts_for_a_tight_tournament_with_reads() {
            let s = game("icm+unequal+dial");
            let budget = large_need_mb(&s).ceil() as u64;
            assert!(PreflopGpu::new(&s, budget).is_err());
            let (mut g, choice) = PreflopGpu::new_throughput(&s, budget).unwrap();
            assert_eq!(choice.mode, "large_game");
            assert!(g.large_game().unwrap().need_mb <= budget as f64);
            let mut iteration = s.iteration;
            assert!(g.try_iterate_counter(&mut iteration, None).unwrap());
            assert_eq!(check(&mut g).len(), 2 * s.n + 4);
        }
    }
}
