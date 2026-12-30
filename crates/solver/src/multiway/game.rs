//! A three-player postflop spot: board, the three ranges, the tree and the
//! per-river-board hand strengths every terminal evaluation needs.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::tree::{MwTree, MwTreeBuilder, MwTreeConfig, NP};
use crate::{cards::*, evaluator::evaluate7, game::HandInfo, range::Range};

pub const NO_HAND: u16 = u16::MAX;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MwSpotConfig {
    pub board: String,
    /// Ranges in postflop action order (first to act first).
    pub ranges: [String; NP],
    pub tree: MwTreeConfig,
    /// Seat names of the three players, in the same order (labels only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seats: Option<[String; NP]>,
}

/// Hand strengths on one board: the five cards of a river, or for WHY the
/// board as it lies.
pub struct MwRiverEval {
    /// Strength by combo index (0 for combos touching the board).
    pub rank: Vec<u32>,
    /// Strength by ordered card pair, rank_pair[a*52+b] (dense lookups).
    pub rank_pair: Vec<u32>,
    /// Each player's valid hands as (strength, hand index), ascending.
    pub sorted: [Vec<(u32, u16)>; NP],
    /// The same hands with their cards, for the walks of `eval`.
    pub(super) places: [Vec<Place>; NP],
}

/// One hand in strength order.
#[derive(Clone, Copy)]
pub(super) struct Place {
    /// Hands of any player with the same strength have the same class;
    /// a stronger hand has a higher one.
    pub class: u16,
    pub hand: u16,
    pub cards: [u8; 2],
}

impl MwRiverEval {
    /// On a board of three to five cards.
    pub fn new(board: &[Card], hands: &[Vec<HandInfo>; NP]) -> MwRiverEval {
        let n = board.len();
        let mut full = [0u8; 7];
        full[..n].copy_from_slice(board);
        let mask = board.iter().fold(0u64, |m, &c| m | card_mask(c));
        let mut rank = vec![0u32; NUM_COMBOS];
        let mut rank_pair = vec![0u32; 52 * 52];
        // Walk combo_index in order instead of inverting it for each hand.
        // Both tables leave card collisions (and the diagonal) at zero.
        for hi in 1..52u8 {
            if mask & card_mask(hi) != 0 {
                continue;
            }
            full[n] = hi;
            for lo in 0..hi {
                if mask & card_mask(lo) != 0 {
                    continue;
                }
                full[n + 1] = lo;
                let strength = evaluate7(&full[..n + 2]);
                rank[combo_index(hi, lo)] = strength;
                rank_pair[hi as usize * 52 + lo as usize] = strength;
                rank_pair[lo as usize * 52 + hi as usize] = strength;
            }
        }
        let sorted: [Vec<(u32, u16)>; NP] = std::array::from_fn(|p| {
            let mut v = Vec::with_capacity(hands[p].len());
            for (i, h) in hands[p].iter().enumerate() {
                if h.mask & mask == 0 {
                    v.push((rank[combo_index(h.c1, h.c2)], i as u16));
                }
            }
            v.sort_unstable();
            v
        });
        // Merge the three strength orders. The length already emitted for a
        // player is its cursor. Consume every tie before advancing the class.
        let mut places: [Vec<Place>; NP] =
            std::array::from_fn(|p| Vec::with_capacity(sorted[p].len()));
        let mut class = 0;
        while let Some(strength) = (0..NP)
            .filter_map(|p| sorted[p].get(places[p].len()).map(|x| x.0))
            .min()
        {
            for p in 0..NP {
                while let Some(&(s, hand)) = sorted[p].get(places[p].len()) {
                    if s != strength {
                        break;
                    }
                    let h = &hands[p][hand as usize];
                    places[p].push(Place {
                        class,
                        hand,
                        cards: [h.c1, h.c2],
                    });
                }
            }
            class += 1;
        }
        MwRiverEval {
            rank,
            rank_pair,
            sorted,
            places,
        }
    }

