//! A `Spot` bundles everything needed to solve one postflop scenario:
//! the built tree, both players' hand lists, and precomputed river strengths.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

use crate::{
    cards::*,
    evaluator::evaluate7,
    range::Range,
    store::Storage,
    tree::{Strictness, Tree, TreeBuilder, TreeConfig, SENTINEL},
};

#[derive(Debug, Clone)]
pub struct HandInfo {
    pub c1: Card,
    pub c2: Card,
    pub weight: f32,
    pub mask: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpotConfig {
    pub board: String,
    pub range_oop: String,
    pub range_ip: String,
    pub tree: TreeConfig,
}

/// Per-river-board sorted hand strengths for both players.
/// Hands conflicting with the full 5-card board are excluded.
pub struct RiverBoardEval {
    /// (strength, index into Spot::hands[p]) sorted ascending by strength.
    pub sorted: [Vec<(u32, u16)>; 2],
}

/// One 8-byte record per live hand. The two bounds delimit equal hands
/// in the opponent's sorted list. There are at most 1,326 hands per side.
struct RiverHand {
    index: u16,
    c1: Card,
    c2: Card,
    lower: u16,
    upper: u16,
}

type ShowdownTable = [Box<[RiverHand]>; 2];

impl RiverBoardEval {
    fn prepare(&self, hands: &[Vec<HandInfo>; 2]) -> ShowdownTable {
        [0, 1].map(|p| {
            let other = &self.sorted[1 - p];
            let (mut lower, mut upper) = (0, 0);
            self.sorted[p]
                .iter()
                .map(|&(rank, index)| {
                    while lower < other.len() && other[lower].0 < rank {
                        lower += 1;
                    }
                    upper = upper.max(lower);
                    while upper < other.len() && other[upper].0 <= rank {
                        upper += 1;
                    }
                    let h = &hands[p][index as usize];
                    RiverHand {
                        index,
                        c1: h.c1,
                        c2: h.c2,
                        lower: lower as u16,
                        upper: upper as u16,
                    }
                })
                .collect()
        })
    }
}

type BlockedHands = [[Vec<u16>; 52]; 2];

pub struct RiverTable {
    blocked: OnceLock<Box<BlockedHands>>,
    // Same board keys as entries. Empty for trees with little betting.
    sweeps: Box<[OnceLock<ShowdownTable>]>,
    pub(crate) root_street: u8,
    /// root_street 0: indexed lo*52+hi (lo < hi); 1: indexed by river card; 2: index 0.
    pub(crate) entries: Vec<Option<Box<RiverBoardEval>>>,
}

impl RiverTable {
    pub(crate) fn new(root_street: u8, entries: Vec<Option<Box<RiverBoardEval>>>) -> Self {
        Self {
            blocked: OnceLock::new(),
            sweeps: Box::default(),
            root_street,
            entries,
        }
    }

    /// Linear key for a set of dealt cards (see `entries` indexing).
    pub(crate) fn key(&self, dealt: &Dealt) -> usize {
        match self.root_street {
            2 => 0,
            1 => {
                debug_assert_eq!(dealt.len, 1);
                dealt.cards[0] as usize
            }
            _ => {
                debug_assert_eq!(dealt.len, 2);
                let (a, b) = (
                    dealt.cards[0].min(dealt.cards[1]),
                    dealt.cards[0].max(dealt.cards[1]),
                );
                a as usize * 52 + b as usize
            }
        }
    }

    pub fn get(&self, dealt: &Dealt) -> &RiverBoardEval {
        self.entries[self.key(dealt)]
            .as_deref()
            .expect("river eval missing")
    }

    /// Host payload for the optional CPU showdown tables built so far.
    pub fn sweep_bytes(&self) -> usize {
        std::mem::size_of_val(&*self.sweeps)
            + self
                .sweeps
                .iter()
                .filter_map(OnceLock::get)
                .flatten()
                .map(|hands| std::mem::size_of_val(&**hands))
                .sum::<usize>()
    }
}

/// Board cards dealt during traversal (beyond the initial board).
#[derive(Debug, Copy, Clone, Default)]
pub struct Dealt {
    pub cards: [Card; 2],
    pub len: u8,
}

impl Dealt {
    pub fn push(mut self, c: Card) -> Self {
        self.cards[self.len as usize] = c;
        self.len += 1;
        self
    }
    pub fn contains(&self, c: Card) -> bool {
        (0..self.len as usize).any(|i| self.cards[i] == c)
    }
}

pub struct Spot {
    pub config: SpotConfig,
    pub board: Vec<Card>,
    pub board_mask: u64,
    pub tree: Tree,
    pub hands: [Vec<HandInfo>; 2],
    /// Initial range weights per hand (reach vector at the root).
    pub weights: [Vec<f32>; 2],
    /// For each hand of player p, index in the opponent's list holding the
    /// identical combo (SENTINEL if the opponent range lacks it).
    pub same_combo: [Vec<u32>; 2],
    pub river: RiverTable,
    /// Suit permutations under which the board (pointwise) and both ranges
    /// are invariant. Entry 0 is always the identity.
    pub suit_perms: Vec<[u8; 4]>,
    /// hand_perm[p][k][i] = index in hands[p] of suit_perms[k] applied to
    /// hands[p][i] (the permuted combo is guaranteed to exist in range).
    pub hand_perm: [Vec<Vec<u16>>; 2],
    /// Per-player terminal payoffs when the spot pays tournament prizes or
    /// has a side game.
    pub icm: Option<std::sync::Arc<crate::icm::postflop::HuIcmPayoffs>>,
    /// The seven-deuce prize, which no payoff above has in it.
    pub prize: Option<crate::seven_deuce::HandPrize>,
}

impl Spot {
    // The same deal is visited at many chance nodes. List the hand
    // indices it rules out once, on the first CPU traversal.
    pub(crate) fn blocked_hands(&self) -> &BlockedHands {
        self.river.blocked.get_or_init(|| {
            Box::new(std::array::from_fn(|p| {
                let mut blocked: [Vec<u16>; 52] = std::array::from_fn(|_| Vec::new());
                for (i, h) in self.hands[p].iter().enumerate() {
                    blocked[h.c1 as usize].push(i as u16);
                    blocked[h.c2 as usize].push(i as u16);
                }
                blocked
            }))
        })
    }

