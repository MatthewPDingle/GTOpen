//! Aggregated flop reports: one traversal of a solved board that records, at
//! every action node, the pair-mass-weighted strategy, per-player EV / EQ /
//! EQR and (at the nodes people actually study) a hand-category breakdown.
//! Turn and river nodes are keyed by the LINE SHAPE — chance steps are
//! abstracted to `c` — and pooled over every card that can be dealt, so
//! "IP's first turn decision after check / bet 33% / call" is ONE entry per
//! board no matter which turn came. The REPORTS tab aggregates these entries
//! across boards at any node without re-solving (the full solves would be
//! gigabytes per board; these summaries are a couple of MB).
//!
//! Weighting is the pair mass (reach × card-removal-adjusted opponent mass)
//! everywhere: it is the probability the situation actually arises with the
//! hand, and the only weighting under which EV_OOP + EV_IP = pot.

use std::{
    collections::BTreeMap,
    ops::{AddAssign, Range},
    sync::OnceLock,
};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    cards::{rank, suit, Card},
    cfr::Solver,
    game::{Dealt, HandInfo, Spot},
    query::ActionView,
    store::Store,
    tree::{Node, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, SENTINEL},
};

// ---------------------------------------------------------------------------
// Hand categories (mirrors web/js/classify.js — keep the two in lockstep)
// ---------------------------------------------------------------------------

pub const MADE: [&str; 17] = [
    "sf",
    "quads",
    "boat",
    "flush",
    "straight",
    "set",
    "trips",
    "two_pair",
    "overpair",
    "top_pair",
    "underpair",
    "second_pair",
    "third_pair",
    "weak_pair",
    "ace_high",
    "king_high",
    "no_made",
];
pub const DRAW: [&str; 8] = [
    "combo", "nut_fd", "fd", "oesd", "gutshot", "bdfd2", "bdfd1", "no_draw",
];
pub const EQA: [&str; 7] = [
    "eqa_90", "eqa_80", "eqa_70", "eqa_60", "eqa_50", "eqa_25", "eqa_0",
];

/// What a turn card does to the flop it lands on (mirrors
/// web/js/report_turns.js — keep the two in lockstep). A card can be several
/// at once (an overcard that also brings a third suit); `blank` is none.
pub const TURN_KINDS: [&str; 6] = ["over", "pair_top", "pair_low", "flush", "straight", "blank"];

/// Which `TURN_KINDS` the turn `card` is on `flop`.
/// - over: higher than every flop card
/// - pair_top / pair_low: pairs the highest flop rank / a lower one
/// - flush: the third (or fourth) card of a suit
/// - straight: a straight becomes possible with it (it and two flop ranks
///   inside one run of five, an ace also low)
pub fn turn_kinds(flop: &[Card], card: Card) -> [bool; 6] {
    let r = rank(card) as i32;
    let top = flop.iter().map(|&c| rank(c) as i32).max().unwrap_or(-1);
    let paired = flop.iter().any(|&c| rank(c) as i32 == r);
    let over = r > top;
    let flush = flop.iter().filter(|&&c| suit(c) == suit(card)).count() >= 2;
    // A straight becomes possible with this card: it and two other flop
    // ranks sit inside one run of five (an ace also plays low, below the 2).
    let mut ranks: Vec<i32> = Vec::new();
    for &c in flop {
        let x = rank(c) as i32;
        for x in if x == 12 { vec![12, -1] } else { vec![x] } {
            if !ranks.contains(&x) {
                ranks.push(x);
            }
        }
    }
    let runs = |r: i32| {
        (r - 4..=r).any(|lo| {
            ranks
                .iter()
                .filter(|&&x| x != r && x >= lo && x <= lo + 4)
                .count()
                >= 2
        })
    };
    let straight = !paired && (runs(r) || (r == 12 && runs(-1)));
    let any = over || paired || flush || straight;
    [
        over,
        paired && r == top,
        paired && r != top,
        flush,
        straight,
        !any,
    ]
}

/// Where a kind of hand stands in `MADE` or `DRAW`, found while compiling.
const fn place(kinds: &[&str], kind: &str) -> u8 {
    let kind = kind.as_bytes();
    let mut at = 0;
    loop {
        let name = kinds[at].as_bytes();
        let mut same = name.len() == kind.len();
        let mut i = 0;
        while same && i < kind.len() {
            same = name[i] == kind[i];
            i += 1;
        }
        if same {
            return at as u8;
        }
        at += 1;
    }
}

/// `ranks` (a bit each) shifted up by one, with the ace below the deuce too.
fn with_low_ace(ranks: u32) -> u32 {
    (ranks << 1) | ((ranks >> 12) & 1)
}

fn has_straight(ranks: u32) -> bool {
    let m = with_low_ace(ranks);
    m & (m >> 1) & (m >> 2) & (m >> 3) & (m >> 4) != 0
}

/// The ranks that make a straight of `ranks`, which has none yet.
fn straight_outs(ranks: u32) -> u32 {
    let m = with_low_ace(ranks);
    let [a, b, c, d, e] = [m, m >> 1, m >> 2, m >> 3, m >> 4];
    // the runs of five, by their lowest rank, that have all but one of theirs
    let all_but = [
        b & c & d & e,
        a & c & d & e,
        a & b & d & e,
        a & b & c & e,
        a & b & c & d,
    ];
    let outs = all_but
        .into_iter()
        .enumerate()
        .fold(0, |outs, (missing, runs)| outs | (runs & 0x3ff) << missing);
    (outs >> 1) | ((outs & 1) << 12)
}

/// What `classify` asks of a board, worked out once for all the hands on it.
struct BoardRanks {
    cards: usize,
    /// How many cards there are of each rank and of each suit.
    of_rank: [u8; 13],
    of_suit: [u8; 4],
    /// The ranks there are, a bit each: in all, of each suit, and those there
    /// are 0, 1, 2, 3 or 4 cards of.
    ranks: u32,
    in_suit: [u32; 4],
    times: [u32; 5],
    /// The highest rank (0 without a card), and how many of the board's ranks
    /// are higher than each.
    top: usize,
    above: [u8; 13],
    /// The ranks that make a straight of the board alone.
    outs: u32,
}

impl BoardRanks {
    fn new(board: &[Card]) -> Self {
        let (mut of_rank, mut of_suit) = ([0u8; 13], [0u8; 4]);
        let (mut ranks, mut in_suit) = (0u32, [0u32; 4]);
        for &c in board {
            of_rank[rank(c) as usize] += 1;
            of_suit[suit(c) as usize] += 1;
            ranks |= 1 << rank(c);
            in_suit[suit(c) as usize] |= 1 << rank(c);
        }
        let with = |n: u8| (0..13).fold(0, |m, r| m | ((of_rank[r] == n) as u32) << r);
        BoardRanks {
            cards: board.len(),
            of_rank,
            of_suit,
            ranks,
            in_suit,
            times: [0, 1, 2, 3, 4].map(with),
            top: ranks.checked_ilog2().unwrap_or(0) as usize,
            above: std::array::from_fn(|r| (ranks >> r >> 1).count_ones() as u8),
            outs: straight_outs(ranks),
        }
    }