    /// `rank_pair` in the classes of `places`, for the hands someone can hold.
    #[cfg(feature = "card")]
    pub(super) fn class_pair(&self) -> Vec<u32> {
        let mut classes = vec![0; 52 * 52];
        for place in self.places.iter().flatten() {
            let [a, b] = place.cards.map(usize::from);
            classes[a * 52 + b] = place.class.into();
            classes[b * 52 + a] = place.class.into();
        }
        classes
    }
}

pub struct MwRiverTable {
    pub root_street: u8,
    pub entries: Vec<Option<Box<MwRiverEval>>>,
}

impl MwRiverTable {
    /// Same keying as the heads-up table: flop root lo*52+hi, turn root by
    /// the river card, river root 0. `dealt` holds the cards below the root.
    pub fn key(&self, dealt: &[u8]) -> usize {
        match self.root_street {
            2 => 0,
            1 => dealt[0] as usize,
            _ => {
                let (a, b) = (dealt[0].min(dealt[1]), dealt[0].max(dealt[1]));
                a as usize * 52 + b as usize
            }
        }
    }

    pub fn get(&self, dealt: &[u8]) -> &MwRiverEval {
        self.entries[self.key(dealt)]
            .as_deref()
            .expect("river eval missing")
    }
}

pub struct MwSpot {
    pub config: MwSpotConfig,
    pub board: Vec<Card>,
    pub board_mask: u64,
    pub tree: MwTree,
    pub hands: [Vec<HandInfo>; NP],
    pub weights: [Vec<f32>; NP],
    /// combo index -> hand index for each player (NO_HAND if absent).
    pub combo_hand: [Vec<u16>; NP],
    /// combo index of every hand.
    pub hand_combo: [Vec<u16>; NP],
    /// combo index of each unordered card pair: pair_combo[a*52+b].
    pub pair_combo: Vec<u16>,
    pub river: MwRiverTable,
    /// Suit permutations that map the board onto itself as a set (so a pair
    /// or trips on the board may swap its own suits) and fix all three ranges.
    pub suit_perms: Vec<[u8; 4]>,
    pub hand_perm: [Vec<Vec<u16>>; NP],
    mirrors: Mirrors,
    /// Payoff tables when the spot pays tournament prizes or has a side game.
    pub icm: Option<super::icm::MwIcm>,
}

/// The hands that `suit_perms` turn into one another.
struct Mirrors {
    /// Per card, a bit for each permutation that leaves it where it is.
    keep: [u32; 52],
    /// For each set of permutations that dealt cards can leave (but the
    /// identity alone), by player: the first of every hand's mirror images.
    first: Vec<(u32, [Vec<u16>; NP])>,
}

impl Mirrors {
    fn new(perms: &[[u8; 4]], tables: &[Vec<Vec<u16>>; NP]) -> Mirrors {
        let bits = |on: &dyn Fn(&[u8; 4]) -> bool| {
            let set = perms.iter().enumerate().filter(|(_, pm)| on(pm));
            set.fold(0u32, |set, (k, _)| set | 1 << k)
        };
        // Only a card's suit matters for a suit permutation.
        let suits: [u32; 4] = std::array::from_fn(|s| bits(&|pm| pm[s] == s as u8));
        let keep = std::array::from_fn(|c| suits[c % 4]);
        let mut sets = vec![bits(&|_| true)];
        for a in suits {
            sets.extend(suits.map(|b| a & b));
        }
        sets.sort_unstable();
        sets.dedup();
        let first = |set: u32| {
            tables.each_ref().map(|tables| {
                let mut first = tables[0].clone(); // identity
                for (k, table) in tables.iter().enumerate().skip(1) {
                    if set & (1 << k) != 0 {
                        for (x, &y) in first.iter_mut().zip(table) {
                            *x = (*x).min(y);
                        }
                    }
                }
                first
            })
        };
        let more = sets.into_iter().filter(|set| set.count_ones() > 1);
        Mirrors {
            keep,
            first: more.map(|set| (set, first(set))).collect(),
        }
    }
}

/// How big a spot is, known before it is built (`MwSpot::measure`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MwSize {
    pub nodes: u64,
    /// Actions x hands over the decisions: a solve keeps two numbers for each.
    pub entries: u64,
    /// The entries a round goes through: suits that only mirror another one
    /// on this board are left out.
    pub swept: u64,
}