    pub fn new(config: SpotConfig) -> Result<Spot, String> {
        Spot::new_with_limit(config, None)
    }

    /// [`Spot::new`] with a tree node budget: construction aborts with an
    /// error once the tree grows past `max_nodes` nodes (None = no cap), so
    /// an oversized config errors out early instead of OOMing before the
    /// caller can size-check the finished spot.
    pub fn new_with_limit(config: SpotConfig, max_nodes: Option<usize>) -> Result<Spot, String> {
        Spot::new_impl(config, max_nodes, Strictness::Strict)
    }

    /// [`Spot::new`] in [`Strictness::LenientLoad`] mode, for rebuilding a
    /// spot from a SAVED config only (never for new builds): sizing quirks
    /// the pre-validation tree builder silently dropped (a raise-only "2.5x"
    /// in a bet/donk list) are dropped again instead of rejected, so the
    /// rebuilt tree layout is byte-identical to the one the save's arenas
    /// were written against and old .gto files keep loading.
    pub fn new_lenient(config: SpotConfig) -> Result<Spot, String> {
        Spot::new_impl(config, None, Strictness::LenientLoad)
    }

    /// [`Spot::new_lenient`] with a tree node budget (see
    /// [`Spot::new_with_limit`]); for save-vetting paths that rebuild the
    /// tree under a memory cap.
    pub fn new_lenient_with_limit(
        config: SpotConfig,
        max_nodes: Option<usize>,
    ) -> Result<Spot, String> {
        Spot::new_impl(config, max_nodes, Strictness::LenientLoad)
    }

    fn new_impl(
        mut config: SpotConfig,
        max_nodes: Option<usize>,
        strictness: Strictness,
    ) -> Result<Spot, String> {
        // Record the tree shape explicitly: every new build (and therefore
        // every new save header) says Some(false); only the save loaders
        // turn an ABSENT value into Some(true) for pre-fix files.
        config
            .tree
            .carry_aggressor_through_checks
            .get_or_insert(false);
        config.tree.single_action_rows.get_or_insert(false);
        config.tree.old_chip_limit.get_or_insert(false);
        // fraction-vs-percent confusion charges the full cap on every pot;
        // NaN/inf fail finiteness before any range comparison
        if !config.tree.rake_pct.is_finite() {
            return Err(format!(
                "rake_pct must be finite and in [0, 1), got {}",
                config.tree.rake_pct
            ));
        }
        if config.tree.rake_pct >= 1.0 {
            return Err(format!(
                "rake_pct is a FRACTION of the pot (0.05 = 5%), got {} — did you pass a percent?",
                config.tree.rake_pct
            ));
        }
        // negative rake would mint chips: every terminal would pay the
        // winner more than the opponent ever put in
        if config.tree.rake_pct < 0.0 {
            return Err(format!(
                "rake_pct must be >= 0, got {}",
                config.tree.rake_pct
            ));
        }
        if !config.tree.rake_cap.is_finite() || config.tree.rake_cap < 0.0 {
            return Err(format!(
                "rake_cap must be finite and >= 0, got {}",
                config.tree.rake_cap
            ));
        }
        let board = parse_cards(&config.board)?;
        if !(3..=5).contains(&board.len()) {
            return Err("board must have 3 to 5 cards".to_string());
        }
        let mut board_mask = 0u64;
        for &c in &board {
            board_mask |= card_mask(c);
        }

        let ranges = [
            Range::parse(&config.range_oop)?,
            Range::parse(&config.range_ip)?,
        ];
        let mut hands: [Vec<HandInfo>; 2] = [Vec::new(), Vec::new()];
        for p in 0..2 {
            for (idx, &w) in ranges[p].weights.iter().enumerate() {
                if w <= 0.0 {
                    continue;
                }
                let (c1, c2) = combo_from_index(idx);
                let mask = card_mask(c1) | card_mask(c2);
                if mask & board_mask != 0 {
                    continue;
                }
                hands[p].push(HandInfo {
                    c1,
                    c2,
                    weight: w,
                    mask,
                });
            }
            if hands[p].is_empty() {
                return Err(format!(
                    "{} range has no combos left after board card removal",
                    if p == 0 { "OOP" } else { "IP" }
                ));
            }
            if hands[p].len() > u16::MAX as usize {
                return Err("range too large".to_string());
            }
        }

        let num_hands = [hands[0].len(), hands[1].len()];
        Spot::assemble(config, board, hands, strictness, |config, board| {
            TreeBuilder::build_with_options(&config.tree, board, num_hands, max_nodes, strictness)
        })
    }

    /// What comes after one decision of a spot, as a spot of its own (see
    /// `resize.rs`). `hands` are those that get there, weighted by how often;
    /// `config` is the whole spot's with the board as it lies at the decision
    /// (its two range texts describe the root and are not read).
    pub(crate) fn from_start(
        config: SpotConfig,
        board: Vec<Card>,
        hands: [Vec<HandInfo>; 2],
        start: &crate::tree::Start,
        sizes: Option<&[crate::tree::BetSize]>,
        max_nodes: Option<usize>,
    ) -> Result<Spot, String> {
        let num_hands = [hands[0].len(), hands[1].len()];
        // the whole spot passed the checks when it was built, or was let through
        let strictness = Strictness::LenientLoad;
        Spot::assemble(config, board, hands, strictness, |config, board| {
            TreeBuilder::build_from(&config.tree, start, sizes, board, num_hands, max_nodes)
        })
    }