    /// `classify` on this board.
    fn classify(&self, c1: Card, c2: Card) -> (u8, u8) {
        const SF: u8 = place(&MADE, "sf");
        const QUADS: u8 = place(&MADE, "quads");
        const BOAT: u8 = place(&MADE, "boat");
        const FLUSH: u8 = place(&MADE, "flush");
        const STRAIGHT: u8 = place(&MADE, "straight");
        const SET: u8 = place(&MADE, "set");
        const TRIPS: u8 = place(&MADE, "trips");
        const TWO_PAIR: u8 = place(&MADE, "two_pair");
        const OVERPAIR: u8 = place(&MADE, "overpair");
        const UNDERPAIR: u8 = place(&MADE, "underpair");
        const PAIRS: [u8; 4] = [
            place(&MADE, "top_pair"),
            place(&MADE, "second_pair"),
            place(&MADE, "third_pair"),
            place(&MADE, "weak_pair"),
        ];
        const ACE_HIGH: u8 = place(&MADE, "ace_high");
        const KING_HIGH: u8 = place(&MADE, "king_high");
        const NO_MADE: u8 = place(&MADE, "no_made");
        const COMBO: u8 = place(&DRAW, "combo");
        const NUT_FD: u8 = place(&DRAW, "nut_fd");
        const FD: u8 = place(&DRAW, "fd");
        const OESD: u8 = place(&DRAW, "oesd");
        const GUTSHOT: u8 = place(&DRAW, "gutshot");
        const BDFD2: u8 = place(&DRAW, "bdfd2");
        const BDFD1: u8 = place(&DRAW, "bdfd1");
        const NO_DRAW: u8 = place(&DRAW, "no_draw");

        let hr = [rank(c1) as usize, rank(c2) as usize];
        let hs = [suit(c1) as usize, suit(c2) as usize];
        let pocket = hr[0] == hr[1];
        let hole = 1u32 << hr[0] | 1 << hr[1];
        let ranks = self.ranks | hole;
        // the ranks there are `n` cards of with the hand's: only the hand's own
        // two differ from the board's
        let count = hr.map(|r| self.of_rank[r] as usize + 1 + pocket as usize);
        let times = |n: usize| {
            let own = |k: usize| ((count[k] == n) as u32) << hr[k];
            self.times[n] & !hole | own(0) | own(1)
        };
        let of_hole = |s: usize| (hs[0] == s) as u8 + (hs[1] == s) as u8;
        let in_suit = |s: usize| self.of_suit[s] + of_hole(s);
        // the ranks of suit `s`, the hand's too
        let ranks_in = |s: usize| {
            let own = |k: usize| ((hs[k] == s) as u32) << hr[k];
            self.in_suit[s] | own(0) | own(1)
        };

        let flush = (0..4).rev().find(|&s| in_suit(s) >= 5);
        let (trips, pairs) = (times(3), times(2));
        let made = if flush.is_some_and(|s| has_straight(ranks_in(s))) {
            SF
        } else if times(4) != 0 {
            QUADS
        } else if trips != 0 && (trips.count_ones() > 1 || pairs != 0) {
            BOAT
        } else if flush.is_some() {
            FLUSH
        } else if has_straight(ranks) {
            STRAIGHT
        } else if trips != 0 && self.of_rank[trips.ilog2() as usize] < 3 {
            if pocket {
                SET
            } else {
                TRIPS
            }
        } else {
            // pairs the hand has a card in (the board's own are everyone's)
            let own = pairs & hole & (self.times[0] | self.times[1]);
            if own.count_ones() >= 2 {
                TWO_PAIR
            } else if pocket && self.of_rank[hr[0]] == 0 {
                if hr[0] > self.top {
                    OVERPAIR
                } else {
                    UNDERPAIR
                }
            } else if own != 0 {
                PAIRS[self.above[own.ilog2() as usize].min(3) as usize]
            } else {
                match hr[0].max(hr[1]) {
                    12 => ACE_HIGH,
                    11 => KING_HIGH,
                    _ => NO_MADE,
                }
            }
        };
        if self.cards >= 5 || made <= STRAIGHT {
            return (made, NO_DRAW);
        }

        let fd = (0..4).rev().find(|&s| in_suit(s) == 4 && of_hole(s) > 0);
        // those of the board alone are everyone's
        let outs = (straight_outs(ranks) & !self.outs).count_ones();
        let draw = match (fd, outs) {
            (Some(_), 1..) => COMBO,
            (Some(s), 0) => {
                // the highest card of the suit that is not on the board
                let best = (!self.in_suit[s] & 0x1fff).ilog2() as usize;
                if (0..2).any(|k| hs[k] == s && hr[k] == best) {
                    NUT_FD
                } else {
                    FD
                }
            }
            (None, 2..) => OESD,
            (None, 1) => GUTSHOT,
            (None, 0) if self.cards == 3 => {
                let backdoor = |n: u8| (0..4).any(|s| in_suit(s) == 3 && of_hole(s) == n);
                if backdoor(2) {
                    BDFD2
                } else if backdoor(1) {
                    BDFD1
                } else {
                    NO_DRAW
                }
            }
            (None, 0) => NO_DRAW,
        };
        (made, draw)
    }
}

/// (made, draw) category indices of a hand on `board` (all cards dealt so
/// far). Exactly classify.js's rules.
pub fn classify(board: &[Card], c1: Card, c2: Card) -> (u8, u8) {
    BoardRanks::new(board).classify(c1, c2)
}

fn eqa_bucket(eq: f32) -> usize {
    let below = |least: f32| (eq < least) as usize;
    // (added up and not branched on: which one it is is hard to guess)
    [0.9, 0.8, 0.7, 0.6, 0.5, 0.25].map(below).iter().sum()
}

// ---------------------------------------------------------------------------
// Output types (what a per-board report file holds)
// ---------------------------------------------------------------------------

/// One hand category's share of a player's range at a node, with its
/// pair-mass-weighted EV / EQ and (actor only) action frequencies.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatStat {
    pub w: f32,
    pub ev: f32,
    pub eq: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub freqs: Vec<f32>,
}

/// Category breakdowns, indexed like `MADE` / `DRAW` / `EQA`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatBreakdown {
    pub made: Vec<CatStat>,
    pub draw: Vec<CatStat>,
    pub eqa: Vec<CatStat>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerStat {
    /// Pair mass at this node (Σ reach × valid): how much of the situation
    /// this player's range represents; the weight for cross-board pooling.
    pub w: f32,
    pub ev: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eq: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eqr: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cats: Option<CatBreakdown>,
    /// This player has folded (three players only): no numbers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub out: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LineSummary {
    /// "action" | "chance" | "terminal_fold" | "terminal_showdown"
    pub kind: String,
    pub street: u8,
    pub pot: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<String>,
    /// Actor's pair-mass-weighted action frequencies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub freqs: Vec<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub players: Vec<PlayerStat>,
    /// On a flop board, at the turn's first decision and the replies to it:
    /// this node split by what the turn card did to the flop, indexed like
    /// `TURN_KINDS` (a card can count under several).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<TurnStat>,
    /// Why the actor bets here, by kind of hand (`reasons::why_summary`):
    /// only where a report was asked for it, at each player's first bet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<crate::reasons::WhySummary>,
}

/// One kind of turn card at a turn decision, pooled over its cards.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TurnStat {
    /// How many turn cards of this kind the node was reached on.
    pub cards: u32,
    /// Each player's pair mass on these cards (the weight for pooling).
    pub w: Vec<f32>,
    pub ev: Vec<f32>,
    pub eq: Vec<f32>,
    /// The actor's action frequencies on these cards.
    pub freqs: Vec<f32>,
}

// ---------------------------------------------------------------------------
// The lines of a board and their sums (pooled over cards for turn/river
// shapes), for `N` players: the three-player board is read by
// `multiway::report`
// ---------------------------------------------------------------------------

/// A node of either tree, as far as the lines go.
pub(crate) struct Look<const N: usize> {
    pub(crate) kind: u8,
    pub(crate) player: u8,
    pub(crate) street: u8,
    pub(crate) pot: f64,
    /// What winning the pot is worth to each player, in the units of the EVs:
    /// the pot, where those are chips. `None`: there is no EQR.
    pub(crate) worth: Option<[f64; N]>,
    pub(crate) actions: Vec<ActionView>,
    /// Who has folded (three players only).
    pub(crate) out: [bool; N],
    /// What comes after each action, or after any one card.
    pub(crate) next: Vec<u32>,
}

/// The nodes after one, whose entries in its tree start `children`: one for
/// each action, or for a card one that stands for all.
pub(crate) fn after(kind: u8, actions: u8, children: &[u32]) -> Vec<u32> {
    match kind {
        KIND_ACTION => children[..actions as usize].to_vec(),
        KIND_CHANCE => {
            let first = children.iter().copied().find(|&n| n != SENTINEL);
            first.into_iter().collect()
        }
        _ => Vec::new(),
    }
}

/// A node as it is on every card it is reached on: which cards came changes
/// nothing about the betting after them.
pub(crate) struct Step {
    /// The node on the first of the cards.
    node: u32,
    pub(crate) kind: u8,
    player: usize,
    pub(crate) actions: usize,
    /// Its line, where it is recorded.
    pub(crate) line: Option<usize>,
    /// The step after its first action (those after the others follow), or
    /// after a card.
    pub(crate) next: usize,
    /// Where the sums are of its line, then of all the lines after it.
    sums: Range<usize>,
}

/// One line of the report: what `LineSummary` says of it but the numbers.
pub(crate) struct Line<const N: usize> {
    key: String,
    look: Look<N>,
    /// Whether it keeps equities and kinds of hands.
    pub(crate) full: bool,
    /// Whether it is split by what the turn card did.
    pub(crate) split: bool,
    /// Where its sums start among those of all the lines.
    at: usize,
}

/// The lines of a tree.
///
/// Their sums are one long list of numbers, where those after an action or a
/// card are together: so a card's share is added to the others' in one go, and
/// threads can work on the sums after several actions. A line has a row of sums
/// for each player, the same rows again for each kind of turn card (after how
/// many there were), and a row for each player's kinds of hands.
pub(crate) struct Lines<const N: usize> {
    pub(crate) steps: Vec<Step>,
    pub(crate) lines: Vec<Line<N>>,
    /// How many sums there are.
    pub(crate) len: usize,
}