/// The board and every player's hands on it, as a spot holds them.
#[allow(clippy::type_complexity)]
fn board_and_hands(
    config: &MwSpotConfig,
) -> Result<(Vec<Card>, u64, [Vec<HandInfo>; NP], [Vec<u16>; NP]), String> {
    let board = parse_cards(&config.board)?;
    if !(3..=5).contains(&board.len()) {
        return Err("board must have 3 to 5 cards".into());
    }
    let board_mask = board.iter().fold(0u64, |m, &c| m | card_mask(c));
    let mut hands: [Vec<HandInfo>; NP] = Default::default();
    for p in 0..NP {
        let range = Range::parse(&config.ranges[p])?;
        for c1 in 1..52u8 {
            for c2 in 0..c1 {
                let w = range.weights[combo_index(c1, c2)];
                let mask = card_mask(c1) | card_mask(c2);
                if w > 0.0 && mask & board_mask == 0 {
                    hands[p].push(HandInfo {
                        c1,
                        c2,
                        weight: w,
                        mask,
                    });
                }
            }
        }
        if hands[p].is_empty() {
            return Err(format!(
                "player {} range has no combos left after board removal",
                p + 1
            ));
        }
        if hands[p].len() >= NO_HAND as usize {
            return Err("range too large".into());
        }
    }
    let combo_hand = hand_index(&hands);
    Ok((board, board_mask, hands, combo_hand))
}

fn hand_index(hands: &[Vec<HandInfo>; NP]) -> [Vec<u16>; NP] {
    let mut combo_hand: [Vec<u16>; NP] = Default::default();
    for p in 0..NP {
        combo_hand[p] = vec![NO_HAND; NUM_COMBOS];
        for (i, h) in hands[p].iter().enumerate() {
            let k = combo_index(h.c1, h.c2);
            combo_hand[p][k] = i as u16;
        }
    }
    combo_hand
}

impl MwSpot {
    pub fn new(config: MwSpotConfig) -> Result<MwSpot, String> {
        MwSpot::new_with_limit(config, None)
    }

    /// The size of the spot `new` would build. It takes milliseconds where
    /// building a wide one takes seconds and gigabytes, so a caller with
    /// several bet menus to choose from can look at each. An error where the
    /// board, a range or the betting is wrong, or where a single runout has
    /// over `max_nodes` nodes.
    pub fn measure(config: &MwSpotConfig, max_nodes: Option<usize>) -> Result<MwSize, String> {
        let (board, board_mask, hands, combo_hand) = board_and_hands(config)?;
        let root_street = (board.len() - 3) as u8;
        let levels = MwTreeBuilder::measure(
            &config.tree,
            board_mask,
            root_street,
            std::array::from_fn(|p| hands[p].len()),
            max_nodes,
        )?;
        // the runouts there are after 0, 1 and 2 cards, and those that stand
        // for their mirror images
        let perms = suit_symmetries(&board, &hands, &combo_hand).0;
        let free: Vec<u8> = (0..52u8)
            .filter(|&c| board_mask & card_mask(c) == 0)
            .collect();
        let first = |c: u8, perms: &[[u8; 4]]| perms.iter().all(|pm| permute_card(c, pm) >= c);
        let n = free.len() as u64;
        let all = [1, n, n * (n - 1)];
        let mut own = [1u64, 0, 0];
        for &turn in free.iter().filter(|&&c| first(c, &perms)) {
            own[1] += 1;
            let kept: Vec<[u8; 4]> = perms
                .iter()
                .filter(|pm| permute_card(turn, pm) == turn)
                .copied()
                .collect();
            let rivers = free.iter().filter(|&&c| c != turn && first(c, &kept));
            own[2] += rivers.count() as u64;
        }
        let mut size = MwSize {
            nodes: 0,
            entries: 0,
            swept: 0,
        };
        for (k, (nodes, entries)) in levels.into_iter().enumerate() {
            size.nodes += nodes * all[k];
            size.entries += entries * all[k];
            size.swept += entries * own[k];
        }
        Ok(size)
    }