    /// The spot of these hands on the tree `build` makes.
    fn assemble(
        config: SpotConfig,
        board: Vec<Card>,
        hands: [Vec<HandInfo>; 2],
        strictness: Strictness,
        build: impl FnOnce(&SpotConfig, &[Card]) -> Result<Tree, String>,
    ) -> Result<Spot, String> {
        let board_mask = board.iter().fold(0u64, |m, &c| m | card_mask(c));
        // Ranges that pass the per-player checks can still be MUTUALLY
        // impossible: every OOP combo shares a card with every IP combo
        // (e.g. OOP=AsKs vs IP=AsQs — the As blocks the lot), so no deal
        // exists and every downstream aggregate — equity, EV, exploitability
        // — is a 0/0 that surfaces as null. Compute the compatible pair mass
        // with the terminals' blocker logic (disjoint card masks) and reject
        // it here, where the config is still on hand to fix.
        let mut pair_mass = 0f64;
        for h0 in &hands[0] {
            for h1 in &hands[1] {
                if h0.mask & h1.mask == 0 {
                    pair_mass += h0.weight as f64 * h1.weight as f64;
                }
            }
        }
        if pair_mass <= 0.0 {
            return Err(
                "OOP and IP ranges are mutually impossible: every OOP combo shares a card \
                 with every IP combo after board removal, so no deal exists (zero compatible \
                 pair mass) — every equity and EV would be 0/0"
                    .to_string(),
            );
        }

        // Cross-index identical combos.
        let mut same_combo: [Vec<u32>; 2] = [Vec::new(), Vec::new()];
        for p in 0..2 {
            let opp = &hands[1 - p];
            let mut map = std::collections::HashMap::with_capacity(opp.len());
            for (j, h) in opp.iter().enumerate() {
                map.insert(combo_index(h.c1, h.c2), j as u32);
            }
            same_combo[p] = hands[p]
                .iter()
                .map(|h| {
                    map.get(&combo_index(h.c1, h.c2))
                        .copied()
                        .unwrap_or(SENTINEL)
                })
                .collect();
        }

        let weights = [
            hands[0].iter().map(|h| h.weight).collect::<Vec<f32>>(),
            hands[1].iter().map(|h| h.weight).collect::<Vec<f32>>(),
        ];

        let tree = build(&config, &board)?;
        let river = build_river_table(&board, board_mask, &hands, &tree);

        // Suit symmetry group: permutations fixing the board setwise (so paired
        // and trips boards can swap identical-rank board suits) and leaving
        // both ranges invariant (equal weights for permuted combos).
        let mut suit_perms: Vec<[u8; 4]> = Vec::new();
        let mut hand_perm: [Vec<Vec<u16>>; 2] = [Vec::new(), Vec::new()];
        let idx_of: [std::collections::HashMap<usize, u16>; 2] = [0, 1].map(|p| {
            hands[p]
                .iter()
                .enumerate()
                .map(|(i, h)| (combo_index(h.c1, h.c2), i as u16))
                .collect()
        });
        let mut perm4 = Vec::new();
        for a in 0..4u8 {
            for b in 0..4u8 {
                for c in 0..4u8 {
                    for d in 0..4u8 {
                        let pm = [a, b, c, d];
                        let mut seen = [false; 4];
                        if pm.iter().all(|&s| {
                            let f = !seen[s as usize];
                            seen[s as usize] = true;
                            f
                        }) {
                            perm4.push(pm);
                        }
                    }
                }
            }
        }
        'perm: for pm in perm4 {
            // board fixed setwise (each board card maps onto the board)
            for &c in &board {
                if (board_mask & (1u64 << permute_card(c, &pm))) == 0 {
                    continue 'perm;
                }
            }
            let mut tables: [Vec<u16>; 2] = [Vec::new(), Vec::new()];
            for p in 0..2 {
                for h in hands[p].iter() {
                    let pc = combo_index(permute_card(h.c1, &pm), permute_card(h.c2, &pm));
                    match idx_of[p].get(&pc) {
                        Some(&j) if (hands[p][j as usize].weight - h.weight).abs() < 1e-6 => {
                            tables[p].push(j)
                        }
                        _ => continue 'perm,
                    }
                }
            }
            suit_perms.push(pm);
            hand_perm[0].push(tables[0].clone());
            hand_perm[1].push(tables[1].clone());
        }
        // ensure identity is entry 0
        if let Some(id) = suit_perms.iter().position(|pm| *pm == [0, 1, 2, 3]) {
            suit_perms.swap(0, id);
            hand_perm[0].swap(0, id);
            hand_perm[1].swap(0, id);
        }

        let icm = match (&config.tree.icm, &config.tree.side_gains) {
            (Some(_), Some(_)) => return Err(crate::side_game::NOT_WITH_ICM.into()),
            (None, Some(gains)) => {
                crate::side_game::validate_gains(gains, 2)?;
                Some(std::sync::Arc::new(
                    crate::icm::postflop::HuIcmPayoffs::build_side(&tree, gains),
                ))
            }
            (Some(icm), None) => {
                match strictness {
                    Strictness::Strict => {
                        icm.validate(2, config.tree.effective_stack, config.tree.rake_pct)?
                    }
                    Strictness::LenientLoad => {
                        icm.validate_lenient(2, config.tree.effective_stack, config.tree.rake_pct)?
                    }
                }
                Some(std::sync::Arc::new(
                    crate::icm::postflop::HuIcmPayoffs::build(&tree, icm),
                ))
            }
            (None, None) => None,
        };
        let prize = match &config.tree.seven_deuce {
            Some(_) if config.tree.icm.is_some() => {
                return Err(crate::side_game::NOT_WITH_ICM.into());
            }
            Some(prize) => {
                prize.validate()?;
                Some(crate::seven_deuce::HandPrize::new(prize, &hands))
            }
            None => None,
        };
        Ok(Spot {
            icm,
            prize,
            config,
            board,
            board_mask,
            tree,
            hands,
            weights,
            same_combo,
            river,
            suit_perms,
            hand_perm,
        })
    }

    /// Player p's payoff at fold terminal `node_idx`: chips (with what a side
    /// game adds), or its ICM prize change in bb equivalents. Without the
    /// seven-deuce prize: `fold_values` adds it.
    #[inline]
    pub fn fold_payoff(&self, node_idx: u32, node: &crate::tree::Node, p: usize) -> f32 {
        match &self.icm {
            Some(t) if node.player as usize == p => t.lose[p][node_idx as usize],
            Some(t) => t.win[p][node_idx as usize],
            None if node.player as usize == p => node.t_lose as f32,
            None => node.t_win as f32,
        }
    }

