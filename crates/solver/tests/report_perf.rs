//! The numbers of a report, and how long a solved board takes to read out for
//! one (`Solver::report_lines`, `MwSolver::report_lines`).
//!
//! `plain` reads a board out the way the first version did: node by node and
//! hand by hand, with the solver's own functions. The reports must be the same
//! to the last digit: what is kept of a solve does not depend on how fast it
//! was read.
//!
//! The timings are ignored. They compare two programs on the same solved spots,
//! each run a process of its own. Solve the spots once, then time a program
//! built from each version:
//!
//! ```text
//! REPORT_PERF_DIR=dir cargo test --release -p solver --test report_perf -- --ignored --nocapture make_spots
//! REPORT_PERF_DIR=dir REPORT_PERF_SPOT=flop-srp cargo test --release -p solver --test report_perf -- --ignored --nocapture time_a_report
//! ```
//!
//! A timing prints a hash of the lines as the report stores them: the same
//! hash is the same report. A spot's name with `-u16` reads the same strategies
//! from 16-bit storage. `REPORT_PERF_RUNS=n` times it n times.

use std::{
    collections::BTreeMap,
    io::{Read, Write},
    ops::Range,
    path::PathBuf,
    sync::Arc,
    time::Instant,
};

use rayon::prelude::*;
use serde_json::{json, Value};
use solver::{
    cards::{parse_cards, rank, suit, Card},
    game::{Dealt, HandInfo},
    icm::postflop::IcmPricer,
    multiway::{
        self,
        eval::{compatible_mass, showdown_equity, terminal_cfv},
        tree::MwNode,
        MwSolver, MwSpot, MwSpotConfig, NP,
    },
    query::ActionView,
    report::{
        classify, turn_kinds, CatBreakdown, CatStat, LineSummary, PlayerStat, TurnStat, DRAW, EQA,
        MADE,
    },
    store::{quantize_u16, Store},
    tree::{parse_sizes, Action, Node, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, SENTINEL},
    PathStep, Solver, Spot, SpotConfig, Storage,
};

type Lines = BTreeMap<String, LineSummary>;

// ---------------------------------------------------------------------------
// Hand classes
// ---------------------------------------------------------------------------