    pub fn new_with_limit(
        config: MwSpotConfig,
        max_nodes: Option<usize>,
    ) -> Result<MwSpot, String> {
        let (board, board_mask, hands, combo_hand) = board_and_hands(&config)?;
        Self::assemble(
            config, board, board_mask, hands, combo_hand, max_nodes, None,
        )
    }

    pub(super) fn from_start(
        config: MwSpotConfig,
        board: Vec<Card>,
        hands: [Vec<HandInfo>; NP],
        start: &super::tree::St,
        sizes: Option<&[crate::tree::BetSize]>,
        max_nodes: Option<usize>,
    ) -> Result<Self, String> {
        let board_mask = board.iter().fold(0, |m, &c| m | card_mask(c));
        let combo_hand = hand_index(&hands);
        Self::assemble(
            config,
            board,
            board_mask,
            hands,
            combo_hand,
            max_nodes,
            Some((start, sizes)),
        )
    }

    fn assemble(
        config: MwSpotConfig,
        board: Vec<Card>,
        board_mask: u64,
        hands: [Vec<HandInfo>; NP],
        combo_hand: [Vec<u16>; NP],
        max_nodes: Option<usize>,
        branch: Option<(&super::tree::St, Option<&[crate::tree::BetSize]>)>,
    ) -> Result<Self, String> {
        let hand_combo: [Vec<u16>; NP] = std::array::from_fn(|p| {
            let combo = |h: &HandInfo| combo_index(h.c1, h.c2) as u16;
            hands[p].iter().map(combo).collect()
        });
        let mut pair_combo = vec![u16::MAX; 52 * 52];
        for a in 1..52u8 {
            for b in 0..a {
                let combo = combo_index(a, b) as u16;
                pair_combo[a as usize * 52 + b as usize] = combo;
                pair_combo[b as usize * 52 + a as usize] = combo;
            }
        }
        // Every deal needs three mutually disjoint hands.
        let triple = triple_mass(&hands);
        if triple <= 0.0 {
            return Err("the three ranges are mutually impossible after card removal".into());
        }
        let weights: [Vec<f32>; NP] =
            std::array::from_fn(|p| hands[p].iter().map(|h| h.weight).collect());
        let root_street = (board.len() - 3) as u8;
        let counts = std::array::from_fn(|p| hands[p].len());
        let tree = match branch {
            Some((start, sizes)) => {
                MwTreeBuilder::build_from(&config.tree, board_mask, counts, max_nodes, start, sizes)
            }
            None => MwTreeBuilder::build(&config.tree, board_mask, root_street, counts, max_nodes),
        }?;
        let icm = match (&config.tree.icm, &config.tree.side_gains) {
            (Some(_), Some(_)) => return Err(crate::side_game::NOT_WITH_ICM.into()),
            (None, Some(gains)) => {
                crate::side_game::validate_gains(gains, NP)?;
                Some(super::icm::MwIcm::build_side(&tree, gains))
            }
            (Some(icm), None) => {
                if icm.behind.is_some() {
                    return Err(
                        "3-way ICM takes each player's stack from the tree: leave behind unset"
                            .into(),
                    );
                }
                let min = config
                    .tree
                    .stacks
                    .iter()
                    .copied()
                    .fold(f64::INFINITY, f64::min);
                icm.validate(NP, min, config.tree.rake_pct)?;
                Some(super::icm::MwIcm::build(&tree, icm))
            }
            (None, None) => None,
        };
        let river = build_river_table(&board, board_mask, &hands);
        let (suit_perms, hand_perm) = suit_symmetries(&board, &hands, &combo_hand);
        let mirrors = Mirrors::new(&suit_perms, &hand_perm);
        Ok(MwSpot {
            config,
            board,
            board_mask,
            tree,
            hands,
            weights,
            combo_hand,
            hand_combo,
            pair_combo,
            river,
            suit_perms,
            hand_perm,
            mirrors,
            icm,
        })
    }

    /// Player p's payoff table at a terminal: chips (with what a side game
    /// adds), or ICM values in bb equivalents (see `tree::payoff_table` for
    /// the layout).
    pub fn payoff_table(&self, node: &super::tree::MwNode, p: usize) -> [[f64; 3]; 3] {
        match &self.icm {
            Some(icm) => icm.table(node, p),
            None => super::tree::payoff_table(
                node,
                p,
                self.tree.config.rake_pct,
                self.tree.config.rake_cap,
            ),
        }
    }