impl<const N: usize> Lines<N> {
    /// Those of the tree `look` looks at, on a board of so many `cards`.
    pub(crate) fn new(cards: usize, look: &dyn Fn(u32) -> Look<N>) -> Self {
        let mut lines = Lines {
            steps: Vec::new(),
            lines: Vec::new(),
            len: 0,
        };
        lines.round(0, "", cards == 3, look);
        lines.place(0);
        lines
    }

    /// Adds the betting round that starts at the node `root`, then what comes
    /// after it. Keys use `a<i>` per action and `c` per card.
    fn round(&mut self, root: u32, key: &str, flop: bool, look: &dyn Fn(u32) -> Look<N>) {
        let then = |key: &str, step: String| match key {
            "" => step,
            key => format!("{key},{step}"),
        };
        let first = self.steps.len();
        // with each node its key and how many actions into the street it sits
        let mut nodes = vec![(root, key.to_string(), 0)];
        let mut deals = Vec::new();
        for k in 0.. {
            let Some((node, key, depth)) = nodes.get(k).cloned() else {
                break;
            };
            let look = look(node);
            let next = first + nodes.len();
            if look.kind == KIND_ACTION {
                let next = look.next.iter().enumerate();
                nodes.extend(next.map(|(a, &n)| (n, then(&key, format!("a{a}")), depth + 1)));
            } else if look.kind == KIND_CHANCE {
                deals.push((first + k, look.next[0], then(&key, "c".into())));
            }
            // a chance node's `street` is the one being dealt INTO; the actions
            // that led to it were on the previous street, whose cap applies
            let street = (look.street as usize)
                .saturating_sub((look.kind == KIND_CHANCE) as usize)
                .min(2);
            let full = look.kind == KIND_ACTION && depth <= FULL_DEPTH[street];
            let line = (depth <= RECORD_DEPTH[street]).then_some(self.lines.len());
            self.steps.push(Step {
                node,
                kind: look.kind,
                player: look.player as usize,
                actions: look.actions.len(),
                line,
                next,
                sums: 0..0,
            });
            if line.is_some() {
                self.lines.push(Line {
                    key,
                    split: full && flop && look.street == 1,
                    full,
                    look,
                    at: 0,
                });
            }
        }
        for (step, root, key) in deals {
            self.steps[step].next = self.steps.len();
            self.round(root, &key, flop, look);
        }
    }

    /// Gives the line of step `k` its place among the sums, then those after it.
    fn place(&mut self, k: usize) {
        let from = self.len;
        let Step {
            line, kind, next, ..
        } = self.steps[k];
        if let Some(line) = line {
            self.lines[line].at = from;
            self.len += self.lines[line].len();
        }
        let after = match kind {
            KIND_ACTION => self.steps[k].actions,
            kind => (kind == KIND_CHANCE) as usize,
        };
        (next..next + after).for_each(|k| self.place(k));
        self.steps[k].sums = from..self.len;
    }

    /// The step after each action of `step`, with its part of the `sums` after
    /// it.
    pub(crate) fn split<'a>(
        &'a self,
        step: &Step,
        mut sums: &'a mut [f64],
    ) -> impl Iterator<Item = (usize, &'a mut [f64])> {
        (step.next..step.next + step.actions).map(move |k| {
            let part = sums.split_off_mut(..self.steps[k].sums.len());
            (k, part.expect("sums for each step"))
        })
    }

    /// The report: the lines with their `sums`.
    pub(crate) fn finish(self, sums: &[f64]) -> BTreeMap<String, LineSummary> {
        let line = |line: Line<N>| {
            let summary = line.finish(&sums[line.at..][..line.len()]);
            (line.key, summary)
        };
        self.lines.into_iter().map(line).collect()
    }
}

/// Adds each number to its sum.
pub(crate) fn add<T: Copy + AddAssign>(sums: &mut [T], more: &[T]) {
    for (sum, &x) in sums.iter_mut().zip(more) {
        *sum += x;
    }
}

/// A row for the longest menu there can be.
const LONGEST: usize = 260;
/// The kinds a hand counts under, one after the other.
const KINDS: usize = MADE.len() + DRAW.len() + EQA.len();

/// One player at a node, for `Line::note`: a number per hand.
pub(crate) struct Seat<'a> {
    pub(crate) reach: &'a [f32],
    /// The opponents' mass it can meet.
    pub(crate) valid: &'a [f64],
    /// Its EV, as Browse shows it, and its equity, where the node keeps that:
    /// any number for a hand that cannot be here.
    pub(crate) ev: &'a [f64],
    pub(crate) eq: Option<&'a [f32]>,
    /// (made, draw), where the node keeps hand classes.
    pub(crate) cats: Option<&'a [(u8, u8)]>,
    /// The strategy (action-major), for the player to act.
    pub(crate) plays: Option<&'a [f32]>,
}

/// Hands are noted this many at a time.
const EIGHT: usize = 8;

/// The eight numbers of `row` from hand `i` on: zeros past its end.
#[inline(always)]
fn eight<T: Copy + Default>(row: &[T], i: usize) -> [T; EIGHT] {
    let row = &row[i..];
    row.first_chunk().copied().unwrap_or_else(|| {
        let mut last = [T::default(); EIGHT];
        last[..row.len()].copy_from_slice(row);
        last
    })
}

impl<const N: usize> Line<N> {
    /// Actions of player `p` here.
    fn acts(&self, p: usize) -> usize {
        let acts = self.look.kind == KIND_ACTION && self.look.player as usize == p;
        if acts {
            self.look.actions.len()
        } else {
            0
        }
    }

    /// The length of player `p`'s rows of sums. Each hand counts by its pair
    /// mass: a row has the sum of the mass itself, of the EV, of the equity and
    /// of how often the player takes each action.
    fn row(&self, p: usize) -> usize {
        match 3 + self.acts(p) {
            ..=4 => 4,
            5..=8 => 8,
            9..=16 => 16,
            17..=32 => 32,
            33..=64 => 64,
            _ => LONGEST,
        }
    }