    /// Player p's (win, lose, tie) payoffs at showdown terminal `node_idx`,
    /// without the seven-deuce prize: `showdown_values` adds it.
    #[inline]
    pub fn showdown_payoffs(
        &self,
        node_idx: u32,
        node: &crate::tree::Node,
        p: usize,
    ) -> (f32, f32, f32) {
        match &self.icm {
            Some(t) => {
                let i = node_idx as usize;
                (t.win[p][i], t.lose[p][i], t.tie[p][i])
            }
            None => (node.t_win as f32, node.t_lose as f32, node.t_tie as f32),
        }
    }

    /// Indices into suit_perms that fix every dealt card (the stabilizer of
    /// the cards revealed so far).
    pub fn perms_fixing(&self, dealt: &Dealt) -> Vec<usize> {
        self.suit_perms
            .iter()
            .enumerate()
            .filter(|(_, pm)| {
                (0..dealt.len as usize).all(|i| permute_card(dealt.cards[i], pm) == dealt.cards[i])
            })
            .map(|(k, _)| k)
            .collect()
    }

    /// Whether a suit symmetry of this spot moves a board card: the swap of
    /// the two suits of a paired board's pair, or of a trips board's three.
    /// Solvers before these swaps were accepted ran such boards with the
    /// card-by-card subgroup only, which matters when one of their saves is
    /// loaded (see `save.rs`).
    pub fn symmetry_moves_board(&self) -> bool {
        self.suit_perms
            .iter()
            .any(|pm| self.board.iter().any(|&c| permute_card(c, pm) != c))
    }

    /// Whether locks (node index, sigma) made with every card branch solved
    /// on its own mean the same once the shared-branch traversal is on: each
    /// locked node's sigma is the same for hands the symmetries mirror, and
    /// no locked node sits under a card that has a mirror card (the lock
    /// would spread to the mirror branch, or never be visited). `lock_node`
    /// keeps new locks symmetric itself; this is for a save from a solver
    /// that knew fewer symmetries on this board.
    pub fn locks_hold_with_symmetry(&self, locks: &[(u32, Vec<f32>)]) -> bool {
        if self.suit_perms.len() < 2 || locks.is_empty() {
            return true;
        }
        let want: std::collections::HashMap<u32, &Vec<f32>> =
            locks.iter().map(|(i, s)| (*i, s)).collect();
        let mut left = want.len();
        // (node, cards dealt so far, no card on the way has a mirror)
        let mut todo = vec![(0u32, Dealt::default(), true)];
        while let Some((i, dealt, alone)) = todo.pop() {
            if left == 0 {
                break;
            }
            let n = &self.tree.nodes[i as usize];
            let cs = n.children_start as usize;
            if n.kind == crate::tree::KIND_ACTION {
                if let Some(sigma) = want.get(&i) {
                    left -= 1;
                    let nh = self.hands[n.player as usize].len();
                    let na = n.num_children as usize;
                    if !alone || sigma.len() != na * nh {
                        return false;
                    }
                    for k in self.perms_fixing(&dealt) {
                        let tbl = &self.hand_perm[n.player as usize][k];
                        for a in 0..na {
                            for h in 0..nh {
                                let m = tbl[h] as usize;
                                if (sigma[a * nh + h] - sigma[a * nh + m]).abs() > 1e-4 {
                                    return false;
                                }
                            }
                        }
                    }
                }
                for a in 0..n.num_children as usize {
                    todo.push((self.tree.children[cs + a], dealt, alone));
                }
            } else if n.kind == crate::tree::KIND_CHANCE {
                let valid = self.perms_fixing(&dealt);
                for c in 0..52u8 {
                    let child = self.tree.children[cs + c as usize];
                    if child == crate::tree::SENTINEL || dealt.contains(c) {
                        continue;
                    }
                    let mirrored = valid
                        .iter()
                        .any(|&k| permute_card(c, &self.suit_perms[k]) != c);
                    todo.push((child, dealt.push(c), alone && !mirrored));
                }
            }
        }
        true
    }

    /// Estimated memory for solver arenas, in bytes (f32 storage).
    pub fn arena_bytes(&self) -> u64 {
        self.arena_bytes_for(Storage::F32)
    }

    /// Estimated memory for solver arenas under a given storage mode
    /// (regrets + strategy sums — what DCFR and CFR+ hold).
    pub fn arena_bytes_for(&self, storage: Storage) -> u64 {
        let entries = self.tree.data_size[0] + self.tree.data_size[1];
        match storage {
            Storage::F32 => entries * 2 * 4,
            // 2 bytes per entry plus four per-node f32 scale arrays
            Storage::Compressed => entries * 2 * 2 + self.tree.nodes.len() as u64 * 16,
        }
    }

    /// Extra bytes the PCFR+ prediction arenas add on top of
    /// `arena_bytes_for` (a third, regret-sized pair, allocated lazily on
    /// the first PCFR+ iteration); 0 for the other algorithms.
    pub fn pred_bytes_for(&self, storage: Storage, algo: crate::cfr::Algorithm) -> u64 {
        if algo != crate::cfr::Algorithm::PcfrPlus {
            return 0;
        }
        let entries = self.tree.data_size[0] + self.tree.data_size[1];
        match storage {
            Storage::F32 => entries * 4,
            // 2 bytes per entry plus two per-node f32 scale arrays
            Storage::Compressed => entries * 2 + self.tree.nodes.len() as u64 * 8,
        }
    }

    /// Arena memory for a given algorithm: `arena_bytes_for` plus the
    /// PCFR+ prediction arenas when applicable (1.5x the DCFR estimate).
    pub fn arena_bytes_for_algo(&self, storage: Storage, algo: crate::cfr::Algorithm) -> u64 {
        self.arena_bytes_for(storage) + self.pred_bytes_for(storage, algo)
    }

    /// Bytes held by the tree itself (nodes, child slots, actions) — the
    /// part of a spot's memory that exists before any arena is allocated.
    pub fn tree_bytes(&self) -> u64 {
        self.tree.bytes()
    }