    /// Solver arena bytes (regrets + strategy sums).
    pub fn arena_bytes(&self, storage: crate::store::Storage) -> u64 {
        let e: u64 = self.tree.data_size.iter().sum();
        match storage {
            crate::store::Storage::F32 => e * 8,
            // A scale per node for each of the three players' two stores.
            crate::store::Storage::Compressed => {
                e * 4 + self.tree.nodes.len() as u64 * 8 * NP as u64
            }
        }
    }

    pub fn perms_fixing(&self, dealt: &[u8]) -> Vec<usize> {
        self.suit_perms
            .iter()
            .enumerate()
            .filter(|(_, pm)| dealt.iter().all(|&c| permute_card(c, pm) == c))
            .map(|(k, _)| k)
            .collect()
    }

    /// Per hand of player p, the first of the hands it turns into when suits
    /// swap that the board and the dealt cards leave alike. `None` when every
    /// hand is its own.
    pub fn mirrors(&self, p: usize, dealt: &[u8]) -> Option<&[u16]> {
        let set = dealt.iter().map(|&c| self.mirrors.keep[c as usize]);
        let set = set.fold(self.mirrors.first.last()?.0, |a, b| a & b);
        let of_set = self.mirrors.first.iter().find(|m| m.0 == set)?;
        Some(&of_set.1[p])
    }

    /// The card standing for `c` among its suit twins, and the index of the
    /// suit permutation that maps `c` onto it. `valid` are the permutations
    /// that fix the cards dealt so far (`perms_fixing`).
    pub fn card_rep(&self, c: u8, valid: &[usize]) -> (u8, usize) {
        let (mut rep, mut k_rep) = (c, 0);
        for &k in valid {
            let pc = permute_card(c, &self.suit_perms[k]);
            if pc < rep {
                rep = pc;
                k_rep = k;
            }
        }
        (rep, k_rep)
    }

    /// Total weight of mutually compatible hand triples at the root.
    pub fn root_triple_mass(&self) -> f64 {
        triple_mass(&self.hands)
    }

    pub fn num_action_nodes(&self) -> usize {
        self.tree
            .nodes
            .iter()
            .filter(|n| n.kind == super::tree::KIND_ACTION)
            .count()
    }
}

fn triple_mass(hands: &[Vec<HandInfo>; NP]) -> f64 {
    // O(n0 * n1) with per-card sums for the third range.
    let mut s2 = [0f64; 52];
    let mut t2 = 0f64;
    let mut combo2 = vec![[0f64; 52]; 52];
    for h in &hands[2] {
        let w = h.weight as f64;
        t2 += w;
        s2[h.c1 as usize] += w;
        s2[h.c2 as usize] += w;
        combo2[h.c1 as usize][h.c2 as usize] += w;
        combo2[h.c2 as usize][h.c1 as usize] += w;
    }
    let mut total = 0f64;
    for h0 in &hands[0] {
        let (a, b) = (h0.c1 as usize, h0.c2 as usize);
        let remaining = t2 - s2[a] - s2[b];
        let (pa, pb) = (&combo2[a], &combo2[b]);
        for h1 in &hands[1] {
            if h0.mask & h1.mask != 0 {
                continue;
            }
            let (c, d) = (h1.c1 as usize, h1.c2 as usize);
            // Preserve the subtraction order and the six pair corrections
            // in (a,b,c,d) order, including for fractional weights.
            let v =
                remaining - s2[c] - s2[d] + pa[b] + pa[c] + pa[d] + pb[c] + pb[d] + combo2[c][d];
            total += h0.weight as f64 * h1.weight as f64 * v;
        }
    }
    total
}