    /// Player `p`'s row among `rows`.
    fn of<'a>(&self, rows: &'a [f64], p: usize) -> &'a [f64] {
        &rows[self.before(p)..][..self.row(p)]
    }

    /// The length of the rows of the players before `p`.
    fn before(&self, p: usize) -> usize {
        (0..p).map(|p| self.row(p)).sum()
    }

    /// Where the rows of player `p`'s kinds of hands start.
    fn kinds(&self, p: usize) -> usize {
        let turns = self.split as usize * TURN_KINDS.len() * (1 + self.before(N));
        self.before(N) + turns + self.full as usize * KINDS * self.before(p)
    }

    /// How many sums it has. Where the hand is over there are none.
    pub(crate) fn len(&self) -> usize {
        match self.look.kind {
            KIND_ACTION | KIND_CHANCE => self.kinds(N),
            _ => 0,
        }
    }

    /// Adds player `p`'s range to the line's `sums`.
    pub(crate) fn note(&self, sums: &mut [f64], p: usize, seat: &Seat) {
        match self.row(p) {
            4 => self.add_hands::<4>(sums, p, seat),
            8 => self.add_hands::<8>(sums, p, seat),
            16 => self.add_hands::<16>(sums, p, seat),
            32 => self.add_hands::<32>(sums, p, seat),
            64 => self.add_hands::<64>(sums, p, seat),
            _ => self.add_hands::<LONGEST>(sums, p, seat),
        }
    }

    fn add_hands<const ROW: usize>(&self, sums: &mut [f64], p: usize, seat: &Seat) {
        let nh = seat.reach.len();
        let (rows, kinds) = sums.split_at_mut(self.kinds(p));
        let total = rows[self.before(p)..]
            .first_chunk_mut::<ROW>()
            .expect("a row");
        let (kinds, _) = kinds.as_chunks_mut::<ROW>();
        let mut all = *total;
        for i in (0..nh).step_by(EIGHT) {
            let (valid, ev) = (eight(seat.valid, i), eight(seat.ev, i));
            let reach = eight(seat.reach, i).map(f64::from);
            // the mass; none for a hand that is not here, which then adds zeros
            let here = |j: usize| (valid[j] > 1e-9) & (reach[j] > 0.0);
            let mass = |j: usize| if here(j) { reach[j] * valid[j] } else { 0.0 };
            let w: [f64; EIGHT] = std::array::from_fn(mass);
            let mut of = [[0f64; EIGHT]; ROW];
            of[0] = w;
            of[1] = std::array::from_fn(|j| if w[j] > 0.0 { w[j] * ev[j] } else { 0.0 });
            let eq = seat.eq.map(|eq| eight(eq, i));
            if let Some(eq) = eq {
                let part = |j: usize| w[j] * eq[j] as f64;
                of[2] = std::array::from_fn(|j| if eq[j].is_nan() { 0.0 } else { part(j) });
            }
            if let Some(plays) = seat.plays {
                for (x, plays) in of[3..].iter_mut().zip(plays.chunks_exact(nh)) {
                    let plays = eight(plays, i);
                    *x = std::array::from_fn(|j| w[j] * plays[j] as f64);
                }
            }
            for (all, of) in all.iter_mut().zip(&of) {
                of.iter().for_each(|x| *all += x);
            }
            let Some(cats) = seat.cats else {
                continue;
            };
            for j in (0..EIGHT).filter(|&j| w[j] > 0.0) {
                let row = of.each_ref().map(|of| of[j]);
                let (made, draw) = cats[i + j];
                add_row(&mut kinds[made as usize], &row);
                add_row(&mut kinds[MADE.len() + draw as usize], &row);
                if let Some(e) = eq.map(|eq| eq[j]).filter(|e| !e.is_nan()) {
                    add_row(&mut kinds[MADE.len() + DRAW.len() + eqa_bucket(e)], &row);
                }
            }
        }
        *total = all;
    }

    /// The line's sums, so far those of one turn `card`, again under each
    /// thing the card did to the `flop` (`TURN_KINDS`).
    pub(crate) fn split_turn(&self, sums: &mut [f64], flop: &[Card], card: Card) {
        let (rows, turns) = sums.split_at_mut(self.before(N));
        let turns = turns.chunks_exact_mut(1 + rows.len());
        for (is, turn) in turn_kinds(flop, card).into_iter().zip(turns) {
            if is {
                turn[0] = 1.0;
                turn[1..].copy_from_slice(rows);
            }
        }
    }

    fn finish(&self, sums: &[f64]) -> LineSummary {
        // The least equity that gets an EQR. Three players' lines read as Browse
        // does (`rangeStats` in web/js/range_compare.js), two keep their own.
        let least_eq = if N == 2 { 0.02 } else { 1e-9 };
        let mean = |row: &[f64], k: usize| if row[0] > 1e-12 { row[k] / row[0] } else { 0.0 };
        let freqs = |row: &[f64], p: usize| -> Vec<f32> {
            (0..self.acts(p)).map(|a| r4(mean(row, 3 + a))).collect()
        };
        let Look { kind, out, pot, .. } = self.look;
        let over = !matches!(kind, KIND_ACTION | KIND_CHANCE);
        let players = (0..if over { 0 } else { N }).map(|p| {
            let row = self.of(sums, p);
            let (ev, full) = (mean(row, 1), self.full && !out[p]);
            let eq = (full && row[0] > 1e-12).then(|| mean(row, 2));
            let worth = self.look.worth.map(|worth| worth[p]);
            let eqr = eq
                .filter(|&e| e > least_eq)
                .zip(worth.filter(|&worth| worth > 1e-9))
                .map(|(e, worth)| ev / (worth * e));
            let cats = full.then(|| {
                let mut kinds = sums[self.kinds(p)..].chunks_exact(self.row(p));
                let mut next = |n: usize| -> Vec<CatStat> {
                    let stat = |row: &[f64]| CatStat {
                        w: r4(row[0]),
                        ev: r4(mean(row, 1)),
                        eq: r4(mean(row, 2)),
                        freqs: freqs(row, p),
                    };
                    kinds.by_ref().take(n).map(stat).collect()
                };
                CatBreakdown {
                    made: next(MADE.len()),
                    draw: next(DRAW.len()),
                    eqa: next(EQA.len()),
                }
            });
            PlayerStat {
                w: r4(row[0]),
                ev: r4(ev),
                eq: eq.map(r4),
                eqr: eqr.map(r4),
                cats,
                out: out[p],
            }
        });
        let actor = (kind == KIND_ACTION).then_some(self.look.player);
        let turns = sums.get(self.before(N)..).unwrap_or_default();
        let turns = turns.chunks_exact(1 + self.before(N));
        let turns = turns.take(self.split as usize * TURN_KINDS.len());
        LineSummary {
            kind: ["action", "chance", "terminal_fold", "terminal_showdown"][kind as usize].into(),
            street: self.look.street,
            pot,
            actor,
            actions: self.look.actions.iter().map(|a| a.label.clone()).collect(),
            kinds: self.look.actions.iter().map(|a| a.kind.clone()).collect(),
            freqs: actor.map_or(Vec::new(), |p| freqs(self.of(sums, p as usize), p as usize)),
            players: players.collect(),
            why: None,
            turns: turns
                .map(|turn| {
                    let of = |k: usize| {
                        (0..N)
                            .map(|p| r4(mean(self.of(&turn[1..], p), k)))
                            .collect()
                    };
                    let actor = actor.filter(|_| turn[0] > 0.0);
                    TurnStat {
                        cards: turn[0] as u32,
                        w: (0..N).map(|p| r4(self.of(&turn[1..], p)[0])).collect(),
                        ev: of(1),
                        eq: of(2),
                        freqs: actor.map_or(Vec::new(), |p| {
                            freqs(self.of(&turn[1..], p as usize), p as usize)
                        }),
                    }
                })
                .collect(),
        }
    }
}

#[inline(always)]
fn add_row<const ROW: usize>(sums: &mut [f64; ROW], row: &[f64; ROW]) {
    for (sum, x) in sums.iter_mut().zip(row) {
        *sum += x;
    }
}

fn r4(x: f64) -> f32 {
    ((x * 1e4).round() / 1e4) as f32
}

/// Which nodes are written, by street and by how many actions into the
/// street the node sits (0 = the street's first decision): flop and turn
/// nodes all, river nodes up to the first response. Category breakdowns
/// (the expensive part: an equity pass + classification per player) go on
/// every flop node, the turn's first decision + responses, and the river's
/// first decision.
pub(crate) const RECORD_DEPTH: [u8; 3] = [255, 255, 1];
pub(crate) const FULL_DEPTH: [u8; 3] = [255, 1, 0];

/// Each player's hands' (made, draw) categories on a board.
type BoardCats<const N: usize> = [Vec<(u8, u8)>; N];

/// Every hand's categories, by the cards dealt. A board recurs under many
/// betting lines, and the categories depend on its cards alone.
pub(crate) struct Cats<'a, const N: usize> {
    board: &'a [Card],
    hands: &'a [Vec<HandInfo>; N],
    kept: Vec<OnceLock<BoardCats<N>>>,
}

impl<'a, const N: usize> Cats<'a, N> {
    pub(crate) fn new(board: &'a [Card], hands: &'a [Vec<HandInfo>; N]) -> Self {
        let boards = match board.len() {
            3 => 53 + 52 * 52,
            4 => 53,
            _ => 1,
        };
        Cats {
            board,
            hands,
            kept: (0..boards).map(|_| OnceLock::new()).collect(),
        }
    }

    pub(crate) fn on(&self, dealt: &[Card]) -> &BoardCats<N> {
        let key = match *dealt {
            [] => 0,
            [c] => 1 + c as usize,
            [a, b, ..] => 53 + a.min(b) as usize * 52 + a.max(b) as usize,
        };
        self.kept[key].get_or_init(|| {
            let board = BoardRanks::new(&[self.board, dealt].concat());
            let of = |hands: &Vec<HandInfo>| {
                let hands = hands.iter();
                hands.map(|h| board.classify(h.c1, h.c2)).collect()
            };
            self.hands.each_ref().map(of)
        })
    }
}

// ---------------------------------------------------------------------------
// The walk over a two-player board
//
// It goes a betting round at a time: down, how much of each hand gets to each
// step; then up, what it is worth there. So all of a round's reaches are known
// before any is compared, and a board's hands are gone through once for several
// of them (`compare`). Every sum still adds the same numbers in the same order
// as the solver's own functions (and a zero where a tie pays nothing, which
// they leave out), so nothing changes in the last digit. Whoever changes a sum
// there (showdowns, folds, equities, average strategies) changes it here too:
// `tests/report_plain.rs` compares the two.
// ---------------------------------------------------------------------------

/// How many reaches are compared at a time.
const LANES: usize = 8;

/// Calls a method of a `Walk` with as many lanes as `n` reaches need.
macro_rules! in_lanes {
    ($n:expr, $walk:ident.$method:ident($($arg:expr),*)) => {
        match $n {
            1 => $walk.$method::<1>($($arg),*),
            2..=4 => $walk.$method::<4>($($arg),*),
            _ => $walk.$method::<LANES>($($arg),*),
        }
    };
}

/// `L` reaches of the other player side by side, as far as they are added up:
/// in all, and with each card. (64 slots, as in `game::Held`, need no bounds
/// checks. The whole is apart, so that it can stay in registers.)
type With<const L: usize> = [[f64; L]; 64];

#[inline(always)]
fn hold<const L: usize>(all: &mut [f64; L], with: &mut With<L>, h: &HandInfo, reach: &[f32; L]) {
    let reach = reach.map(f64::from);
    add_row(all, &reach);
    add_row(&mut with[(h.c1 & 63) as usize], &reach);
    add_row(&mut with[(h.c2 & 63) as usize], &reach);
}