    /// Rough VRAM needed to solve this spot on the GPU: per-node hand staging
    /// buffers, f32 regret+strategy arenas, and slack for river/lock tables.
    /// CPU-only (no CUDA), so the UI can show the estimate up front even
    /// when the `gpu` feature is off. Mirrors `gpu::GpuSolver`'s allocations.
    pub fn vram_estimate_bytes(&self) -> u64 {
        let n = self.tree.nodes.len() as u64;
        let nh0 = self.hands[0].len() as u64;
        let nh1 = self.hands[1].len() as u64;
        let nh_max = nh0.max(nh1);
        // Count every potential writer, including non-representative chance
        // branches. This conservatively covers either isomorphism setting.
        let mut reach_blocks = [1u64; 2];
        for node in &self.tree.nodes {
            match node.kind {
                crate::tree::KIND_ACTION => {
                    reach_blocks[node.player as usize] += node.num_children as u64;
                }
                crate::tree::KIND_CHANCE => {
                    let start = node.children_start as usize;
                    let children = self.tree.children[start..start + 52]
                        .iter()
                        .filter(|&&child| child != crate::tree::SENTINEL)
                        .count() as u64;
                    reach_blocks[0] += children;
                    reach_blocks[1] += children;
                }
                _ => {}
            }
        }
        let staging = (reach_blocks[0] * nh0 + reach_blocks[1] * nh1 + n * nh_max) * 4;
        let arenas = (self.tree.data_size[0] + self.tree.data_size[1]) * 2 * 4;
        staging + arenas + 512 * 1024 * 1024
    }

    pub fn num_action_nodes(&self) -> usize {
        self.tree
            .nodes
            .iter()
            .filter(|n| n.kind == crate::tree::KIND_ACTION)
            .count()
    }
}

fn build_river_table(
    board: &[Card],
    board_mask: u64,
    hands: &[Vec<HandInfo>; 2],
    tree: &Tree,
) -> RiverTable {
    let root_street = (board.len() - 3) as u8;

    let eval_board = |extra: &[Card]| -> Box<RiverBoardEval> {
        let mut full = [0u8; 5];
        full[..board.len()].copy_from_slice(board);
        full[board.len()..board.len() + extra.len()].copy_from_slice(extra);
        debug_assert_eq!(board.len() + extra.len(), 5);
        let mut extra_mask = 0u64;
        for &c in extra {
            extra_mask |= card_mask(c);
        }
        let mut sorted: [Vec<(u32, u16)>; 2] = [Vec::new(), Vec::new()];
        let mut cards7 = [0u8; 7];
        cards7[..5].copy_from_slice(&full);
        for p in 0..2 {
            let mut v: Vec<(u32, u16)> = Vec::with_capacity(hands[p].len());
            for (i, h) in hands[p].iter().enumerate() {
                if h.mask & extra_mask != 0 {
                    continue;
                }
                cards7[5] = h.c1;
                cards7[6] = h.c2;
                v.push((evaluate7(&cards7), i as u16));
            }
            v.sort_unstable();
            sorted[p] = v;
        }
        Box::new(RiverBoardEval { sorted })
    };

    let entries: Vec<Option<Box<RiverBoardEval>>> = match root_street {
        2 => vec![Some(eval_board(&[]))],
        1 => {
            let mut slots: Vec<Option<Box<RiverBoardEval>>> = (0..52).map(|_| None).collect();
            let computed: Vec<(usize, Box<RiverBoardEval>)> = (0..52u8)
                .into_par_iter()
                .filter(|&c| board_mask & card_mask(c) == 0)
                .map(|c| (c as usize, eval_board(&[c])))
                .collect();
            for (i, e) in computed {
                slots[i] = Some(e);
            }
            slots
        }
        _ => {
            let mut slots: Vec<Option<Box<RiverBoardEval>>> = (0..52 * 52).map(|_| None).collect();
            let pairs: Vec<(u8, u8)> = {
                let mut v = Vec::new();
                for a in 0..52u8 {
                    if board_mask & card_mask(a) != 0 {
                        continue;
                    }
                    for b in (a + 1)..52 {
                        if board_mask & card_mask(b) != 0 {
                            continue;
                        }
                        v.push((a, b));
                    }
                }
                v
            };
            let computed: Vec<(usize, Box<RiverBoardEval>)> = pairs
                .into_par_iter()
                .map(|(a, b)| (a as usize * 52 + b as usize, eval_board(&[a, b])))
                .collect();
            for (i, e) in computed {
                slots[i] = Some(e);
            }
            slots
        }
    };

    // Reserve room for *every* live hand, including the slot headers.
    // Use the smaller arena payload (two 16-bit stores) so a later
    // change of storage cannot take us over budget. No bets, no cache.
    let mut river = RiverTable::new(root_street, entries);
    let rows: usize = river
        .entries
        .iter()
        .flatten()
        .map(|e| e.sorted[0].len() + e.sorted[1].len())
        .sum();
    let bytes =
        river.entries.len() * size_of::<OnceLock<ShowdownTable>>() + rows * size_of::<RiverHand>();
    let entries: u64 = tree.data_size.iter().sum();
    if entries > 0 && (root_street == 2 || bytes as u64 * 16 <= entries * 4) {
        river.sweeps = (0..river.entries.len()).map(|_| OnceLock::new()).collect();
    }
    river
}

// ---------------------------------------------------------------------------
// Terminal node evaluation
// ---------------------------------------------------------------------------

/// Reach the opponent holds: in all, and with each card. At `K` endings side
/// by side, which takes hardly longer than one (`river.rs`).
///
/// Cards are 0 to 51. The 64 slots only let the compiler see that a card
/// masked with 63 is inside, so the loops below need no bounds checks.
struct Held<const K: usize> {
    all: [f64; K],
    with: [[f64; K]; 64],
}

#[inline(always)]
fn add_to<const K: usize>(sum: &mut [f64; K], x: [f64; K]) {
    for k in 0..K {
        sum[k] += x[k];
    }
}

impl<const K: usize> Held<K> {
    fn new() -> Self {
        Held {
            all: [0.0; K],
            with: [[0.0; K]; 64],
        }
    }

