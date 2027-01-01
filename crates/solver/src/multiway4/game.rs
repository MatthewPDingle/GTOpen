//! Ordered public histories and unordered river strength tables.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};

use super::{
    eval,
    payoff::Payoffs,
    tree::{Mw4TreeConfig, Tree, NP},
};
use crate::{cards::*, evaluator::evaluate7, game::HandInfo, Range, Storage};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Mw4SpotConfig {
    pub board: String,
    /// Known additional dead cards. Folded players' unknown cards belong
    /// in their ranges and must not go here.
    #[serde(default)]
    pub dead: String,
    pub ranges: [String; NP],
    pub tree: Mw4TreeConfig,
}

impl Mw4SpotConfig {
    pub fn new(board: &str, ranges: [&str; NP], tree: Mw4TreeConfig) -> Self {
        Self {
            board: board.into(),
            dead: String::new(),
            ranges: ranges.map(str::to_owned),
            tree,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Hand {
    pub mask: u64,
    pub rank: u32,
    pub index: u16,
    pub cards: [u8; 2],
}

pub(super) type Hands = [Vec<Hand>; NP];

fn rank_hands(board: &[Card], hands: &[Vec<HandInfo>; NP]) -> Hands {
    let mask = bits(board);
    let mut ranks = [0; NUM_COMBOS];
    hands.each_ref().map(|hs| {
        let mut v = Vec::with_capacity(hs.len());
        for (i, h) in hs.iter().enumerate() {
            if h.mask & mask != 0 {
                continue;
            }
            let rank = &mut ranks[combo_index(h.c1, h.c2)];
            if board.len() == 5 && *rank == 0 {
                *rank = evaluate7(&[board[0], board[1], board[2], board[3], board[4], h.c1, h.c2]);
            }
            v.push(Hand {
                mask: h.mask,
                cards: [h.c1, h.c2],
                rank: *rank,
                index: i as u16,
            });
        }
        v.sort_unstable_by_key(|h| (h.rank, h.index));
        v
    })
}

pub(super) struct Symmetry {
    pub suits: [u8; 4],
    pub hands: [Vec<usize>; NP],
}

fn bits(cards: &[Card]) -> u64 {
    cards.iter().fold(0, |m, &c| m | card_mask(c))
}

fn suit_symmetries(board: &[Card], dead: &[Card], hands: &[Vec<HandInfo>; NP]) -> Vec<Symmetry> {
    let index = hands.each_ref().map(|hs| {
        let mut indices = [usize::MAX; NUM_COMBOS];
        for (j, h) in hs.iter().enumerate() {
            indices[combo_index(h.c1, h.c2)] = j;
        }
        indices
    });
    let mut group = vec![];
    for a in 0..4 {
        for b in 0..4 {
            'perm: for c in 0..4 {
                if a == b || a == c || b == c {
                    continue;
                }
                let suits = [a, b, c, 6 - a - b - c];
                let swap = |card| permute_card(card, &suits);
                if [board, dead]
                    .iter()
                    .any(|cs| cs.iter().any(|&x| !cs.contains(&swap(x))))
                {
                    continue;
                }
                let mut tables: [Vec<usize>; NP] = Default::default();
                for p in 0..NP {
                    for h in &hands[p] {
                        let j = index[p][combo_index(swap(h.c1), swap(h.c2))];
                        // An epsilon test need not even produce a group.
                        if j == usize::MAX || hands[p][j].weight != h.weight {
                            continue 'perm;
                        }
                        tables[p].push(j);
                    }
                }
                group.push(Symmetry {
                    suits,
                    hands: tables,
                });
            }
        }
    }
    group
}

pub(super) struct Deal {
    /// Last card dealt, including when both cards come at once.
    pub card: Card,
    pub board: usize,
    /// Position within this chance node's deals, and suit map onto it.
    pub rep: usize,
    pub perm: usize,
}

pub(super) struct Board {
    pub dealt: Vec<Card>,
    pub mask: u64,
    pub ordinal: u32,
    pub next: Vec<Deal>,
    pub hands: Arc<Hands>,
    pub mirrors: Option<Arc<[Vec<usize>; NP]>>,
    /// Representative of the entire ordered path, and map to its hands.
    pub canonical: (usize, usize),
}

pub struct Mw4Spot {
    pub(super) config: Mw4SpotConfig,
    pub(super) board: Vec<Card>,
    pub(super) tree: Tree,
    pub(super) hands: [Vec<HandInfo>; NP],
    pub(super) weights: [Vec<f64>; NP],
    pub(super) payoffs: Payoffs,
    pub(super) boards: Vec<Board>,
    /// Unordered runouts for all-ins and check-down equity from the flop.
    runouts: Vec<Deal>,
    pub(super) group: Vec<Symmetry>,
    /// Fixed unit conversion for regrets, independent of the action path.
    pub(super) inv_mass: [Vec<f64>; NP],
    mass: f64,
}

impl Mw4Spot {
    pub fn new(config: Mw4SpotConfig) -> Result<Self, String> {
        Self::new_with_limit(config, None)
    }

    /// The budget counts public nodes as if chance had been expanded.
    pub fn new_with_limit(config: Mw4SpotConfig, max_nodes: Option<usize>) -> Result<Self, String> {
        let board = parse_cards(&config.board)?;
        let dead = parse_cards(&config.dead)?;
        if !(3..=5).contains(&board.len())
            || bits(&board) & bits(&dead) != 0
            || dead.len() > 52 - 5 - 2 * NP
        {
            return Err(
                "expected 3 to 5 board cards, disjoint dead cards and enough cards to deal".into(),
            );
        }
        let blocked = bits(&board) | bits(&dead);
        let mut hands: [Vec<HandInfo>; NP] = Default::default();
        for (p, hs) in hands.iter_mut().enumerate() {
            for (i, weight) in Range::parse(&config.ranges[p])?
                .weights
                .into_iter()
                .enumerate()
            {
                if weight == 0.0 {
                    continue;
                }
                let (c1, c2) = combo_from_index(i);
                let mask = card_mask(c1) | card_mask(c2);
                if mask & blocked == 0 {
                    hs.push(HandInfo {
                        c1,
                        c2,
                        weight,
                        mask,
                    });
                }
            }
            if hs.is_empty() {
                return Err(format!("seat {p} has no hands after card removal"));
            }
        }
        // Integer-weight pair sums are exact in f64. Even a tiny positive
        // cancellation residue from weighted ranges cannot admit a bad spot.
        if !eval::has_deal(&rank_hands(&[], &hands)) {
            return Err("no mutually compatible four-hand deal".into());
        }
        let weights = hands
            .each_ref()
            .map(|hs| hs.iter().map(|h| f64::from(h.weight)).collect());
        let tree = Tree::build(
            &config.tree,
            (board.len() - 3) as u8,
            hands.each_ref().map(Vec::len),
            52 - blocked.count_ones(),
            max_nodes,
        )?;
        let payoffs = Payoffs::new(&config.tree, &tree)?;
        let group = suit_symmetries(&board, &dead, &hands);
        let (boards, runouts) = build_boards(&board, blocked, &hands, &group);
        let mut spot = Self {
            config,
            board,
            tree,
            hands,
            weights,
            group,
            boards,
            runouts,
            payoffs,
            inv_mass: Default::default(),
            mass: 0.0,
        };
        let mut valid: [Vec<f64>; NP] =
            std::array::from_fn(|p| eval::compatible_mass_unchecked(&spot, 0, p, spot.reach()));
        spot.mass = valid[0]
            .iter()
            .zip(&spot.weights[0])
            .map(|(m, &w)| m * w)
            .sum();
        if !(spot.mass > 0.0 && spot.mass.is_finite()) {
            return Err("invalid four-hand mass".into());
        }
        for (p, row) in valid.iter_mut().enumerate() {
            for m in row.iter_mut() {
                *m = if *m > 0.0 { m.recip() } else { 0.0 };
            }
            if let Some(mirrors) = &spot.boards[0].mirrors {
                for (i, &j) in mirrors[p].iter().enumerate() {
                    row[i] = row[j];
                }
            }
        }
        spot.inv_mass = valid;
        Ok(spot)
    }

    pub fn config(&self) -> &Mw4SpotConfig {
        &self.config
    }
    pub fn tree(&self) -> &Tree {
        &self.tree
    }
    pub fn hands(&self) -> &[Vec<HandInfo>; NP] {
        &self.hands
    }
    pub fn reach(&self) -> eval::Reach<'_> {
        self.weights.each_ref().map(Vec::as_slice)
    }
    pub fn root_mass(&self) -> f64 {
        self.mass
    }
    pub fn symmetry_count(&self) -> usize {
        self.group.len()
    }
    pub fn prize_scale(&self) -> f64 {
        self.payoffs.scale
    }
    pub fn start_equity(&self) -> &[f64] {
        &self.payoffs.equity
    }

    /// What a play without locks takes that is kept beside a solve.
    pub fn play_bytes(&self) -> u64 {
        2 * self.tree.entries + 4 * self.tree.blocks as u64
    }

    /// Regrets and averages. PCFR+ needs one more signed arena.
    pub fn arena_bytes(&self, storage: Storage) -> u64 {
        match storage {
            Storage::F32 => self.tree.entries * 8,
            Storage::Compressed => self.tree.entries * 4 + self.tree.blocks as u64 * 8,
        }
    }

    pub fn board_id(&self, dealt: &[Card]) -> Result<usize, String> {
        dealt.iter().try_fold(0, |id, &c| {
            self.boards[id]
                .next
                .iter()
                .find(|d| d.card == c)
                .map(|d| d.board)
                .ok_or_else(|| "invalid runout".into())
        })
    }

    /// All eight private cards stay unavailable after folds. Only when
    /// nobody can act between deals can we draw an unordered pair.
    pub(super) fn deals(&self, board: usize, to_river: bool) -> (&[Deal], f64) {
        let b = &self.boards[board];
        let n = b.next.len() - 2 * NP;
        if to_river && board == 0 && !self.runouts.is_empty() {
            (&self.runouts, (n * (n - 1) / 2) as f64)
        } else {
            (&b.next, n as f64)
        }
    }
}

fn build_boards(
    board: &[Card],
    blocked: u64,
    hands: &[Vec<HandInfo>; NP],
    group: &[Symmetry],
) -> (Vec<Board>, Vec<Deal>) {
    let mut paths = vec![vec![]];
    let mut start = 0;
    for _ in board.len()..5 {
        let end = paths.len();
        for i in start..end {
            for c in 0..52 {
                if (blocked | bits(&paths[i])) & card_mask(c) == 0 {
                    let mut path = paths[i].clone();
                    path.push(c);
                    paths.push(path);
                }
            }
        }
        start = end;
    }
    let ids: HashMap<_, _> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| (p.clone(), i))
        .collect();
    let ranks: HashMap<_, _> = paths
        .par_iter()
        .filter(|p| p.len() < 2 || p[0] < p[1])
        .map(|p| {
            (
                bits(p),
                Arc::new(rank_hands(&[board, p.as_slice()].concat(), hands)),
            )
        })
        .collect();
    let mut mirrors = HashMap::new();
    let mut first = [None; 3];
    let boards: Vec<_> = paths
        .into_iter()
        .enumerate()
        .map(|(id, dealt)| {
            let mask = bits(&dealt);
            let ordinal = (id - *first[dealt.len()].get_or_insert(id)) as u32;
            let mut fixed = vec![];
            let mut canonical = (id, 0);
            for (k, g) in group.iter().enumerate() {
                let path: Vec<_> = dealt.iter().map(|&c| permute_card(c, &g.suits)).collect();
                if path == dealt {
                    fixed.push(k);
                }
                canonical = canonical.min((ids[&path], k));
            }
            let mut next = vec![];
            if board.len() + dealt.len() < 5 {
                let mut slot = [0; 52];
                for card in 0..52 {
                    if (blocked | mask) & card_mask(card) != 0 {
                        continue;
                    }
                    slot[card as usize] = next.len();
                    let (rep, perm) = fixed
                        .iter()
                        .map(|&k| (permute_card(card, &group[k].suits), k))
                        .min()
                        .unwrap();
                    let mut path = dealt.clone();
                    path.push(card);
                    next.push(Deal {
                        card,
                        board: ids[&path],
                        rep: slot[rep as usize],
                        perm,
                    });
                }
            }
            let mirror = (fixed.len() > 1).then(|| {
                mirrors
                    .entry(fixed.clone())
                    .or_insert_with(|| {
                        Arc::new(std::array::from_fn(|p| {
                            (0..hands[p].len())
                                .map(|i| fixed.iter().map(|&k| group[k].hands[p][i]).min().unwrap())
                                .collect()
                        }))
                    })
                    .clone()
            });
            Board {
                dealt,
                mask,
                ordinal,
                next,
                hands: ranks[&mask].clone(),
                mirrors: mirror,
                canonical,
            }
        })
        .collect();

    // Both card orders have identical showdown ranks. The smaller of
    // their representatives is also sorted, so its slot is already known.
    let mut runouts = vec![];
    let mut slots = vec![0; boards.len()];
    for (board, b) in boards.iter().enumerate() {
        let [turn, river] = b.dealt[..] else { continue };
        if turn < river {
            let rev = &boards[ids[&[river, turn][..]]];
            let (src, perm) = b.canonical.min(rev.canonical);
            slots[board] = runouts.len();
            runouts.push(Deal {
                card: river,
                board,
                rep: slots[src],
                perm,
            });
        }
    }
    (boards, runouts)
}