/// The reach left once `h` blocks both its cards.
#[inline(always)]
fn beside<const L: usize>(all: &[f64; L], with: &With<L>, h: &HandInfo) -> [f64; L] {
    let (a, b) = (&with[(h.c1 & 63) as usize], &with[(h.c2 & 63) as usize]);
    std::array::from_fn(|l| all[l] - a[l] - b[l])
}

/// Each hand's plays (action-major) as shares of all it was kept with, or even
/// ones where that is nothing.
fn shares<T: Copy + Default>(
    kept: &[T],
    hands: usize,
    plays: &mut [f32],
    number: impl Fn(T) -> f64,
    share: impl Fn(f64, f64) -> f32,
) {
    let even = 1.0 / (kept.len() / hands) as f32;
    for i in (0..hands).step_by(EIGHT) {
        let mut all = [0f64; EIGHT];
        for row in kept.chunks_exact(hands) {
            add_row(&mut all, &eight(row, i).map(&number));
        }
        for (row, to) in kept.chunks_exact(hands).zip(plays.chunks_exact_mut(hands)) {
            let x = eight(row, i).map(&number);
            let of = |j: usize| {
                if all[j] > 1e-12 {
                    share(x[j], all[j])
                } else {
                    even
                }
            };
            let got: [f32; EIGHT] = std::array::from_fn(of);
            let to = &mut to[i..];
            let n = to.len().min(EIGHT);
            to[..n].copy_from_slice(&got[..n]);
        }
    }
}

/// Row `k` of a table with rows of `n` numbers.
fn row<T>(table: &[T], n: usize, k: usize) -> &[T] {
    &table[k * n..][..n]
}

fn row_mut<T>(table: &mut [T], n: usize, k: usize) -> &mut [T] {
    &mut table[k * n..][..n]
}

/// Room for `n` times `L` numbers, blank.
fn blank<const L: usize, T: Copy + Default>(room: &mut Vec<T>, n: usize) -> &mut [[T; L]] {
    room.clear();
    room.resize(n * L, T::default());
    room.as_chunks_mut().0
}

/// `L` rows of a table with a row per reach, hand by hand, and zeros after the
/// last hand.
fn across<'a, const L: usize>(
    room: &'a mut Vec<f32>,
    table: &[f32],
    hands: usize,
    rows: impl Iterator<Item = usize>,
) -> &'a [[f32; L]] {
    let out = blank(room, hands + 1);
    for (l, k) in rows.enumerate() {
        for (to, &x) in out.iter_mut().zip(row(table, hands, k)) {
            to[l] = x;
        }
    }
    out
}

/// A question to a full board: what each hand makes at a showdown against one
/// of the other player's reaches.
struct Ask {
    /// Which reach.
    reach: usize,
    /// What a win, a loss and a split pot pay.
    pays: [f64; 3],
    /// The step it is for. `None`: it is the hand's equity.
    step: Option<usize>,
}

/// A betting round, as it is on every card.
struct Round {
    /// Its first step; the others follow.
    first: usize,
    /// By step, which of each player's reaches gets there. A player has one
    /// where the round starts and one more after each of their actions.
    reach: Vec<[usize; 2]>,
    reaches: [usize; 2],
    /// By player: which reaches of the other player the mass beside each hand
    /// is asked of, and which the equity against.
    beside: [Vec<usize>; 2],
    against: [Vec<usize>; 2],
    /// The folds, with what each player gets for the mass beside a hand.
    folds: Vec<(usize, [f64; 2])>,
    /// What is asked of a full board, by player.
    asks: [Vec<Ask>; 2],
    /// The steps before a card, with the round after it.
    deals: Vec<(usize, usize)>,
    /// Where the sums of its lines, and of those after it, start.
    at: usize,
}

/// Room for several reaches side by side.
#[derive(Default)]
struct Lanes {
    /// The other player's reaches, by hand.
    theirs: Vec<f32>,
    /// By hand, what `compare` keeps of its way up; the mass in `beside`.
    lower: Vec<f64>,
    /// By hand, the values at showdowns.
    made: Vec<f32>,
}

/// What a round is worked out in, kept for the next one.
#[derive(Default)]
struct Work {
    /// By player: a row per reach, how much of each hand it holds.
    reach: [Vec<f32>; 2],
    /// By player: a row per reach but the first, how often each hand plays the
    /// action that leads to it.
    plays: [Vec<f32>; 2],
    /// By player: a row per reach of the other player, `Solver::valid_opp_sum`
    /// and `Solver::equity`, for those that are asked.
    beside: [Vec<f64>; 2],
    equity: [Vec<f32>; 2],
    /// By player: a row per step, the counterfactual values there.
    values: [Vec<f32>; 2],
    lanes: Lanes,
    /// A row of EVs, as Browse shows them.
    shown: Vec<f64>,
    /// The sums of one card.
    sums: Vec<f64>,
}

impl Work {
    /// For the round now and those after it: three at most.
    fn new() -> [Work; 3] {
        Default::default()
    }
}

struct Walk<'a> {
    solver: &'a Solver,
    spot: &'a Spot,
    /// How many hands each player has.
    nh: [usize; 2],
    lines: Lines<2>,
    rounds: Vec<Round>,
    cats: Cats<'a, 2>,
    /// By player: the other's hand of the very same cards, which these take off
    /// twice: its number, or one past the last.
    same: [Vec<u32>; 2],
}

impl<'a> Walk<'a> {
    fn new(solver: &'a Solver) -> Self {
        let spot = &*solver.spot;
        let chips = spot.tree.config.chip_ev();
        let look = |i: u32| {
            let node = &spot.tree.nodes[i as usize];
            let children = &spot.tree.children[node.children_start as usize..];
            let pot = node.put[0] + node.put[1];
            Look {
                kind: node.kind,
                player: node.player,
                street: node.street,
                pot,
                worth: chips.then_some([pot; 2]).or_else(|| solver.pot_worth(i)),
                actions: solver.action_views(i),
                out: [false; 2],
                next: after(node.kind, node.num_children, children),
            }
        };
        let mut walk = Walk {
            solver,
            spot,
            nh: spot.hands.each_ref().map(Vec::len),
            lines: Lines::new(spot.board.len(), &look),
            rounds: Vec::new(),
            cats: Cats::new(&spot.board, &spot.hands),
            same: [0, 1].map(|p: usize| {
                let none = spot.hands[1 - p].len() as u32;
                spot.same_combo[p].iter().map(|&j| j.min(none)).collect()
            }),
        };
        walk.round(0);
        walk
    }

    /// Adds the round that starts at step `first`, then those after it. Its
    /// place in `rounds`.
    fn round(&mut self, first: usize) -> usize {
        let steps = &self.lines.steps[first..];
        let mut round = Round {
            first,
            reach: vec![[0; 2]],
            reaches: [1; 2],
            beside: Default::default(),
            against: Default::default(),
            folds: Vec::new(),
            asks: Default::default(),
            deals: Vec::new(),
            at: steps[0].sums.start,
        };
        for (k, step) in steps.iter().enumerate() {
            let Some(&reach) = round.reach.get(k) else {
                break;
            };
            let node = &self.spot.tree.nodes[step.node as usize];
            match step.kind {
                KIND_ACTION => {
                    for _ in 0..step.actions {
                        let mut reach = reach;
                        reach[step.player] = round.reaches[step.player];
                        round.reaches[step.player] += 1;
                        round.reach.push(reach);
                    }
                }
                KIND_CHANCE => round.deals.push((k, 0)),
                // (`prized` works these out)
                _ if self.spot.prize.is_some() => (),
                KIND_TERM_FOLD => {
                    let amount = |p| self.spot.fold_payoff(step.node, node, p) as f64;
                    round.folds.push((k, [amount(0), amount(1)]));
                }
                _ => {
                    for p in 0..2 {
                        let pays = self.spot.showdown_payoffs(step.node, node, p);
                        round.asks[p].push(Ask {
                            reach: reach[1 - p],
                            pays: [pays.0, pays.1, pays.2].map(f64::from),
                            step: Some(k),
                        });
                    }
                }
            }
            let decides = matches!(step.kind, KIND_ACTION | KIND_CHANCE) && step.line.is_some();
            let full = step.line.is_some_and(|line| self.lines.lines[line].full);
            for p in 0..2 {
                let other = reach[1 - p];
                if (decides || step.kind == KIND_TERM_FOLD) && !round.beside[p].contains(&other) {
                    round.beside[p].push(other);
                }
                if full && !round.against[p].contains(&other) {
                    round.against[p].push(other);
                }
            }
        }
        let river = self.spot.tree.nodes[steps[0].node as usize].street == 2;
        if river && steps[0].kind != KIND_CHANCE {
            for p in 0..2 {
                let against = &round.against[p];
                assert!(against.len() < 2, "`settle` works out one equity");
                round.asks[p].extend(against.iter().map(|&reach| Ask {
                    reach,
                    pays: [1.0, 0.0, 0.5],
                    step: None,
                }));
            }
        }
        let place = self.rounds.len();
        self.rounds.push(round);
        for d in 0..self.rounds[place].deals.len() {
            let step = &self.lines.steps[first + self.rounds[place].deals[d].0];
            self.rounds[place].deals[d].1 = self.round(step.next);
        }
        place
    }