    #[inline(always)]
    fn add(&mut self, c1: Card, c2: Card, reach: [f32; K]) {
        let r = reach.map(f64::from);
        add_to(&mut self.all, r);
        add_to(&mut self.with[(c1 & 63) as usize], r);
        add_to(&mut self.with[(c2 & 63) as usize], r);
    }

    /// Reach left once a hand blocks both its cards. The same combo is taken
    /// off twice; callers add it back where they counted it.
    #[inline(always)]
    fn beside(&self, c1: Card, c2: Card) -> [f64; K] {
        let one = &self.with[(c1 & 63) as usize];
        let two = &self.with[(c2 & 63) as usize];
        std::array::from_fn(|k| self.all[k] - one[k] - two[k])
    }
}

/// Counterfactual value at a fold terminal: `amount` per unit of compatible
/// opponent reach.
pub fn fold_cfv(
    hands_me: &[HandInfo],
    hands_opp: &[HandInfo],
    reach_opp: &[f32],
    same_combo_me: &[u32],
    amount: f32,
    out: &mut [f32],
) {
    folds::<1>(
        hands_me,
        hands_opp,
        reach_opp.as_chunks().0,
        same_combo_me,
        [amount],
        out.as_chunks_mut().0,
    )
}

/// `fold_cfv` at `K` endings, every hand's numbers for them side by side.
pub(crate) fn folds<const K: usize>(
    hands_me: &[HandInfo],
    hands_opp: &[HandInfo],
    reach_opp: &[[f32; K]],
    same_combo_me: &[u32],
    amounts: [f32; K],
    out: &mut [[f32; K]],
) {
    let mut held = Held::<K>::new();
    // Hands come in runs that share their first card (combo order). Its sum
    // stays in a register over the run: through memory, every hand would wait
    // for the one before it.
    let (mut first, mut sum) = (0u8, [0f64; K]);
    for (h, r) in hands_opp.iter().zip(&reach_opp[..hands_opp.len()]) {
        if h.c1 != first {
            held.with[(first & 63) as usize] = sum;
            first = h.c1;
            sum = held.with[(first & 63) as usize];
        }
        let r = r.map(f64::from);
        add_to(&mut held.all, r);
        add_to(&mut sum, r);
        add_to(&mut held.with[(h.c2 & 63) as usize], r);
    }
    held.with[(first & 63) as usize] = sum;
    let n = hands_me.len();
    let mine = hands_me.iter().zip(&same_combo_me[..n]);
    for ((h, &same), out) in mine.zip(&mut out[..n]) {
        let same_r = if same != SENTINEL {
            reach_opp[same as usize]
        } else {
            [0.0; K]
        };
        let beside = held.beside(h.c1, h.c2);
        for k in 0..K {
            // Restore the double-blocked combo before narrowing.
            let valid = beside[k] + same_r[k] as f64;
            out[k] = (amounts[k] as f64 * valid) as f32;
        }
    }
}

/// Counterfactual value at a showdown. `out` must be zeroed by the caller;
/// only hands valid on this river board are written.
#[allow(clippy::too_many_arguments)]
pub fn showdown_cfv(
    eval: &RiverBoardEval,
    me: usize,
    hands_me: &[HandInfo],
    hands_opp: &[HandInfo],
    reach_opp: &[f32],
    same_combo_me: &[u32],
    win: f32,
    lose: f32,
    tie: f32,
    out: &mut [f32],
) {
    price::<_, 1>(
        &eval.sorted[me],
        &eval.sorted[1 - me],
        [hands_me, hands_opp],
        reach_opp.as_chunks().0,
        same_combo_me,
        [win, lose, tie].map(|x| [x]),
        out.as_chunks_mut().0,
    )
}

/// The same sweep either compares two ranks or uses precomputed bounds.
/// Positions are in sorted order. The hand index addresses the reach vector.
trait Ranked: Sized {
    fn hand(&self, hands: &[HandInfo]) -> (usize, Card, Card);
    fn beats(&self, opponents: &[Self], j: usize) -> bool;
    fn loses_to(&self, opponents: &[Self], end: usize) -> bool;
}

impl Ranked for (u32, u16) {
    fn hand(&self, hands: &[HandInfo]) -> (usize, Card, Card) {
        let i = self.1 as usize;
        (i, hands[i].c1, hands[i].c2)
    }
    fn beats(&self, opponents: &[Self], j: usize) -> bool {
        j < opponents.len() && opponents[j].0 < self.0
    }
    fn loses_to(&self, opponents: &[Self], end: usize) -> bool {
        end > 0 && opponents[end - 1].0 > self.0
    }
}

impl Ranked for RiverHand {
    fn hand(&self, _: &[HandInfo]) -> (usize, Card, Card) {
        (self.index as usize, self.c1, self.c2)
    }
    fn beats(&self, _: &[Self], j: usize) -> bool {
        j < self.lower as usize
    }
    fn loses_to(&self, _: &[Self], end: usize) -> bool {
        end > self.upper as usize
    }
}

impl Spot {
    /// `showdown_cfv` at `K` endings on one board, every hand's numbers for
    /// them side by side. `pays`: for a win, a loss and a split pot.
    pub(crate) fn price_showdowns<const K: usize>(
        &self,
        dealt: &Dealt,
        p: usize,
        reach: &[[f32; K]],
        pays: [[f32; K]; 3],
        out: &mut [[f32; K]],
    ) {
        let eval = self.river.get(dealt);
        let hands = [self.hands[p].as_slice(), self.hands[1 - p].as_slice()];
        if let Some(slot) = self.river.sweeps.get(self.river.key(dealt)) {
            let table = slot.get_or_init(|| eval.prepare(&self.hands));
            price(
                &table[p],
                &table[1 - p],
                hands,
                reach,
                &self.same_combo[p],
                pays,
                out,
            );
        } else {
            price(
                &eval.sorted[p],
                &eval.sorted[1 - p],
                hands,
                reach,
                &self.same_combo[p],
                pays,
                out,
            )
        }
    }
}