fn has_straight(rank_mask: u32) -> bool {
    let m = (rank_mask << 1) | ((rank_mask >> 12) & 1); // ace low
    let mut run = 0;
    for i in 0..14 {
        if m & (1 << i) != 0 {
            run += 1;
            if run >= 5 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

/// `report::classify` as it was first written.
fn classify_first(board: &[Card], c1: Card, c2: Card) -> (u8, u8) {
    let hr = [rank(c1) as usize, rank(c2) as usize];
    let hs = [suit(c1), suit(c2)];
    let pocket = hr[0] == hr[1];
    let mut all: Vec<Card> = board.to_vec();
    all.push(c1);
    all.push(c2);

    let mut cnt_all = [0u8; 13];
    let mut cnt_board = [0u8; 13];
    let (mut mask_all, mut mask_board) = (0u32, 0u32);
    for &c in board {
        cnt_board[rank(c) as usize] += 1;
        mask_board |= 1 << rank(c);
    }
    for &c in &all {
        cnt_all[rank(c) as usize] += 1;
        mask_all |= 1 << rank(c);
    }
    let mut suit_all = [0u8; 4];
    for &c in &all {
        suit_all[suit(c) as usize] += 1;
    }
    let board_top = board.iter().map(|&c| rank(c) as usize).max().unwrap_or(0);
    // distinct board ranks, descending
    let mut board_ranks: Vec<usize> = board.iter().map(|&c| rank(c) as usize).collect();
    board_ranks.sort_unstable_by(|a, b| b.cmp(a));
    board_ranks.dedup();

    let mut made: Option<&str> = None;
    let mut flush_suit: i32 = -1;
    for (s, &n) in suit_all.iter().enumerate() {
        if n >= 5 {
            flush_suit = s as i32;
        }
    }
    if flush_suit >= 0 {
        let mut sf_mask = 0u32;
        for &c in &all {
            if suit(c) as i32 == flush_suit {
                sf_mask |= 1 << rank(c);
            }
        }
        if has_straight(sf_mask) {
            made = Some("sf");
        }
    }
    let quad = cnt_all.iter().position(|&n| n == 4);
    let mut trip_ranks: Vec<usize> = Vec::new();
    let mut pair_ranks: Vec<usize> = Vec::new();
    for r in (0..13).rev() {
        if cnt_all[r] == 3 {
            trip_ranks.push(r);
        }
        if cnt_all[r] == 2 {
            pair_ranks.push(r);
        }
    }
    if made.is_none() && quad.is_some() {
        made = Some("quads");
    }
    if made.is_none() && !trip_ranks.is_empty() && (trip_ranks.len() > 1 || !pair_ranks.is_empty())
    {
        made = Some("boat");
    }
    if made.is_none() && flush_suit >= 0 {
        made = Some("flush");
    }
    if made.is_none() && has_straight(mask_all) {
        made = Some("straight");
    }
    if made.is_none() && !trip_ranks.is_empty() {
        let r = trip_ranks[0];
        if cnt_board[r] < 3 {
            made = Some(if pocket && hr[0] == r { "set" } else { "trips" });
        }
    }
    if made.is_none() {
        let hole_pairs: Vec<usize> = pair_ranks
            .iter()
            .copied()
            .filter(|&r| (hr[0] == r || hr[1] == r) && cnt_board[r] < 2)
            .collect();
        if hole_pairs.len() >= 2 {
            made = Some("two_pair");
        } else if hole_pairs.len() == 1 || (pocket && cnt_board[hr[0]] == 0) {
            if pocket {
                made = Some(if hr[0] > board_top {
                    "overpair"
                } else {
                    "underpair"
                });
            } else {
                let r = hole_pairs[0];
                let pos = board_ranks.iter().position(|&x| x == r);
                made = Some(match pos {
                    Some(0) => "top_pair",
                    Some(1) => "second_pair",
                    Some(2) => "third_pair",
                    _ => "weak_pair",
                });
            }
        }
    }
    let made = made.unwrap_or_else(|| {
        let hi = hr[0].max(hr[1]);
        if hi == 12 {
            "ace_high"
        } else if hi == 11 {
            "king_high"
        } else {
            "no_made"
        }
    });

    let mut draw = "no_draw";
    if board.len() < 5 {
        let strong = matches!(made, "sf" | "quads" | "boat" | "flush" | "straight");
        let mut fd_suit: i32 = -1;
        for s in 0..4u8 {
            let hole_of = (hs[0] == s) as u8 + (hs[1] == s) as u8;
            if suit_all[s as usize] == 4 && hole_of >= 1 {
                fd_suit = s as i32;
            }
        }
        let mut outs = 0;
        if !strong && made != "straight" {
            for r in 0..13 {
                let with_r = mask_all | (1 << r);
                let board_with_r = mask_board | (1 << r);
                if has_straight(with_r) && !has_straight(board_with_r) {
                    outs += 1;
                }
            }
        }
        let nut_fd = if fd_suit < 0 {
            false
        } else {
            let fs = fd_suit as u8;
            let mut res = false;
            for r in (0..13).rev() {
                let on_board = board
                    .iter()
                    .any(|&c| suit(c) == fs && rank(c) as usize == r);
                if on_board {
                    continue;
                }
                res = (hs[0] == fs && hr[0] == r) || (hs[1] == fs && hr[1] == r);
                break;
            }
            res
        };
        if strong {
            draw = "no_draw";
        } else if fd_suit >= 0 && outs >= 1 {
            draw = "combo";
        } else if nut_fd {
            draw = "nut_fd";
        } else if fd_suit >= 0 {
            draw = "fd";
        } else if outs >= 2 {
            draw = "oesd";
        } else if outs == 1 {
            draw = "gutshot";
        } else if board.len() == 3 {
            for s in 0..4u8 {
                let hole_of = (hs[0] == s) as u8 + (hs[1] == s) as u8;
                if suit_all[s as usize] == 3 && hole_of == 2 {
                    draw = "bdfd2";
                    break;
                }
                if suit_all[s as usize] == 3 && hole_of == 1 {
                    draw = "bdfd1";
                }
            }
        }
    }
    let mi = MADE.iter().position(|&m| m == made).unwrap() as u8;
    let di = DRAW.iter().position(|&d| d == draw).unwrap() as u8;
    (mi, di)
}

/// Both ways of holding every two cards on a board. How many.
fn same_classes(board: &[Card]) -> u64 {
    let hands = (0..52).flat_map(|a| (0..52).map(move |b| (a, b)));
    let mut n = 0;
    for (a, b) in hands.filter(|(a, b)| a != b) {
        let want = classify_first(board, a, b);
        assert_eq!(classify(board, a, b), want, "{board:?} {a} {b}");
        n += 1;
    }
    n
}

/// Flops of every texture, each with all its turns and a few rivers.
#[test]
fn a_report_names_hands_as_it_first_did() {
    let flops = [
        "Ks7h2d", "Td9d4s", "Ah8h3h", "QsQh5c", "8s8h8c", "9h8c7d", "AsKdQh", "5c4c3c", "Ad2s3h",
        "JsTs9s", "7d7c6d", "KcKdAc", "6h4s2s",
    ];
    flops.par_iter().for_each(|flop| {
        let mut board = parse_cards(flop).unwrap();
        same_classes(&board);
        for turn in (0..52).filter(|c| !board.contains(c)).collect::<Vec<_>>() {
            board.push(turn);
            same_classes(&board);
            let river = (turn as usize % 9..52).step_by(9).map(|c| c as Card);
            for river in river.filter(|c| !board.contains(c)).collect::<Vec<_>>() {
                same_classes(&[&board[..], &[river]].concat());
            }
            board.pop();
        }
    });
}

#[test]
#[ignore = "every board there is: minutes"]
fn every_board_names_its_hands_as_it_first_did() {
    let below = |board: &[Card]| (0..*board.last().unwrap()).collect::<Vec<Card>>();
    let hands: u64 = (0..52u8)
        .flat_map(|a| (0..a).map(move |b| [a, b]))
        .par_bridge()
        .map(|two| {
            let mut n = 0;
            for c in below(&two) {
                let flop = [two[0], two[1], c];
                n += same_classes(&flop);
                for d in below(&flop) {
                    let turn = [flop[0], flop[1], flop[2], d];
                    n += same_classes(&turn);
                    for e in below(&turn) {
                        n += same_classes(&[turn[0], turn[1], turn[2], d, e]);
                    }
                }
            }
            n
        })
        .sum();
    println!("{hands} hands on boards, all the same");
}

// ---------------------------------------------------------------------------
// The plain report
// ---------------------------------------------------------------------------

type Reach<const N: usize> = [Vec<f32>; N];

/// A place in the tree.
struct Place<const N: usize> {
    kind: u8,
    player: usize,
    street: u8,
    put: [f64; N],
    live: [bool; N],
    /// What comes after each action, or after each of the 52 cards.
    next: Vec<u32>,
}

fn next(kind: u8, actions: u8, children: &[u32]) -> Vec<u32> {
    match kind {
        KIND_ACTION => children[..actions as usize].to_vec(),
        KIND_CHANCE => children[..52].to_vec(),
        _ => Vec::new(),
    }
}

/// What the plain report asks of a solved board of `N` players.
trait Board<const N: usize> {
    fn board(&self) -> &[Card];
    fn hands(&self) -> &[Vec<HandInfo>; N];
    fn weights(&self) -> &Reach<N>;
    fn chip_ev(&self) -> bool;
    fn place(&self, at: u32) -> Place<N>;
    fn actions(&self, path: &[PathStep]) -> Vec<ActionView>;
    fn plays(&self, at: u32) -> Vec<f32>;
    /// Player `p`'s counterfactual values where the hand is over.
    fn over(&self, at: u32, dealt: &[Card], p: usize, reach: &Reach<N>) -> Vec<f32>;
    /// The mass of the other players' hands each of `p`'s can meet.
    fn mass(&self, p: usize, reach: &Reach<N>) -> Vec<f64>;
    fn equity(&self, at: u32, dealt: &[Card], p: usize, reach: &Reach<N>) -> Vec<f32>;
    /// Player `p`'s `values` as Browse shows them, counted from giving up the
    /// pot. `each`: those after each action, for the player to act.
    fn ev(
        &self,
        at: u32,
        p: usize,
        reach: &Reach<N>,
        values: &[f32],
        each: &[Vec<f32>],
    ) -> Vec<f64>;
}

fn dealt(cards: &[Card]) -> Dealt {
    cards.iter().fold(Dealt::default(), |d, &c| d.push(c))
}

impl Board<2> for Solver {
    fn board(&self) -> &[Card] {
        &self.spot.board
    }
    fn hands(&self) -> &[Vec<HandInfo>; 2] {
        &self.spot.hands
    }
    fn weights(&self) -> &Reach<2> {
        &self.spot.weights
    }
    fn chip_ev(&self) -> bool {
        self.spot.tree.config.chip_ev()
    }
    fn place(&self, at: u32) -> Place<2> {
        let tree = &self.spot.tree;
        let node = &tree.nodes[at as usize];
        let children = &tree.children[node.children_start as usize..];
        Place {
            kind: node.kind,
            player: node.player as usize,
            street: node.street,
            put: node.put,
            live: [true; 2],
            next: next(node.kind, node.num_children, children),
        }
    }
    fn actions(&self, path: &[PathStep]) -> Vec<ActionView> {
        self.node_view(path).unwrap().actions
    }
    fn plays(&self, at: u32) -> Vec<f32> {
        self.average_strategy(at, &self.spot.tree.nodes[at as usize])
    }
    fn over(&self, at: u32, cards: &[Card], p: usize, reach: &Reach<2>) -> Vec<f32> {
        let (spot, node) = (&self.spot, &self.spot.tree.nodes[at as usize]);
        let mut out = vec![0f32; spot.hands[p].len()];
        if node.kind == KIND_TERM_FOLD {
            spot.fold_values(at, node, p, &reach[1 - p], &mut out);
        } else {
            spot.showdown_values(at, node, &dealt(cards), p, &reach[1 - p], &mut out);
        }
        out
    }
    fn mass(&self, p: usize, reach: &Reach<2>) -> Vec<f64> {
        let (mut all, mut with) = (0f64, [0f64; 52]);
        for (h, &r) in self.spot.hands[1 - p].iter().zip(&reach[1 - p]) {
            all += r as f64;
            with[h.c1 as usize] += r as f64;
            with[h.c2 as usize] += r as f64;
        }
        let same = |j: u32| match j {
            SENTINEL => 0.0,
            j => reach[1 - p][j as usize] as f64,
        };
        let hands = self.spot.hands[p].iter().zip(&self.spot.same_combo[p]);
        hands
            .map(|(h, &j)| all - with[h.c1 as usize] - with[h.c2 as usize] + same(j))
            .collect()
    }
    fn equity(&self, _: u32, cards: &[Card], p: usize, reach: &Reach<2>) -> Vec<f32> {
        Solver::equity(self, p, &reach[1 - p], dealt(cards))
    }
    fn ev(&self, at: u32, p: usize, reach: &Reach<2>, values: &[f32], _: &[Vec<f32>]) -> Vec<f64> {
        let (spot, node) = (&self.spot, &self.spot.tree.nodes[at as usize]);
        let mass = self.mass(p, reach);
        if spot.icm.is_none() && spot.prize.is_none() {
            let ev = |(&v, m): (&f32, &f64)| v as f64 / m + node.put[p];
            return values.iter().zip(&mass).map(ev).collect();
        }
        // with prizes, less what folding here would give each hand
        let fold = Node {
            kind: KIND_TERM_FOLD,
            player: p as u8,
            t_lose: -node.put[p],
            ..node.clone()
        };
        let mut lost = vec![0f32; values.len()];
        spot.fold_values(at, &fold, p, &reach[1 - p], &mut lost);
        let ev = |i: usize| (values[i] as f64 - lost[i] as f64) / mass[i];
        (0..values.len()).map(ev).collect()
    }
}

/// What player `p` of three ends with if another one still in takes the pot
/// as it is: half the time each where both are (`MwIcm::given_up`).
fn given_up(spot: &MwSpot, node: &MwNode, p: usize) -> f64 {
    let (config, put) = (&spot.tree.config, node.put.map(f64::from));
    let lost_to = |w: usize| {
        if let Some(gains) = &config.side_gains {
            return gains[w][p] - put[p];
        }
        let start: [f64; NP] =
            std::array::from_fn(|i| config.stacks[i] + config.starting_pot / NP as f64);
        let mut after: [f64; NP] = std::array::from_fn(|i| start[i] - put[i]);
        after[w] += put.iter().sum::<f64>();
        let icm = config.icm.as_ref().expect("prizes");
        let pricer = IcmPricer::new(icm, start.to_vec()).with_f32_puts(true);
        pricer.value(&after, |_| 1 << w)[p]
    };
    let left = (0..NP).filter(|&o| o != p && node.live & (1 << o) != 0);
    let lost: Vec<f64> = left.map(lost_to).collect();
    lost.iter().sum::<f64>() / lost.len() as f64
}

fn each_reach(reach: &Reach<NP>) -> [&[f32]; NP] {
    reach.each_ref().map(|r| &r[..])
}

impl Board<NP> for MwSolver {
    fn board(&self) -> &[Card] {
        &self.spot.board
    }
    fn hands(&self) -> &[Vec<HandInfo>; NP] {
        &self.spot.hands
    }
    fn weights(&self) -> &Reach<NP> {
        &self.spot.weights
    }
    fn chip_ev(&self) -> bool {
        self.spot.tree.config.chip_ev()
    }
    fn place(&self, at: u32) -> Place<NP> {
        let tree = &self.spot.tree;
        let node = &tree.nodes[at as usize];
        let children = &tree.children[node.children_start as usize..];
        Place {
            kind: node.kind,
            player: node.player as usize,
            street: node.street,
            put: node.put.map(f64::from),
            live: std::array::from_fn(|p| node.live & (1 << p) != 0),
            next: next(node.kind, node.num_children, children),
        }
    }
    fn actions(&self, path: &[PathStep]) -> Vec<ActionView> {
        multiway::query::strategy_view(self, path).unwrap().actions
    }
    fn plays(&self, at: u32) -> Vec<f32> {
        self.average_strategy(at)
    }
    fn over(&self, at: u32, cards: &[Card], p: usize, reach: &Reach<NP>) -> Vec<f32> {
        let (spot, node) = (&self.spot, &self.spot.tree.nodes[at as usize]);
        let mut out = vec![0f32; spot.hands[p].len()];
        terminal_cfv::<f64>(spot, node, cards, p, each_reach(reach), &mut out, None);
        out
    }
    fn mass(&self, p: usize, reach: &Reach<NP>) -> Vec<f64> {
        let mut out = vec![0f32; self.spot.hands[p].len()];
        compatible_mass(&self.spot, p, each_reach(reach), &mut out);
        out.into_iter().map(f64::from).collect()
    }
    fn equity(&self, at: u32, cards: &[Card], p: usize, reach: &Reach<NP>) -> Vec<f32> {
        let mass: Vec<f32> = self.mass(p, reach).iter().map(|&m| m as f32).collect();
        let live = self.spot.tree.nodes[at as usize].live;
        showdown_equity(&self.spot, live, cards, p, each_reach(reach), &mass)
    }
    fn ev(
        &self,
        at: u32,
        p: usize,
        reach: &Reach<NP>,
        values: &[f32],
        each: &[Vec<f32>],
    ) -> Vec<f64> {
        let (spot, node) = (&self.spot, &self.spot.tree.nodes[at as usize]);
        let icm = spot.tree.config.icm.as_ref();
        // with prizes or a side game, less what a fold gives; where there is
        // none, less what giving up the pot would
        let mut folds = spot.tree.node_actions(node).iter().zip(each);
        let fold = folds.find(|(a, _)| matches!(a, Action::Fold));
        let fold = fold
            .filter(|_| spot.icm.is_some())
            .map(|(_, values)| values);
        let priced = spot.icm.is_some() && !icm.is_some_and(|icm| icm.winner_take_all());
        let lost = match fold {
            None if priced => given_up(spot, node, p),
            _ => -(node.put[p] as f64),
        };
        let mass = self.mass(p, reach);
        let ev = |i: usize| match fold {
            _ if mass[i] <= 0.0 => 0.0,
            Some(fold) => (values[i] as f64 - fold[i] as f64) / mass[i],
            None => values[i] as f64 / mass[i] - lost,
        };
        (0..values.len()).map(|i| ev(i) as f32 as f64).collect()
    }
}

/// Sums over hands: the pair mass, and times it the EV, the equity and the
/// frequency of each action.
type Row = Vec<f64>;

/// One line of a plain report.
struct Line<const N: usize> {
    at: u32,
    path: Vec<PathStep>,
    /// Whether it has equities and kinds of hands.
    full: bool,
    /// By player: a row for all hands, then one for each kind of `MADE`, `DRAW`
    /// and `EQA`.
    rows: [Vec<Row>; N],
    /// By `TURN_KINDS`: how many cards, and each player's row for all hands.
    turns: Vec<(u32, [Row; N])>,
}

fn add(sums: &mut [f64], row: &[f64]) {
    assert_eq!(sums.len(), row.len());
    sums.iter_mut().zip(row).for_each(|(sum, x)| *sum += x);
}

/// Every player's counterfactual values at a point, with the lines from there
/// on. Where somebody of three never gets, nothing counts and one card stands
/// for all of them.
fn walk<const N: usize>(
    b: &dyn Board<N>,
    at: u32,
    path: &[PathStep],
    dealt: &[Card],
    depth: usize,
    reach: &Reach<N>,
    lines: &mut BTreeMap<String, Line<N>>,
) -> Reach<N> {
    let place = b.place(at);
    let dead = N == NP && reach.iter().any(|r| r.iter().all(|&x| x <= 0.0));
    let mut values: Reach<N> = b.hands().each_ref().map(|hands| vec![0f32; hands.len()]);
    let (mut plays, mut each) = (Vec::new(), Vec::new());
    let (q, nh) = (place.player, values[place.player].len());
    let then = |step: PathStep| [path, &[step]].concat();
    match place.kind {
        KIND_ACTION => {
            plays = b.plays(at);
            for (index, (play, &next)) in plays.chunks(nh).zip(&place.next).enumerate() {
                let mut reach = reach.clone();
                reach[q].iter_mut().zip(play).for_each(|(r, s)| *r *= s);
                let path = then(PathStep::Action { index });
                let got = walk(b, next, &path, dealt, depth + 1, &reach, lines);
                for p in 0..N {
                    for (i, x) in values[p].iter_mut().enumerate() {
                        *x += if p == q {
                            play[i] * got[p][i]
                        } else {
                            got[p][i]
                        };
                    }
                }
                each.push(got[q].clone());
            }
        }
        KIND_CHANCE => {
            let cards = (0..52u8).filter(|&c| place.next[c as usize] != SENTINEL);
            let cards = cards.filter(|c| !dealt.contains(c));
            for c in cards.take(if dead { 1 } else { 52 }) {
                let holds = |p: usize, i: usize| b.hands()[p][i].mask & (1 << c) != 0;
                let gone = |of: &Reach<N>| -> Reach<N> {
                    std::array::from_fn(|p| {
                        let of = of[p].iter().enumerate();
                        of.map(|(i, &x)| if holds(p, i) { 0.0 } else { x })
                            .collect()
                    })
                };
                let path = then(PathStep::Card {
                    card: solver::cards::card_to_string(c),
                });
                let cards = [dealt, &[c]].concat();
                let mut below = BTreeMap::new();
                let next = place.next[c as usize];
                let got = gone(&walk(b, next, &path, &cards, 0, &gone(reach), &mut below));
                for (values, got) in values.iter_mut().zip(&got) {
                    values.iter_mut().zip(got).for_each(|(x, y)| *x += y);
                }
                for (key, line) in below {
                    match lines.get_mut(&key) {
                        Some(sums) => sums.pool(&line),
                        None => drop(lines.insert(key, line)),
                    }
                }
            }
            // the cards left once every player holds two
            let inv = 1.0 / (52 - 2 - place.street as usize - 2 * N) as f32;
            values.iter_mut().flatten().for_each(|x| *x *= inv);
        }
        _ if dead => {}
        _ => values = std::array::from_fn(|p| b.over(at, dealt, p, reach)),
    }

    // a card comes after the street before it
    let street = (place.street as usize - (place.kind == KIND_CHANCE) as usize).min(2);
    if depth > [255, 255, 1][street] {
        return values;
    }
    let full = place.kind == KIND_ACTION && depth <= [255, 1, 0][street];
    let mut rows: [Vec<Row>; N] = std::array::from_fn(|p| {
        let actions = if place.kind == KIND_ACTION && p == q {
            place.next.len()
        } else {
            0
        };
        let kinds = if full {
            MADE.len() + DRAW.len() + EQA.len()
        } else {
            0
        };
        vec![vec![0.0; 3 + actions]; 1 + kinds]
    });
    let decides = matches!(place.kind, KIND_ACTION | KIND_CHANCE) && !dead;
    for p in (0..N).filter(|&p| decides && place.live[p]) {
        let each = if p == q { &each[..] } else { &[] };
        let (mass, ev) = (b.mass(p, reach), b.ev(at, p, reach, &values[p], each));
        let eq = full.then(|| b.equity(at, dealt, p, reach));
        let board = [b.board(), dealt].concat();
        for (i, h) in b.hands()[p].iter().enumerate() {
            if mass[i] <= 1e-9 || reach[p][i] <= 0.0 {
                continue;
            }
            let w = reach[p][i] as f64 * mass[i];
            let eq = eq.as_ref().map(|eq| eq[i]).filter(|e| !e.is_nan());
            let mut row = vec![w, w * ev[i], eq.map_or(0.0, |e| w * e as f64)];
            if p == q {
                let plays = plays.iter().skip(i).step_by(nh);
                row.extend(plays.map(|&s| w * s as f64));
            }
            add(&mut rows[p][0], &row);
            if full {
                let (made, draw) = classify_first(&board, h.c1, h.c2);
                let draw = MADE.len() + draw as usize;
                let least = [0.9, 0.8, 0.7, 0.6, 0.5, 0.25];
                let bucket = |e: f32| least.iter().position(|&t| e >= t).unwrap_or(least.len());
                let bucket = eq.map(|e| MADE.len() + DRAW.len() + bucket(e));
                for kind in [Some(made as usize), Some(draw), bucket]
                    .into_iter()
                    .flatten()
                {
                    add(&mut rows[p][1 + kind], &row);
                }
            }
        }
    }
    let mut turns = Vec::new();
    if let ([card], 3, 1, true) = (dealt, b.board().len(), street, full) {
        let all = rows.each_ref().map(|rows| rows[0].clone());
        let none = all.each_ref().map(|row| vec![0.0; row.len()]);
        let kind = |is: bool| {
            if is {
                (1, all.clone())
            } else {
                (0, none.clone())
            }
        };
        turns = turn_kinds(b.board(), *card).map(kind).to_vec();
    }
    let step = |step: &PathStep| match step {
        PathStep::Action { index } => format!("a{index}"),
        PathStep::Card { .. } => "c".to_string(),
    };
    let key: Vec<String> = path.iter().map(step).collect();
    let line = Line {
        at,
        path: path.to_vec(),
        full,
        rows,
        turns,
    };
    lines.insert(key.join(","), line);
    values
}

impl<const N: usize> Line<N> {
    /// Adds the same line on another card.
    fn pool(&mut self, other: &Line<N>) {
        let rows = self.rows.iter_mut().flatten();
        rows.zip(other.rows.iter().flatten())
            .for_each(|(x, y)| add(x, y));
        for ((cards, rows), (more, other)) in self.turns.iter_mut().zip(&other.turns) {
            *cards += more;
            rows.iter_mut().zip(other).for_each(|(x, y)| add(x, y));
        }
    }

    fn summary(&self, b: &dyn Board<N>) -> LineSummary {
        let r4 = |x: f64| ((x * 1e4).round() / 1e4) as f32;
        let mean = |row: &Row, k: usize| if row[0] > 1e-12 { row[k] / row[0] } else { 0.0 };
        let freqs = |row: &Row| -> Vec<f32> { (3..row.len()).map(|k| r4(mean(row, k))).collect() };
        let place = b.place(self.at);
        let pot = place.put.iter().sum::<f64>();
        let decides = place.kind == KIND_ACTION;
        let player = |p: usize| {
            let (row, live) = (&self.rows[p][0], place.live[p]);
            let ev = mean(row, 1);
            let eq = (self.full && live && row[0] > 1e-12).then(|| mean(row, 2));
            let least = if N == 2 { 0.02 } else { 1e-9 };
            let eqr = eq.filter(|&eq| b.chip_ev() && eq > least);
            let kinds = |from: usize, n: usize| -> Vec<CatStat> {
                let rows = self.rows[p][1 + from..][..n].iter();
                let kind = |row: &Row| CatStat {
                    w: r4(row[0]),
                    ev: r4(mean(row, 1)),
                    eq: r4(mean(row, 2)),
                    freqs: freqs(row),
                };
                rows.map(kind).collect()
            };
            PlayerStat {
                w: r4(row[0]),
                ev: r4(ev),
                eq: eq.map(r4),
                eqr: eqr.map(|eq| r4(ev / (pot * eq))),
                cats: (self.full && live).then(|| CatBreakdown {
                    made: kinds(0, MADE.len()),
                    draw: kinds(MADE.len(), DRAW.len()),
                    eqa: kinds(MADE.len() + DRAW.len(), EQA.len()),
                }),
                out: !live,
            }
        };
        let actions = if decides {
            b.actions(&self.path)
        } else {
            Vec::new()
        };
        let over = !matches!(place.kind, KIND_ACTION | KIND_CHANCE);
        let kinds = ["action", "chance", "terminal_fold", "terminal_showdown"];
        LineSummary {
            kind: kinds[place.kind as usize].into(),
            street: place.street,
            pot,
            actor: decides.then_some(place.player as u8),
            actions: actions.iter().map(|a| a.label.clone()).collect(),
            kinds: actions.iter().map(|a| a.kind.clone()).collect(),
            freqs: if decides {
                freqs(&self.rows[place.player][0])
            } else {
                Vec::new()
            },
            players: (0..if over { 0 } else { N }).map(player).collect(),
            why: None,
            turns: self
                .turns
                .iter()
                .map(|(cards, rows)| {
                    let of = |k: usize| rows.iter().map(|row| r4(mean(row, k))).collect();
                    TurnStat {
                        cards: *cards,
                        w: rows.iter().map(|row| r4(row[0])).collect(),
                        ev: of(1),
                        eq: of(2),
                        freqs: if *cards > 0 {
                            freqs(&rows[place.player])
                        } else {
                            Vec::new()
                        },
                    }
                })
                .collect(),
        }
    }
}

/// The report of a board, read out plainly.
fn plain<const N: usize>(b: &dyn Board<N>) -> Lines {
    let mut lines = BTreeMap::new();
    walk(b, 0, &[], &[], 0, b.weights(), &mut lines);
    let summary = |(key, line): (String, Line<N>)| (key, line.summary(b));
    lines.into_iter().map(summary).collect()
}

/// Every line, written out as the report stores it.
fn same(game: &str, got: &Lines, want: &Lines) {
    let keys = |lines: &Lines| lines.keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(got), keys(want), "{game}");
    for (key, want) in want {
        let text = |line: &LineSummary| serde_json::to_string(line).unwrap();
        let got_text = text(&got[key]);
        assert!(
            !got_text.contains("null"),
            "{game}, line {key:?}: unexpected null/NaN in LineSummary"
        );
        assert_eq!(got_text, text(want), "{game}, line {key:?}");
    }
}

// ---------------------------------------------------------------------------
// Small games
// ---------------------------------------------------------------------------

/// A street's sizes, bets and raises, as they are typed.
fn street(bets: &str, raises: &str) -> Value {
    let sizes = |s: &str| parse_sizes(s).unwrap();
    json!({"bet": sizes(bets), "raise": sizes(raises), "donk": []})
}

fn with(mut base: Value, more: Value) -> Value {
    let more = more.as_object().unwrap().clone();
    base.as_object_mut().unwrap().extend(more);
    base
}

/// How a small game is played: solved for some rounds, made up, or made up
/// with every other decision locked.
#[derive(Clone, Copy)]
enum Play {
    Solved(u32),
    MadeUp,
    Locked,
}

/// Where the decisions of player `p` are kept.
fn decisions_of_two(spot: &Spot, p: usize) -> Vec<Range<usize>> {
    let nodes = spot.tree.nodes.iter();
    let nodes = nodes.filter(|n| n.has_data() && n.player as usize == p);
    let rows = |n: &Node| n.num_children as usize * spot.hands[p].len();
    let at = |n: &Node| n.data_offset as usize..n.data_offset as usize + rows(n);
    nodes.map(at).collect()
}

fn decisions_of_three(spot: &MwSpot, p: usize) -> Vec<Range<usize>> {
    let nodes = spot.tree.nodes.iter();
    let nodes = nodes.filter(|n| n.kind == KIND_ACTION && n.player as usize == p);
    let rows = |n: &MwNode| n.num_children as usize * spot.hands[p].len();
    let at = |n: &MwNode| n.data_offset as usize..n.data_offset as usize + rows(n);
    nodes.map(at).collect()
}

/// Strategies nobody solved for. Hands never take one action or another. At
/// every fourth decision no hand takes some action: the lines after it are
/// dead, on a card or on all. At every fourth one is taken next to never, so
/// that hardly anything meets a hand after it. Of some hands next to nothing is
/// kept, or less than nothing for an action.
fn make_up(kept: &mut Store, hands: usize, decisions: Vec<Range<usize>>) {
    let mut seed = 7u64;
    let mut roll = move |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    for at in decisions {
        let actions = at.len() / hands;
        let (never, hardly) = (roll(4 * actions), roll(4 * actions));
        let hardly_ever = 0.1f32.powi(roll(9) as i32);
        let of_hand: Vec<f32> = (0..hands)
            .map(|_| if roll(9) == 0 { 1e-18 } else { 0.01 })
            .collect();
        for (i, k) in at.enumerate() {
            let action = i / hands;
            let often = match action {
                _ if action == never => 0,
                _ if action == hardly => 1 + roll(3) as u16,
                _ if never < actions => 1 + roll(65535) as u16,
                _ if roll(3) == 0 => 0,
                _ => roll(65536) as u16,
            };
            let few = if action == hardly { hardly_ever } else { 1.0 };
            let sign = if roll(40) == 0 { -1.0 } else { 1.0 };
            match kept {
                Store::F32(kept) => {
                    kept.as_mut_slice()[k] = often as f32 * of_hand[i % hands] * few * sign;
                }
                Store::U16 { q, .. } => q.as_mut_slice()[k] = often,
                _ => unreachable!(),
            }
        }
    }
}

/// The user's own numbers: every hand takes the first of the `actions` a
/// quarter of the time, or half, or never...
fn locked(actions: usize, hands: usize) -> Vec<f32> {
    let first = |hand: usize| (hand % 5) as f32 / 4.0;
    let play = |k: usize| match k / hands {
        0 => first(k % hands),
        _ => (1.0 - first(k % hands)) / (actions - 1) as f32,
    };
    (0..actions * hands).map(play).collect()
}

/// (Some hands are in both.)
const RANGES: [&str; 2] = [
    "AA,77,AKs,K7s,A5s,QJs,T9s,65s,72o,KQo:0.5,JTo:0.25",
    "KK,99,77:0.4,22,AQs,A5s,KJs,JTs,T9s:0.8,98s,87s,54s,A7o:0.6,72s",
];

fn two(
    ranges: [&str; 2],
    board: &str,
    streets: [Value; 3],
    tree: Value,
    storage: Storage,
    play: Play,
) -> Solver {
    let base =
        json!({"starting_pot": 10.0, "effective_stack": 20.0, "oop": streets, "ip": streets});
    let config: SpotConfig = serde_json::from_value(json!({
        "board": board, "range_oop": ranges[0], "range_ip": ranges[1],
        "tree": with(base, tree),
    }))
    .unwrap();
    let mut s = Solver::with_storage(Arc::new(Spot::new(config).unwrap()), storage);
    if let Play::Solved(rounds) = play {
        (0..rounds).for_each(|_| s.iterate());
    } else {
        for (p, kept) in s.strat.iter_mut().enumerate() {
            make_up(kept, s.spot.hands[p].len(), decisions_of_two(&s.spot, p));
        }
    }
    if let Play::Locked = play {
        let nodes = s.spot.tree.nodes.iter().zip(0..);
        for (node, i) in nodes.filter(|(n, _)| n.has_data()).step_by(2) {
            let hands = s.spot.hands[node.player as usize].len();
            s.locks.insert(i, locked(node.num_children as usize, hands));
        }
    }
    s.ensure_symmetric();
    s
}

fn three(
    board: &str,
    stacks: [f64; NP],
    streets: [Value; 3],
    tree: Value,
    storage: Storage,
    play: Play,
) -> MwSolver {
    let base =
        json!({"starting_pot": 9.0, "stacks": stacks, "sizing": [streets, streets, streets]});
    let config: MwSpotConfig = serde_json::from_value(json!({
        "board": board,
        "ranges": ["AA,77,A5s,QJs,65s:0.5", "KK,AQs,A5s:0.3,JTs,98s", "QQ,22,KJs,JTs:0.6,T9s:0.7,A7s"],
        "tree": with(base, tree),
    }))
    .unwrap();
    let mut s = MwSolver::new(Arc::new(MwSpot::new(config).unwrap()), storage);
    if let Play::Solved(rounds) = play {
        (0..rounds).for_each(|_| s.iterate());
    } else {
        for (p, kept) in s.strat.iter_mut().enumerate() {
            make_up(kept, s.spot.hands[p].len(), decisions_of_three(&s.spot, p));
        }
    }
    if let Play::Locked = play {
        let nodes = s.spot.tree.nodes.iter().zip(0..);
        for (node, i) in nodes.filter(|(n, _)| n.num_children > 1).step_by(2) {
            if node.kind == KIND_ACTION {
                let hands = s.spot.hands[node.player as usize].len();
                s.locks.insert(i, locked(node.num_children as usize, hands));
            }
        }
    }
    s.ensure_symmetric();
    s
}

/// Checks a game and tells how long that took, and how many lines are dead.
fn check<const N: usize>(game: &str, b: &dyn Board<N>, got: Lines) {
    let start = Instant::now();
    same(game, &got, &plain(b));
    let dead = got
        .values()
        .filter(|line| line.players.iter().any(|p| !p.out && p.w == 0.0));
    let (all, dead) = (got.len(), dead.count());
    println!(
        "{game}: {all} lines ({dead} dead) the same, {:.1} s",
        start.elapsed().as_secs_f64()
    );
}

#[test]
fn a_report_for_two_is_the_plain_one() {
    use Play::{Locked, MadeUp, Solved};
    use Storage::{Compressed, F32};
    let bets = |s: &str| [street(s, "60"), street(s, "60"), street(s, "60")];
    let none = || street("", "");
    let icm = |payouts: Value| json!({"icm": {"payouts": payouts, "others": [30.0, 12.0], "behind": [35.0, 20.0]}});
    let many = "10 20 30 40 50 60 70 80 90 100 110 120 130 140 150 a";
    type Game = (&'static str, &'static str, [Value; 3], Value, Storage, Play);
    let games: Vec<Game> = vec![
        ("cash", "Ks7h2d", bets("50"), json!({}), F32, MadeUp),
        (
            "rake, solved in 16 bits",
            "Kh7h2d",
            bets("66"),
            json!({"rake_pct": 0.05, "rake_cap": 1.5}),
            Compressed,
            Solved(12),
        ),
        (
            "rake without a cap, made up in 16 bits",
            "Ah8h3h9c",
            bets("33 a"),
            json!({"rake_pct": 0.04}),
            Compressed,
            MadeUp,
        ),
        (
            "prizes on a flop",
            "7s7h2d",
            [street("a", ""), street("50", ""), none()],
            icm(json!([50.0, 30.0, 20.0])),
            F32,
            Solved(12),
        ),
        (
            "prizes on a turn",
            "Ks7h2dTc",
            bets("50 a"),
            icm(json!([50.0, 30.0])),
            F32,
            MadeUp,
        ),
        (
            "winner takes all",
            "Ks7h2dTc",
            bets("75"),
            icm(json!([100.0])),
            F32,
            MadeUp,
        ),
        (
            "a side game",
            "Ks9h2dTc",
            bets("75"),
            json!({"side_gains": [[4.0, -2.0], [-1.0, 3.0]]}),
            F32,
            MadeUp,
        ),
        (
            "seven-deuce",
            "Ks7h2d",
            [street("a", ""), street("a", ""), street("75", "a")],
            json!({"seven_deuce": {"gain": 8.0, "pay": 4.0}}),
            F32,
            MadeUp,
        ),
        (
            "all in on the flop",
            "9h8c7d",
            bets("100"),
            json!({"effective_stack": 9.0}),
            F32,
            MadeUp,
        ),
        (
            "checked down",
            "QsQh5c",
            [street("50", ""), none(), none()],
            json!({}),
            F32,
            MadeUp,
        ),
        (
            "an old save's rows for a lone check",
            "QsQh5c9d",
            [none(), none(), street("50", "")],
            json!({"single_action_rows": true}),
            Compressed,
            MadeUp,
        ),
        ("locks", "Ks7h2dTc", bets("50 a"), json!({}), F32, Locked),
        (
            "a menu of seven on the river",
            "Ks7h2dTc3s",
            bets("20 40 60 80 100 130"),
            json!({"effective_stack": 90.0}),
            F32,
            MadeUp,
        ),
        (
            "a menu of seventeen on the turn",
            "Ks7h2d",
            [none(), street(many, ""), none()],
            json!({"effective_stack": 90.0}),
            F32,
            MadeUp,
        ),
    ];
    games
        .into_par_iter()
        .for_each(|(game, board, streets, tree, storage, play)| {
            let s = two(RANGES, board, streets, tree, storage, play);
            check(game, &s, s.report_lines());
        });
}

const RIVER: &str = "Ks7h2dTc3s";

/// A river with one bet, for the first player to act.
fn river(ranges: [&str; 2]) -> Solver {
    let streets = [street("", ""), street("", ""), street("50", "")];
    let (storage, play) = (Storage::F32, Play::MadeUp);
    two(ranges, RIVER, streets, json!({}), storage, play)
}

/// Two players' EQR is left out where the range wins less than 2% of the time.
#[test]
fn a_range_that_hardly_wins_has_no_eqr() {
    let s = river(["QJo,77:0.01", "AA,AKs"]);
    let lines = s.report_lines();
    let [first, other] = [0, 1].map(|p| &lines[""].players[p]);
    let eq = first.eq.unwrap();
    assert!(0.0 < eq && eq < 0.02 && first.eqr.is_none(), "{eq}");
    assert!(other.eqr.is_some());
    check("a range that hardly wins", &s, lines);
}

/// A hand counts from a mass of 1e-9 on that it can meet.
#[test]
fn hands_that_meet_next_to_nothing_do_not_count() {
    let mut s = river(RANGES);
    let hands = s.spot.hands[0].len();
    let root = decisions_of_two(&s.spot, 0)[0].clone();
    if let Store::F32(kept) = &mut s.strat[0] {
        let (checks, bets) = kept.as_mut_slice()[root].split_at_mut(hands);
        checks.fill(1.0);
        bets.fill(1e-11);
    }
    let lines = s.report_lines();
    let bet = &lines["a1"];
    assert!(bet.players[0].ev != 0.0);
    assert!(bet.players[1].ev == 0.0 && bet.freqs.iter().all(|&f| f == 0.0));
    check("a bet that is hardly made", &s, lines);
}

#[test]
fn a_report_for_three_is_the_plain_one() {
    use Play::{Locked, MadeUp, Solved};
    use Storage::{Compressed, F32};
    let bets = |s: &str| [street(s, ""), street(s, ""), street(s, "")];
    let none = || street("", "");
    let icm = |payouts: Value| json!({"icm": {"payouts": payouts, "others": [30.0]}});
    let gains = json!([[8.0, -4.0, -4.0], [-2.0, 3.0, -1.0], [-3.0, -3.0, 6.0]]);
    type Game = (
        &'static str,
        &'static str,
        [f64; NP],
        [Value; 3],
        Value,
        Storage,
        Play,
    );
    let games: Vec<Game> = vec![
        (
            "cash",
            "Ks7h2dTc",
            [20.0; NP],
            [none(), street("75", "a"), street("75", "")],
            json!({}),
            F32,
            MadeUp,
        ),
        (
            "a flop, solved in 16 bits",
            "Kh7h2d",
            [18.0; NP],
            [street("100", ""), none(), street("100", "")],
            json!({}),
            Compressed,
            Solved(8),
        ),
        (
            "side pots and rake",
            "Ks7h2d",
            [5.0, 16.0, 11.0],
            [street("a", ""), street("a", ""), none()],
            json!({"rake_pct": 0.05, "rake_cap": 1.0}),
            F32,
            MadeUp,
        ),
        (
            "prizes, uneven stacks",
            "Ks7h2dTc",
            [6.0, 20.0, 14.0],
            bets("a"),
            icm(json!([50.0, 30.0, 20.0])),
            F32,
            MadeUp,
        ),
        (
            "prizes on a flop",
            "8s8h2d",
            [9.0; NP],
            [street("a", ""), none(), none()],
            icm(json!([50.0, 30.0])),
            F32,
            Solved(8),
        ),
        (
            "winner takes all",
            "Ks7h2dTc",
            [20.0, 9.0, 20.0],
            bets("a"),
            icm(json!([100.0])),
            F32,
            MadeUp,
        ),
        (
            "a side game",
            "Ks7h2dTc3s",
            [20.0; NP],
            [none(), none(), street("33 75", "a")],
            json!({"side_gains": gains}),
            F32,
            MadeUp,
        ),
        (
            "locks",
            "Ks7h2dTc3s",
            [20.0; NP],
            [none(), none(), street("50", "a")],
            json!({}),
            F32,
            Locked,
        ),
        (
            "a side game on a turn",
            "Ks7h2dTc",
            [12.0; NP],
            bets("a"),
            json!({"side_gains": gains}),
            Compressed,
            MadeUp,
        ),
    ];
    games
        .into_par_iter()
        .for_each(|(game, board, stacks, streets, tree, storage, play)| {
            let s = three(board, stacks, streets, tree, storage, play);
            check(game, &s, s.report_lines());
        });
}

// ---------------------------------------------------------------------------
// Timings
// ---------------------------------------------------------------------------

const OOP: &str = "55-22,A8s-A2s,K9s-K6s,Q9s-Q6s,J9s-J7s,T8s-T7s,97s,98s,86s,87s,75s,76s,64s,65s,53s,54s,43s,AJo-A8o,KTo-K9o,QTo,QJo,JTo,T9o,98o";
const IP: &str = "22+,A2s+,K6s+,Q8s+,J8s+,T8s+,97s+,87s,76s,65s,A8o+,KTo+,QTo+,JTo";
const OOP3: &str = "TT+,AQs+,AKo,A5s-A4s,KQs,76s,65s";
const IP3: &str = "99-66,AJs-ATs,KJs+,QJs,JTs,T9s,98s,87s,AQo";

/// The spots, and how many rounds each is solved for.
const SPOTS: [(&str, u32); 6] = [
    ("flop-srp", 40),
    ("flop-3bp", 60),
    ("turn-srp", 150),
    ("three-turn", 40),
    ("three-flop", 12),
    ("three-flop-narrow", 40),
];

fn sizes(pct: &str) -> Value {
    pct.split(' ')
        .map(|s| json!({"PotPct": s.parse::<f64>().unwrap()}))
        .collect()
}

fn two_players(name: &str) -> Option<SpotConfig> {
    let (board, oop, ip, pot, stack, flop) = match name {
        "flop-srp" => ("Ks7h2d", OOP, IP, 5.5, 97.0, "50"),
        "flop-3bp" => ("Ks7h2d", OOP3, IP3, 20.0, 90.0, "33 75"),
        "turn-srp" => ("Ks7h2d5c", OOP, IP, 12.0, 90.0, "33 75"),
        _ => return None,
    };
    let street = |b: &str| json!({"bet": sizes(b), "raise": [{"PotPct": 60.0}], "donk": []});
    let side = json!([street(flop), street("75"), street("75")]);
    Some(
        serde_json::from_value(json!({
            "board": board, "range_oop": oop, "range_ip": ip,
            "tree": {"starting_pot": pot, "effective_stack": stack, "rake_pct": 0.0,
                     "rake_cap": 0.0, "oop": side, "ip": side, "allin_threshold": 0.67,
                     "max_raises": 3},
        }))
        .unwrap(),
    )
}

fn three_players(name: &str) -> Option<MwSpotConfig> {
    let (board, ranges, stack, raises) = match name {
        "three-turn" => (
            "Ks7h2d5c",
            [
                "22-99,A2s-A9s,K2s-KTs,Q5s-QTs,J7s-JTs,T7s-T9s,96s-98s,86s-87s,75s-76s,64s-65s,53s-54s,43s,A2o-ATo,K8o-KTo,Q9o-QTo,J9o-JTo,T9o,98o",
                "22+,A2s+,K5s+,Q8s+,J8s+,T8s+,97s+,86s+,75s+,65s,54s,A8o+,KTo+,QTo+,JTo",
                "22-JJ,A2s-AJs,K9s-KQs,Q9s-QJs,J9s-JTs,T8s-T9s,97s-98s,86s-87s,75s-76s,65s,54s,AJo-AQo,KJo-KQo,QJo",
            ],
            97.5,
            2,
        ),
        "three-flop" => (
            "Ks7h2d",
            [
                "22-99,A2s-A9s,K9s-KTs,Q9s-QTs,J9s-JTs,T8s-T9s,98s,87s,76s,65s",
                "22+,A9s+,KTs+,QTs+,JTs,T9s,98s,ATo+,KJo+",
                "22-JJ,ATs-AJs,KTs-KQs,QJs,JTs,T9s,AQo,KQo",
            ],
            24.0,
            1,
        ),
        "three-flop-narrow" => (
            "Td9d4s",
            ["JJ-88,AQs,AJs,KQs,QJs,JTs", "QQ-99,AKs,AQs,KQs,JTs,T9s", "AA,TT-77,AJs,KJs,98s"],
            24.0,
            1,
        ),
        _ => return None,
    };
    let street = json!({"bet": sizes("66"), "raise": [{"PotPct": 100.0}], "donk": []});
    let seat = json!([street, street, street]);
    Some(
        serde_json::from_value(json!({
            "board": board, "ranges": ranges,
            "tree": {"starting_pot": 8.0, "stacks": [stack, stack, stack], "rake_pct": 0.0,
                     "rake_cap": 0.0, "sizing": [seat, seat, seat], "allin_threshold": 0.67,
                     "add_allin": false, "max_raises": raises},
        }))
        .unwrap(),
    )
}

fn bytes(plays: &mut [f32]) -> &mut [u8] {
    // SAFETY: every four bytes are a number
    unsafe { std::slice::from_raw_parts_mut(plays.as_mut_ptr().cast(), plays.len() * 4) }
}

fn file(name: &str) -> PathBuf {
    let dir = std::env::var("REPORT_PERF_DIR").expect("REPORT_PERF_DIR: where the spots are kept");
    PathBuf::from(dir).join(format!("{name}.plays"))
}

/// The average strategies, which are all a report reads of a solve.
fn keep(name: &str, stores: &mut [Store]) {
    let mut f = std::fs::File::create(file(name)).unwrap();
    for store in stores {
        let Store::F32(plays) = store else {
            panic!("solved in f32");
        };
        f.write_all(bytes(plays.as_mut_slice())).unwrap();
    }
}

fn read(f: &mut std::fs::File, store: &mut Store, decisions: Vec<Range<usize>>) {
    match store {
        Store::F32(plays) => f.read_exact(bytes(plays.as_mut_slice())).unwrap(),
        Store::U16 { q, .. } => {
            let q = q.as_mut_slice();
            let mut plays = vec![0f32; q.len()];
            f.read_exact(bytes(&mut plays)).unwrap();
            for at in decisions {
                let plays = &plays[at.clone()];
                quantize_u16(plays, plays.iter().copied().fold(0.0, f32::max), &mut q[at]);
            }
        }
        _ => unreachable!(),
    }
}

/// `REPORT_PERF_SPOT`: names from `SPOTS` with commas between, or all of them.
fn asked() -> Vec<String> {
    match std::env::var("REPORT_PERF_SPOT") {
        Ok(names) => names.split(',').map(String::from).collect(),
        Err(_) => SPOTS.iter().map(|(name, _)| name.to_string()).collect(),
    }
}

#[test]
#[ignore = "solves the spots of the timing: minutes"]
fn make_spots() {
    for name in asked() {
        let start = Instant::now();
        let (_, rounds) = *SPOTS.iter().find(|spot| spot.0 == name).expect("a spot");
        let (nodes, hands) = if let Some(config) = two_players(&name) {
            let mut s = Solver::new(Arc::new(Spot::new(config).unwrap()));
            (0..rounds).for_each(|_| s.iterate());
            s.ensure_symmetric();
            keep(&name, &mut s.strat);
            let hands = s.spot.hands.iter().map(Vec::len).collect::<Vec<_>>();
            (s.spot.tree.nodes.len(), hands)
        } else {
            let spot = MwSpot::new(three_players(&name).unwrap()).unwrap();
            let mut s = MwSolver::new(Arc::new(spot), Storage::F32);
            (0..rounds).for_each(|_| s.iterate());
            s.ensure_symmetric();
            keep(&name, &mut s.strat);
            let hands = s.spot.hands.iter().map(Vec::len).collect::<Vec<_>>();
            (s.spot.tree.nodes.len(), hands)
        };
        let seconds = start.elapsed().as_secs_f64();
        println!("{name}: {nodes} nodes, hands {hands:?}, {rounds} rounds, {seconds:.0} s");
    }
}

#[test]
#[ignore = "a timing: needs the spots of `make_spots`"]
fn time_a_report() {
    let runs = std::env::var("REPORT_PERF_RUNS").map_or(1, |n| n.parse().unwrap());
    for name in asked() {
        let (of, storage) = match name.strip_suffix("-u16") {
            Some(of) => (of, Storage::Compressed),
            None => (&name[..], Storage::F32),
        };
        let mut f = std::fs::File::open(file(of)).unwrap();
        let report: Box<dyn Fn() -> Lines> = if let Some(config) = two_players(of) {
            let mut s = Solver::with_storage(Arc::new(Spot::new(config).unwrap()), storage);
            for (p, store) in s.strat.iter_mut().enumerate() {
                read(&mut f, store, decisions_of_two(&s.spot, p));
            }
            Box::new(move || s.report_lines())
        } else {
            let spot = MwSpot::new(three_players(of).unwrap()).unwrap();
            let mut s = MwSolver::new(Arc::new(spot), storage);
            for (p, store) in s.strat.iter_mut().enumerate() {
                read(&mut f, store, decisions_of_three(&s.spot, p));
            }
            Box::new(move || s.report_lines())
        };
        for _ in 0..runs {
            let start = Instant::now();
            let lines = report();
            let ms = start.elapsed().as_secs_f64() * 1e3;
            let text = serde_json::to_vec(&lines).unwrap();
            let hash = text.iter().fold(0xcbf29ce484222325u64, |h, &b| {
                (h ^ b as u64).wrapping_mul(0x100000001b3)
            });
            let (n, bytes) = (lines.len(), text.len());
            println!("REPORT {name} {ms:.1} ms, {n} lines, {bytes} bytes, hash {hash:016x}");
        }
    }
}