    /// Works out round `r` where it starts at the node `root` on the cards
    /// `dealt`: both players' counterfactual values under the average
    /// strategies, which it leaves in the first rows of `values`, and the
    /// `sums` of its lines and of those after it. The first rows of `reach`
    /// say how much of each hand gets there.
    fn play(&self, r: usize, root: u32, dealt: Dealt, sums: &mut [f64], work: &mut [Work]) {
        let round = &self.rounds[r];
        let (now, later) = work.split_first_mut().expect("a round for each street");
        self.down(round, root, now);
        self.ends(round, &dealt, now);
        self.deals(round, root, dealt, sums, now, later);
        self.up(round, dealt, sums, now);
    }

    /// The steps of a round.
    fn steps(&self, round: &Round) -> &[Step] {
        &self.lines.steps[round.first..][..round.reach.len()]
    }

    /// How often each hand takes each action, and how much of it gets to each
    /// step.
    fn down(&self, round: &Round, root: u32, work: &mut Work) {
        let steps = self.steps(round);
        for p in 0..2 {
            let (n, theirs) = (self.nh[p], round.reaches[1 - p]);
            work.reach[p].resize(round.reaches[p] * n, 0.0);
            work.plays[p].resize((round.reaches[p] - 1) * n, 0.0);
            work.beside[p].resize(theirs * n, 0.0);
            work.equity[p].resize(theirs * n, 0.0);
            work.values[p].clear();
            work.values[p].resize(steps.len() * n, 0.0);
        }
        for (step, from) in steps.iter().zip(&round.reach) {
            if step.kind != KIND_ACTION {
                continue;
            }
            // the nodes of a round follow each other alike on every card
            let (idx, q) = (root + (step.node - steps[0].node), step.player);
            let (node, n) = (&self.spot.tree.nodes[idx as usize], self.nh[q]);
            assert!(
                (node.kind, node.num_children as usize) == (KIND_ACTION, step.actions),
                "the betting depends on the cards"
            );
            let first = round.reach[step.next - round.first][q];
            let plays = &mut work.plays[q][(first - 1) * n..][..step.actions * n];
            self.plays(idx, node, plays);
            let (before, after) = work.reach[q].split_at_mut(first * n);
            let here = row(before, n, from[q]);
            for (to, plays) in after.chunks_exact_mut(n).zip(plays.chunks_exact(n)) {
                for ((to, &x), &s) in to.iter_mut().zip(here).zip(plays) {
                    *to = x * s;
                }
            }
        }
    }

    /// The mass beside each hand, and the values where the hand ends in the
    /// round; on the river the equities too.
    fn ends(&self, round: &Round, dealt: &Dealt, work: &mut Work) {
        let Work {
            reach,
            beside,
            equity,
            values,
            lanes,
            ..
        } = work;
        for p in 0..2 {
            let (n, theirs) = (self.nh[p], &reach[1 - p]);
            for rows in round.beside[p].chunks(LANES) {
                let to = &mut beside[p];
                in_lanes!(rows.len(), self.beside(p, rows, theirs, to, lanes));
            }
            for &(k, pays) in &round.folds {
                let valid = row(&beside[p], n, round.reach[k][1 - p]);
                for (to, valid) in row_mut(&mut values[p], n, k).iter_mut().zip(valid) {
                    *to = (pays[p] * valid) as f32;
                }
            }
            for asks in round.asks[p].chunks(LANES) {
                let to = (&mut values[p][..], &mut equity[p][..]);
                in_lanes!(asks.len(), self.settle(p, asks, theirs, dealt, to, lanes));
            }
            if self.spot.prize.is_some() {
                self.prized(p, round, dealt, theirs, &mut values[p]);
            }
        }
    }

    /// Player `p`'s values where the hand ends with a prize for 7-2 to win: the
    /// solver's own functions add it.
    fn prized(&self, p: usize, round: &Round, dealt: &Dealt, reach: &[f32], values: &mut [f32]) {
        let spot = self.spot;
        for (k, step) in self.steps(round).iter().enumerate() {
            let (idx, node) = (step.node, &spot.tree.nodes[step.node as usize]);
            let reach = row(reach, self.nh[1 - p], round.reach[k][1 - p]);
            let to = row_mut(values, self.nh[p], k);
            match step.kind {
                KIND_TERM_FOLD => spot.fold_values(idx, node, p, reach, to),
                KIND_TERM_SHOWDOWN => spot.showdown_values(idx, node, dealt, p, reach, to),
                _ => (),
            }
        }
    }

    /// What follows on each card: the values before it, and the `sums` of the
    /// lines after it. The equities before the river go along.
    fn deals(
        &self,
        round: &Round,
        root: u32,
        dealt: Dealt,
        sums: &mut [f64],
        now: &mut Work,
        later: &mut [Work],
    ) {
        let (spot, steps, nh) = (self.spot, self.steps(round), self.nh);
        let Work {
            reach,
            equity,
            values,
            sums: part,
            ..
        } = now;
        let here = |k: usize| [0, 1].map(|p| row(&reach[p], nh[p], round.reach[k][p]));
        let cards = |k: usize| self.cards(root + (steps[k].node - steps[0].node), dealt);
        let after = |k: usize| {
            let Range { start, end } = self.lines.steps[steps[k].next].sums;
            start - round.at..end - round.at
        };
        let before_river = spot.board.len() + dealt.len as usize != 5;
        let asked: Vec<(usize, &[usize])> = (0..2)
            .filter(|_| before_river)
            .flat_map(|p| round.against[p].chunks(LANES).map(move |rows| (p, rows)))
            .collect();
        let equities = |&(p, rows): &(usize, &[usize])| -> Vec<f32> {
            in_lanes!(rows.len(), self.equities(p, rows, &reach[1 - p], dealt))
        };
        let got: Vec<Vec<f32>>;
        if dealt.len == 0 {
            // the only place that is spread over the threads: there are enough
            // cards after the lines of the first round
            let follow = |&(k, next): &(usize, usize)| {
                let one = |work: &mut [Work; 3], &(card, child): &(Card, u32)| {
                    let mut sums = vec![0f64; after(k).len()];
                    self.deal(next, child, here(k), dealt, card, &mut sums, work);
                    (work[0].values.clone(), sums)
                };
                let parts: Vec<_> = cards(k).par_iter().map_init(Work::new, one).collect();
                let mut all = (nh.map(|n| vec![0f32; n]), vec![0f64; after(k).len()]);
                for (values, sums) in &parts {
                    (0..2).for_each(|p| add(&mut all.0[p], &values[p]));
                    add(&mut all.1, sums);
                }
                all
            };
            let pooled: Vec<_>;
            (pooled, got) = rayon::join(
                || round.deals.par_iter().map(follow).collect(),
                || asked.par_iter().map(equities).collect(),
            );
            for (&(k, _), (after_all, part)) in round.deals.iter().zip(&pooled) {
                (0..2).for_each(|p| add(row_mut(&mut values[p], nh[p], k), &after_all[p]));
                add(&mut sums[after(k)], part);
            }
        } else {
            for &(k, next) in &round.deals {
                for (card, child) in cards(k) {
                    part.clear();
                    part.resize(after(k).len(), 0.0);
                    self.deal(next, child, here(k), dealt, card, part, later);
                    let after_it = &later[0].values;
                    (0..2).for_each(|p| add(row_mut(&mut values[p], nh[p], k), &after_it[p]));
                    add(&mut sums[after(k)], part);
                }
            }
            got = asked.iter().map(equities).collect();
        }
        for &(k, _) in &round.deals {
            let inv = 1.0 / (46 - spot.tree.nodes[steps[k].node as usize].street as i32) as f32;
            for p in 0..2 {
                let to = row_mut(&mut values[p], nh[p], k);
                to.iter_mut().for_each(|x| *x *= inv);
            }
        }
        for (&(p, rows), got) in asked.iter().zip(&got) {
            for (&k, got) in rows.iter().zip(got.chunks_exact(nh[p])) {
                row_mut(&mut equity[p], nh[p], k).copy_from_slice(got);
            }
        }
    }