fn build_river_table(board: &[Card], board_mask: u64, hands: &[Vec<HandInfo>; NP]) -> MwRiverTable {
    let root_street = (board.len() - 3) as u8;
    let eval_board = |extra: &[Card]| {
        let mut full = [0; 5];
        full[..board.len()].copy_from_slice(board);
        full[board.len()..].copy_from_slice(extra);
        Box::new(MwRiverEval::new(&full, hands))
    };
    let entries = match root_street {
        2 => vec![Some(eval_board(&[]))],
        1 => (0..52u8)
            .into_par_iter()
            .map(|c| (board_mask & card_mask(c) == 0).then(|| eval_board(&[c])))
            .collect(),
        _ => (0..52 * 52usize)
            .into_par_iter()
            .map(|i| {
                let (a, b) = ((i / 52) as u8, (i % 52) as u8);
                (a < b && board_mask & (card_mask(a) | card_mask(b)) == 0)
                    .then(|| eval_board(&[a, b]))
            })
            .collect(),
    };
    MwRiverTable {
        root_street,
        entries,
    }
}

#[allow(clippy::type_complexity)]
fn suit_symmetries(
    board: &[Card],
    hands: &[Vec<HandInfo>; NP],
    combo_hand: &[Vec<u16>; NP],
) -> (Vec<[u8; 4]>, [Vec<Vec<u16>>; NP]) {
    let mut perms = Vec::new();
    let mut tables: [Vec<Vec<u16>>; NP] = Default::default();
    for a in 0..4u8 {
        for b in 0..4u8 {
            for c in 0..4u8 {
                for d in 0..4u8 {
                    let pm = [a, b, c, d];
                    let mut seen = [false; 4];
                    if !pm
                        .iter()
                        .all(|&s| !std::mem::replace(&mut seen[s as usize], true))
                    {
                        continue;
                    }
                    if board
                        .iter()
                        .any(|&c| !board.contains(&permute_card(c, &pm)))
                    {
                        continue;
                    }
                    let mut tb = hands.each_ref().map(|h| Vec::with_capacity(h.len()));
                    let mut ok = true;
                    'p: for p in 0..NP {
                        for h in &hands[p] {
                            let k = combo_index(permute_card(h.c1, &pm), permute_card(h.c2, &pm));
                            let j = combo_hand[p][k];
                            // Exact weight equality guarantees suit_perms is
                            // closed under composition (a mathematical subgroup
                            // of S4), which canonicalization and symmetrization
                            // require.
                            if j == NO_HAND || hands[p][j as usize].weight != h.weight {
                                ok = false;
                                break 'p;
                            }
                            tb[p].push(j);
                        }
                    }
                    if ok {
                        perms.push(pm);
                        for p in 0..NP {
                            tables[p].push(std::mem::take(&mut tb[p]));
                        }
                    }
                }
            }
        }
    }
    if let Some(id) = perms.iter().position(|pm| *pm == [0, 1, 2, 3]) {
        perms.swap(0, id);
        for t in tables.iter_mut() {
            t.swap(0, id);
        }
    }
    (perms, tables)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_match_the_sorted_union_including_ties_and_empty_ranges() {
        let cfg = MwSpotConfig {
            board: "2c3c4c".into(),
            ranges: ["AA,KK,AKs", "Ac5c", "QQ,22,AKs,65o"].map(String::from),
            tree: MwTreeConfig::uniform(30.0, 90.0, &[], &[]),
            seats: None,
        };
        let (_, _, hands, _) = board_and_hands(&cfg).unwrap();
        for board in ["2c3c4c", "2c3c4cAc", "2c3c4c5c6c", "2c3c4c4h4s"] {
            let eval = MwRiverEval::new(&parse_cards(board).unwrap(), &hands);
            let mut union: Vec<_> = eval.sorted.iter().flatten().map(|h| h.0).collect();
            union.sort_unstable();
            union.dedup();
            for (p, range) in hands.iter().enumerate() {
                assert_eq!(eval.places[p].len(), eval.sorted[p].len());
                for (place, &(strength, hand)) in eval.places[p].iter().zip(&eval.sorted[p]) {
                    let h = &range[hand as usize];
                    assert_eq!(
                        place.class as usize,
                        union.binary_search(&strength).unwrap()
                    );
                    assert_eq!(place.hand, hand);
                    assert_eq!(place.cards, [h.c1, h.c2]);
                }
            }
        }
    }
}