fn price<H: Ranked, const K: usize>(
    mine: &[H],
    opps: &[H],
    hands: [&[HandInfo]; 2],
    reach: &[[f32; K]],
    same: &[u32],
    pays: [[f32; K]; 3],
    out: &mut [[f32; K]],
) {
    let sweep = if pays[2] == [0.0; K] {
        showdown::<false, H, K>
    } else {
        showdown::<true, H, K>
    };
    let pays = pays.map(|pays| pays.map(f64::from));
    sweep(mine, opps, hands, reach, same, pays, out);
}

/// Both paths sum in the same order. Only the location of the rank
/// boundaries differs. Split pots with zero pay need no tie calculation.
fn showdown<const TIES: bool, H: Ranked, const K: usize>(
    mine: &[H],
    opps: &[H],
    [hands_me, hands_opp]: [&[HandInfo]; 2],
    reach_opp: &[[f32; K]],
    same_combo_me: &[u32],
    [win, lose, tie]: [[f64; K]; 3],
    out: &mut [[f32; K]],
) {
    // Pass 1 (ascending): strictly weaker opponent reach for each of my hands,
    // in the order of `mine`. Run on to the strongest hand, the same sums are
    // the opponent's whole reach.
    // Keep both sweeps in f64 until the tie mass and payoff are complete.
    let mut lower = [std::mem::MaybeUninit::<[f64; K]>::uninit(); NUM_COMBOS];
    let lower = &mut lower[..mine.len()];
    let mut all = Held::<K>::new();
    let mut j = 0;
    for (h, slot) in mine.iter().zip(&mut *lower) {
        while h.beats(opps, j) {
            let (i, a, b) = opps[j].hand(hands_opp);
            all.add(a, b, reach_opp[i]);
            j += 1;
        }
        let (_, a, b) = h.hand(hands_me);
        slot.write(all.beside(a, b));
    }
    if TIES {
        for o in &opps[j..] {
            let (i, a, b) = o.hand(hands_opp);
            all.add(a, b, reach_opp[i]);
        }
    }

    // Pass 2 (descending): strictly stronger opponent reach, then finalize.
    let mut above = Held::<K>::new();
    let mut j = opps.len();
    for (h, lo) in mine.iter().zip(&*lower).rev() {
        while h.loses_to(opps, j) {
            j -= 1;
            let (i, a, b) = opps[j].hand(hands_opp);
            above.add(a, b, reach_opp[i]);
        }
        let (i, a, b) = h.hand(hands_me);
        let higher = above.beside(a, b);
        // SAFETY: pass 1 wrote every value
        let lo = unsafe { lo.assume_init_ref() };
        let mut value: [f64; K] = std::array::from_fn(|k| win[k] * lo[k] + lose[k] * higher[k]);
        if TIES {
            let same = same_combo_me[i];
            let same_r = if same != SENTINEL {
                reach_opp[same as usize]
            } else {
                [0.0; K]
            };
            let all = all.beside(a, b);
            for k in 0..K {
                let valid = all[k] + same_r[k] as f64;
                value[k] += tie[k] * (valid - lo[k] - higher[k]);
            }
        }
        out[i] = value.map(|x| x as f32);
    }
}

/// Accumulate win/tie/valid opponent reach per hand for equity calculation.
#[allow(clippy::too_many_arguments)]
pub fn sweep_buckets(
    eval: &RiverBoardEval,
    me: usize,
    hands_me: &[HandInfo],
    hands_opp: &[HandInfo],
    reach_opp: &[f32],
    same_combo_me: &[u32],
    acc_win: &mut [f64],
    acc_tie: &mut [f64],
    acc_valid: &mut [f64],
) {
    let mine = &eval.sorted[me];
    let opps = &eval.sorted[1 - me];

    let mut t_all = 0f64;
    let mut s_all = [0f64; 52];
    for &(_, j) in opps {
        let r = reach_opp[j as usize] as f64;
        let h = &hands_opp[j as usize];
        t_all += r;
        s_all[h.c1 as usize] += r;
        s_all[h.c2 as usize] += r;
    }

    let mut lower = vec![0f64; mine.len()];
    {
        let mut t = 0f64;
        let mut s = [0f64; 52];
        let mut j = 0usize;
        for (k, &(stren, i)) in mine.iter().enumerate() {
            while j < opps.len() && opps[j].0 < stren {
                let jj = opps[j].1 as usize;
                let r = reach_opp[jj] as f64;
                let h = &hands_opp[jj];
                t += r;
                s[h.c1 as usize] += r;
                s[h.c2 as usize] += r;
                j += 1;
            }
            let h = &hands_me[i as usize];
            lower[k] = t - s[h.c1 as usize] - s[h.c2 as usize];
        }
    }
    {
        let mut t = 0f64;
        let mut s = [0f64; 52];
        let mut j = opps.len();
        for k in (0..mine.len()).rev() {
            let (stren, i) = mine[k];
            while j > 0 && opps[j - 1].0 > stren {
                j -= 1;
                let jj = opps[j].1 as usize;
                let r = reach_opp[jj] as f64;
                let h = &hands_opp[jj];
                t += r;
                s[h.c1 as usize] += r;
                s[h.c2 as usize] += r;
            }
            let h = &hands_me[i as usize];
            let higher = t - s[h.c1 as usize] - s[h.c2 as usize];
            let same = same_combo_me[i as usize];
            let same_r = if same != SENTINEL {
                reach_opp[same as usize] as f64
            } else {
                0.0
            };
            let valid = t_all - s_all[h.c1 as usize] - s_all[h.c2 as usize] + same_r;
            let i = i as usize;
            acc_win[i] += lower[k];
            acc_tie[i] += valid - lower[k] - higher;
            acc_valid[i] += valid;
        }
    }
}

#[cfg(test)]
mod terminal_tests {
    use super::*;

    // The terminals as they were first written, every sum on its own.