    /// What the hands are worth at each step, and the `sums` of the round's
    /// lines.
    ///
    /// As in Browse, display EV normalizes by valid mass and subtracts the
    /// value of giving up the pot.
    fn up(&self, round: &Round, dealt: Dealt, sums: &mut [f64], work: &mut Work) {
        let nh = self.nh;
        let dealt = &dealt.cards[..dealt.len as usize];
        for (k, step) in self.steps(round).iter().enumerate().rev() {
            let (q, reach) = (step.player, round.reach[k]);
            let mut played = None;
            if step.kind == KIND_ACTION {
                let next = step.next - round.first;
                let first = round.reach[next][q] - 1;
                let plays = &work.plays[q][first * nh[q]..][..step.actions * nh[q]];
                played = Some(plays);
                for p in 0..2 {
                    let (to, from) = work.values[p].split_at_mut(next * nh[p]);
                    let to = row_mut(to, nh[p], k);
                    let from = from.chunks_exact(nh[p]).take(step.actions);
                    if p == q {
                        for (from, plays) in from.zip(plays.chunks_exact(nh[p])) {
                            for ((x, &y), &s) in to.iter_mut().zip(from).zip(plays) {
                                *x += s * y;
                            }
                        }
                    } else {
                        from.for_each(|from| add(to, from));
                    }
                }
            }
            let Some(line) = step.line.map(|line| &self.lines.lines[line]) else {
                continue;
            };
            if line.len() == 0 {
                continue;
            }
            let sums = &mut sums[line.at - round.at..][..line.len()];
            let cats = line.full.then(|| self.cats.on(dealt));
            for p in 0..2 {
                let (mine, theirs) = (reach[p], reach[1 - p]);
                let valid = row(&work.beside[p], nh[p], theirs);
                let reach = row(&work.reach[1 - p], nh[1 - p], theirs);
                let display = self.solver.display_ev(step.node, p, reach);
                let values = row(&work.values[p], nh[p], k).iter().zip(valid);
                let shown = values.enumerate();
                work.shown.clear();
                work.shown
                    .extend(shown.map(|(i, (&v, &mass))| display(v, i, mass)));
                let seat = Seat {
                    reach: row(&work.reach[p], nh[p], mine),
                    valid,
                    ev: &work.shown,
                    eq: line.full.then(|| row(&work.equity[p], nh[p], theirs)),
                    cats: cats.map(|cats| &cats[p][..]),
                    plays: played.filter(|_| p == q),
                };
                line.note(sums, p, &seat);
            }
            if line.split {
                line.split_turn(sums, &self.spot.board, dealt[0]);
            }
        }
    }

    /// `Solver::average_strategy_into`, eight hands at a time.
    fn plays(&self, idx: u32, node: &Node, plays: &mut [f32]) {
        let hands = plays.len() / node.num_children as usize;
        // (old saves have rows for a lone action too: that is always taken)
        let rows = node.num_children > 1 && node.has_data();
        let solved = rows && !self.solver.locks.contains_key(&idx);
        let at = node.data_offset as usize;
        match &self.solver.strat[node.player as usize] {
            Store::F32(kept) if solved => {
                let kept = &kept.as_slice()[at..][..plays.len()];
                let number = |x: f32| x.max(0.0) as f64;
                shares(kept, hands, plays, number, |x, all| (x / all) as f32);
            }
            Store::U16 { q, .. } if solved => {
                let kept = &q.as_slice()[at..][..plays.len()];
                shares(kept, hands, plays, f64::from, |x, all| {
                    x as f32 * (1.0 / all as f32)
                });
            }
            _ => self.solver.average_strategy_into(idx, node, plays),
        }
    }

    /// The cards that can come at a node, each with the node after it.
    fn cards(&self, node: u32, dealt: Dealt) -> Vec<(Card, u32)> {
        let tree = &self.spot.tree;
        let next = &tree.children[tree.nodes[node as usize].children_start as usize..][..52];
        let cards = (0..52u8).zip(next.iter().copied());
        cards
            .filter(|&(c, next)| next != SENTINEL && !dealt.contains(c))
            .collect()
    }

    /// Plays round `r` at the node `root` after one more `card`, which leaves
    /// this much of each player's hands.
    #[allow(clippy::too_many_arguments)]
    fn deal(
        &self,
        r: usize,
        root: u32,
        reach: [&[f32]; 2],
        dealt: Dealt,
        card: Card,
        sums: &mut [f64],
        work: &mut [Work],
    ) {
        let holding = self.spot.blocked_hands();
        for p in 0..2 {
            let to = &mut work[0].reach[p];
            to.clear();
            to.extend_from_slice(reach[p]);
            for &i in &holding[p][card as usize] {
                to[i as usize] = 0.0;
            }
        }
        self.play(r, root, dealt.push(card), sums, work);
        // a hand holding the dealt card does not exist on this runout: its
        // value here is zero (as in chance_node)
        for p in 0..2 {
            let values = &mut work[0].values[p];
            values.truncate(reach[p].len());
            for &i in &holding[p][card as usize] {
                values[i as usize] = 0.0;
            }
        }
    }

    /// `Solver::valid_opp_sum` of player `p` for some of the other's reaches.
    fn beside<const L: usize>(
        &self,
        p: usize,
        rows: &[usize],
        reach: &[f32],
        to: &mut [f64],
        lanes: &mut Lanes,
    ) {
        let [hands, theirs] = [p, 1 - p].map(|p| &self.spot.hands[p]);
        let reach = across::<L>(&mut lanes.theirs, reach, theirs.len(), rows.iter().copied());
        let (mut all, mut with) = ([0f64; L], [[0f64; L]; 64]);
        for (h, reach) in theirs.iter().zip(reach) {
            hold(&mut all, &mut with, h, reach);
        }
        let valid = blank::<L, f64>(&mut lanes.lower, hands.len());
        for ((valid, h), &same) in valid.iter_mut().zip(hands).zip(&self.same[p]) {
            *valid = beside(&all, &with, h);
            add_row(valid, &reach[same as usize].map(f64::from));
        }
        for (l, row) in rows.iter().enumerate() {
            let to = &mut to[row * hands.len()..][..hands.len()];
            to.iter_mut()
                .zip(&*valid)
                .for_each(|(to, valid)| *to = valid[l]);
        }
    }

    /// Tells `each` for every hand player `p` can hold on a full board, and for
    /// `L` reaches of the other player: how much of it the hand beats, how much
    /// beats the hand, and how much there is.
    fn compare<const L: usize>(
        &self,
        p: usize,
        dealt: &Dealt,
        reach: &[[f32; L]],
        lower: &mut [[f64; L]],
        mut each: impl FnMut(usize, &[f64; L], &[f64; L], &[f64; L]),
    ) {
        let [hands, theirs] = [p, 1 - p].map(|p| &self.spot.hands[p][..]);
        let sorted = &self.spot.river.get(dealt).sorted;
        let [mine, opps] = [p, 1 - p].map(|p| &sorted[p][..]);
        // up from the weakest hand, then down from the strongest
        let (mut all, mut with) = ([0f64; L], [[0f64; L]; 64]);
        let mut k = 0;
        for (&(strength, i), lower) in mine.iter().zip(&mut *lower) {
            while k < opps.len() && opps[k].0 < strength {
                let j = opps[k].1 as usize;
                hold(&mut all, &mut with, &theirs[j], &reach[j]);
                k += 1;
            }
            *lower = beside(&all, &with, &hands[i as usize]);
        }
        for &(_, j) in &opps[k..] {
            hold(&mut all, &mut with, &theirs[j as usize], &reach[j as usize]);
        }
        let (mut above, mut above_with) = ([0f64; L], [[0f64; L]; 64]);
        let mut k = opps.len();
        for (&(strength, i), lower) in mine.iter().zip(&*lower).rev() {
            while k > 0 && opps[k - 1].0 > strength {
                k -= 1;
                let j = opps[k].1 as usize;
                hold(&mut above, &mut above_with, &theirs[j], &reach[j]);
            }
            let (i, h) = (i as usize, &hands[i as usize]);
            let mut valid = beside(&all, &with, h);
            add_row(&mut valid, &reach[self.same[p][i] as usize].map(f64::from));
            each(i, lower, &beside(&above, &above_with, h), &valid);
        }
    }

    /// What player `p`'s hands make on a full board: `showdown_cfv` for the
    /// steps, and `Solver::equity`, which is asked once at most.
    fn settle<const L: usize>(
        &self,
        p: usize,
        asks: &[Ask],
        reach: &[f32],
        dealt: &Dealt,
        (values, equity): (&mut [f32], &mut [f32]),
        lanes: &mut Lanes,
    ) {
        let (n, theirs) = (self.nh[p], self.nh[1 - p]);
        let rows = asks.iter().map(|ask| ask.reach);
        let reach = across::<L>(&mut lanes.theirs, reach, theirs, rows);
        let lower = blank(&mut lanes.lower, n);
        let made = blank::<L, f32>(&mut lanes.made, n);
        let pays = |k: usize| std::array::from_fn(|l| asks.get(l).map_or(0.0, |a| a.pays[k]));
        let [win, lose, tie]: [[f64; L]; 3] = [pays(0), pays(1), pays(2)];
        let mut share = asks.iter().position(|ask| ask.step.is_none()).map(|l| {
            let row = &mut equity[asks[l].reach * n..][..n];
            row.fill(f32::NAN);
            (l, row)
        });
        self.compare::<L>(p, dealt, reach, lower, |i, lo, hi, valid| {
            let sum: [f64; L] = std::array::from_fn(|l| {
                win[l] * lo[l] + lose[l] * hi[l] + tie[l] * (valid[l] - lo[l] - hi[l])
            });
            made[i] = sum.map(|x| x as f32);
            if let Some((l, share)) = &mut share {
                if valid[*l] > 1e-12 {
                    share[i] = (sum[*l] / valid[*l]) as f32;
                }
            }
        });
        for (l, ask) in asks.iter().enumerate() {
            if let Some(k) = ask.step {
                let to = row_mut(values, n, k).iter_mut();
                to.zip(&*made).for_each(|(to, made)| *to = made[l]);
            }
        }
    }

    /// `Solver::equity` of player `p` against some of the other's reaches where
    /// cards are still to come, a row each.
    fn equities<const L: usize>(
        &self,
        p: usize,
        rows: &[usize],
        reach: &[f32],
        dealt: Dealt,
    ) -> Vec<f32> {
        let (spot, nh) = (self.spot, self.spot.hands[p].len());
        let (mut theirs, mut lower) = (Vec::new(), vec![[0f64; L]; nh]);
        let others = spot.hands[1 - p].len();
        let theirs = across::<L>(&mut theirs, reach, others, rows.iter().copied());
        // won, tied and all the reach a hand met, over the boards
        let mut met = vec![[[0f64; L]; 3]; nh];
        let mut board = |runout: Dealt| {
            self.compare::<L>(p, &runout, theirs, &mut lower, |i, lo, hi, valid| {
                let tied = std::array::from_fn(|l| valid[l] - lo[l] - hi[l]);
                let [win, tie, all] = &mut met[i];
                add_row(win, lo);
                add_row(tie, &tied);
                add_row(all, valid);
            });
        };
        let free = |&c: &Card| spot.board_mask & (1 << c) == 0 && !dealt.contains(c);
        if spot.board.len() + dealt.len as usize == 4 {
            (0..52).filter(free).for_each(|c| board(dealt.push(c)));
        } else {
            for t in (0..52).filter(free) {
                for r in (t + 1..52).filter(free) {
                    board(dealt.push(t).push(r));
                }
            }
        }
        let mut out = vec![f32::NAN; rows.len() * nh];
        for (l, out) in out.chunks_exact_mut(nh).enumerate() {
            for (out, [win, tie, all]) in out.iter_mut().zip(&met) {
                if all[l] > 1e-12 {
                    *out = ((win[l] + 0.5 * tie[l]) / all[l]) as f32;
                }
            }
        }
        out
    }
}

impl Solver {
    /// Line summaries for every recorded node of this solved board (see the
    /// module docs). Call `ensure_symmetric()` first so every card branch —
    /// not only the orbit representatives — carries its strategy.
    pub fn report_lines(&self) -> BTreeMap<String, LineSummary> {
        let walk = Walk::new(self);
        let mut sums = vec![0f64; walk.lines.len];
        let mut work = Work::new();
        work[0].reach = self.spot.weights.clone();
        walk.play(0, 0, Dealt::default(), &mut sums, &mut work);
        walk.lines.finish(&sums)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::card_from_str;

    fn c(s: &str) -> Card {
        card_from_str(s).unwrap()
    }
    fn made(board: &str, hand: &str) -> &'static str {
        let b: Vec<Card> = (0..board.len() / 2)
            .map(|i| c(&board[2 * i..2 * i + 2]))
            .collect();
        MADE[classify(&b, c(&hand[0..2]), c(&hand[2..4])).0 as usize]
    }
    fn draw(board: &str, hand: &str) -> &'static str {
        let b: Vec<Card> = (0..board.len() / 2)
            .map(|i| c(&board[2 * i..2 * i + 2]))
            .collect();
        DRAW[classify(&b, c(&hand[0..2]), c(&hand[2..4])).1 as usize]
    }

    fn turn(flop: &str, card: &str) -> Vec<&'static str> {
        let b: Vec<Card> = (0..flop.len() / 2)
            .map(|i| c(&flop[2 * i..2 * i + 2]))
            .collect();
        let is = turn_kinds(&b, c(card));
        TURN_KINDS
            .iter()
            .zip(is)
            .filter(|(_, on)| *on)
            .map(|(k, _)| *k)
            .collect()
    }

    #[test]
    fn turn_cards_are_named_by_what_they_do_to_the_flop() {
        assert_eq!(turn("Ks7h2d", "Ac"), ["over"]);
        assert_eq!(turn("Ks7h2d", "Kc"), ["pair_top"]);
        assert_eq!(turn("Ks7h2d", "7c"), ["pair_low"]);
        assert_eq!(turn("Ks7h2d", "4c"), ["blank"]);
        assert_eq!(turn("Ks7s2d", "4s"), ["flush"]);
        assert_eq!(turn("Ks7s2d", "As"), ["over", "flush"]);
        assert_eq!(turn("Ks7s7d", "7c"), ["pair_low"]);
        // a straight becomes possible: the card and two flop ranks in a run of five
        assert_eq!(turn("9s8h2d", "Tc"), ["over", "straight"]);
        assert_eq!(turn("9s8h2d", "6c"), ["straight"]);
        assert_eq!(turn("9s8h2d", "5c"), ["straight"]); // 5 6 7 8 9
        assert_eq!(turn("9s8h2d", "4c"), ["blank"]);
        assert_eq!(turn("Ks8h2d", "5c"), ["blank"]); // 2 to 8 is too wide
        assert_eq!(turn("Ks9h2d", "6c"), ["blank"]); // only the 9 is near
                                                     // a paired flop has one rank less to run with
        assert_eq!(turn("9s9h2d", "Tc"), ["over"]);
        // the ace plays low too
        assert_eq!(turn("As3h9d", "4c"), ["straight"]);
        assert_eq!(turn("4s3h9d", "Ac"), ["over", "straight"]);
        assert_eq!(turn("AsKh4d", "5c"), ["straight"]); // A 2 3 4 5
        assert_eq!(turn("AsKh4d", "7c"), ["blank"]);
        assert_eq!(turn("AsKh4d", "Qc"), ["straight"]);
        assert_eq!(turn("Ks7s2s", "9s"), ["flush"]); // the fourth of a suit
    }

    #[test]
    fn classifier_matches_the_js_rules() {
        assert_eq!(made("Ks7h2d", "AhAd"), "overpair");
        assert_eq!(made("Ks7h2d", "KhQd"), "top_pair");
        assert_eq!(made("Ks7h2d", "7s8s"), "second_pair");
        assert_eq!(made("Ks7h2d", "2s3s"), "third_pair");
        assert_eq!(made("Ks7h2d", "7d7c"), "set");
        assert_eq!(made("Ks7h2d", "5h5c"), "underpair");
        assert_eq!(made("Ks7h2d", "AhQd"), "ace_high");
        assert_eq!(made("Ks7h2d", "Kc7d"), "two_pair");
        assert_eq!(made("KsKh2d", "AhAd"), "overpair"); // board pair is everyone's
        assert_eq!(made("KsKh2d", "KdQc"), "trips");
        assert_eq!(made("9s8s7s", "6s5s"), "sf");
        assert_eq!(made("9s8s7d", "6h5c"), "straight");
        assert_eq!(made("Ks7s2s", "AsQs"), "flush");
        assert_eq!(made("Ks7s2s", "AsQd"), "ace_high"); // four to a flush is not a flush
        assert_eq!(draw("Ks7s2d", "AsQs"), "nut_fd");
        assert_eq!(draw("Ks7s2d", "QsJs"), "fd");
        assert_eq!(draw("Ks7h2d", "AsQs"), "bdfd2"); // two hole spades + Ks
        assert_eq!(draw("Ks7s2d", "AsQc"), "bdfd1"); // one hole spade + two on board
        assert_eq!(draw("Ks7h2d", "AsQc"), "no_draw");
        assert_eq!(draw("Js7h2d", "9c8d"), "gutshot"); // only a T fills J-7
        assert_eq!(draw("Js7h2d", "Tc9d"), "gutshot"); // only an 8
        assert_eq!(draw("9s7h2d", "8cTd"), "oesd"); // 6 or J
        assert_eq!(draw("Js7s2d", "Ts9s"), "combo");
    }
}