    fn plain_fold(
        hands_me: &[HandInfo],
        hands_opp: &[HandInfo],
        reach_opp: &[f32],
        same_combo_me: &[u32],
        amount: f32,
        out: &mut [f32],
    ) {
        let mut t = 0f64;
        let mut s = [0f64; 52];
        for (j, h) in hands_opp.iter().enumerate() {
            let r = reach_opp[j] as f64;
            t += r;
            s[h.c1 as usize] += r;
            s[h.c2 as usize] += r;
        }
        for (i, h) in hands_me.iter().enumerate() {
            let same = same_combo_me[i];
            let same_r = if same != SENTINEL {
                reach_opp[same as usize]
            } else {
                0.0
            };
            // Restore the double-blocked combo before narrowing.
            let valid = t - s[h.c1 as usize] - s[h.c2 as usize] + same_r as f64;
            out[i] = (amount as f64 * valid) as f32;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn plain_showdown(
        eval: &RiverBoardEval,
        me: usize,
        hands_me: &[HandInfo],
        hands_opp: &[HandInfo],
        reach_opp: &[f32],
        same_combo_me: &[u32],
        win: f32,
        lose: f32,
        tie: f32,
        out: &mut [f32],
    ) {
        let mine = &eval.sorted[me];
        let opps = &eval.sorted[1 - me];

        let mut t_all = 0f64;
        let mut s_all = [0f64; 52];
        for &(_, j) in opps {
            let r = reach_opp[j as usize] as f64;
            let h = &hands_opp[j as usize];
            t_all += r;
            s_all[h.c1 as usize] += r;
            s_all[h.c2 as usize] += r;
        }

        // Pass 1 (ascending): strictly weaker opponent reach for each of my hands.
        // Keep both sweeps in f64 until the tie mass and payoff are complete.
        let mut lower = [0f64; NUM_COMBOS];
        {
            let mut t = 0f64;
            let mut s = [0f64; 52];
            let mut j = 0usize;
            for &(stren, i) in mine {
                while j < opps.len() && opps[j].0 < stren {
                    let jj = opps[j].1 as usize;
                    let r = reach_opp[jj] as f64;
                    let h = &hands_opp[jj];
                    t += r;
                    s[h.c1 as usize] += r;
                    s[h.c2 as usize] += r;
                    j += 1;
                }
                let h = &hands_me[i as usize];
                lower[i as usize] = t - s[h.c1 as usize] - s[h.c2 as usize];
            }
        }

        // Pass 2 (descending): strictly stronger opponent reach, then finalize.
        {
            let mut t = 0f64;
            let mut s = [0f64; 52];
            let mut j = opps.len();
            for k in (0..mine.len()).rev() {
                let (stren, i) = mine[k];
                while j > 0 && opps[j - 1].0 > stren {
                    j -= 1;
                    let jj = opps[j].1 as usize;
                    let r = reach_opp[jj] as f64;
                    let h = &hands_opp[jj];
                    t += r;
                    s[h.c1 as usize] += r;
                    s[h.c2 as usize] += r;
                }
                let h = &hands_me[i as usize];
                let higher = t - s[h.c1 as usize] - s[h.c2 as usize];
                let same = same_combo_me[i as usize];
                let same_r = if same != SENTINEL {
                    reach_opp[same as usize]
                } else {
                    0.0
                };
                let valid = t_all - s_all[h.c1 as usize] - s_all[h.c2 as usize] + same_r as f64;
                let lo = lower[i as usize];
                let ti = valid - lo - higher;
                out[i as usize] = (win as f64 * lo + lose as f64 * higher + tie as f64 * ti) as f32;
            }
        }
    }

    /// `fold_cfv` and `showdown_cfv` take shortcuts, but every sum still adds
    /// the same reaches in the same order.
    #[test]
    fn terminals_are_the_plain_sums_to_the_bit() {
        let mut spot: SpotConfig =
            serde_json::from_str(include_str!("../../../bench_spot.json")).unwrap();
        let mut k = 11u32;
        let mut next = move || {
            k = k.wrapping_mul(1664525).wrapping_add(1013904223);
            (k >> 8) as f32 / (1u32 << 24) as f32
        };
        for (board, range_oop) in [
            ("Ks7h2d5c", spot.range_oop.clone()),
            ("AsKsQsJs", "22+,A2s+,A2o+,K2s+,K2o+".into()), // one royal flush for everybody
            ("7h7d2c2s", "AA,KK,72s".into()),
        ] {
            spot.board = board.into();
            spot.range_oop = range_oop;
            let spot = Spot::new(spot.clone()).unwrap();
            for card in (0..52u8).filter(|&c| spot.board_mask & card_mask(c) == 0) {
                let eval = spot.river.get(&Dealt::default().push(card));
                let table = eval.prepare(&spot.hands);
                for (p, hole) in [(0, 0.0), (1, 0.0), (0, 0.6), (1, 0.6), (0, 1.0)] {
                    let (me, opp) = (&spot.hands[p], &spot.hands[1 - p]);
                    let same = &spot.same_combo[p];
                    let reach: Vec<f32> = opp
                        .iter()
                        .map(|h| {
                            if h.mask & card_mask(card) != 0 || next() < hole {
                                0.0
                            } else {
                                next() * 10f32.powf(-6.0 * next())
                            }
                        })
                        .collect();
                    let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
                    let mut got = vec![0f32; me.len()];
                    let mut want = got.clone();
                    fold_cfv(me, opp, &reach, same, -31.7, &mut got);
                    plain_fold(me, opp, &reach, same, -31.7, &mut want);
                    assert_eq!(bits(&got), bits(&want), "fold, {board} {card} {p}");
                    for (win, lose, tie) in [(29.3, -31.7, -1.2), (31.7, -31.7, 0.0)] {
                        got.fill(0.0);
                        want.fill(0.0);
                        showdown_cfv(eval, p, me, opp, &reach, same, win, lose, tie, &mut got);
                        plain_showdown(eval, p, me, opp, &reach, same, win, lose, tie, &mut want);
                        let which = format!("showdown, {board} {card} {p} {tie}");
                        assert_eq!(bits(&got), bits(&want), "{which}");
                        got.fill(0.0);
                        price::<_, 1>(
                            &table[p],
                            &table[1 - p],
                            [me, opp],
                            reach.as_chunks().0,
                            same,
                            [win, lose, tie].map(|x| [x]),
                            got.as_chunks_mut().0,
                        );
                        assert_eq!(bits(&got), bits(&want), "cached {which}");
                    }
                }
            }
        }
    }
}
