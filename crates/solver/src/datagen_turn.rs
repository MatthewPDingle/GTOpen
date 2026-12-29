//! Turn values: what every hand is worth at the start of a turn.
//!
//! This is the training data for a value net that lets a flop be solved on
//! its own: the solver plays out the flop's betting exactly and asks the net
//! what each hand is worth once the turn card is dealt, instead of solving
//! every turn and river below it. Every example here is one exact solve of
//! such a turn spot (turn and river betting, all rivers): four board cards,
//! both players' weights for each of the 1,326 hands, a pot, a stack, a rake
//! and who has the lead go in; each hand's value for both players comes out.
//!
//! Hands are kept one by one, not as the 169 preflop classes of
//! [`crate::datagen`]: by the turn a range depends on the board (A♠5♠ and
//! A♥5♥ of one class have parted company on a two-spade flop).
//!
//! The ranges come from two sources ([`crate::datagen_mix::TurnPlan`]):
//! - `random`: ranges of many shapes that know the board, some split at
//!   random over the hands in order of strength (as DeepStack made them),
//!   some a preflop range thinned out the way betting thins it. No flop is
//!   solved, so any computer can make these.
//! - `reached`: the ranges players really hold there. A flop spot of the
//!   pool is solved for a random number of rounds, and the ranges are read
//!   off at the end of a few of its lines on a few turn cards. A net is asked
//!   about half-finished strategies while a solve runs, so the flop solve is
//!   often stopped early on purpose.
//!
//! Either way the turn spot is then solved on its own. The values a flop
//! solve holds for a line are not used: they are poor where the line is
//! hardly ever taken, and a separate turn solve is quick and exact.
//!
//! A hand that a range does not hold gets the smallest weight there is
//! ([`UNIT`]), so the solve prices it too: a net that only ever saw the
//! hands inside a range prices the others badly, and a flop solve asks about
//! all of them.
//!
//! Examples are fully determined by (mix, job, index, cap), like the flop
//! examples, except that a reached range carries the rounding of the machine
//! that solved the flop; a check solves a flop again and compares the ranges
//! with a tolerance ([`range_distance`]).

use serde::{Deserialize, Serialize};

use crate::{
    cards::{
        card_mask, card_to_string, cards_to_string, combo_from_index, combo_index, combo_to_string,
        parse_cards, rank, suit, Card, NUM_COMBOS,
    },
    datagen::{self, attempt_seed, ExampleInputs, Rng, CHIPS_PER_BB, MIX_SEED_VERSION},
    datagen_mix::{Book, TurnPlan},
    evaluator::evaluate7,
    preflop::equity::class_index,
    tree::{Action, Tree, TreeBuilder, TreeConfig, KIND_ACTION, KIND_CHANCE},
    PathStep, Solver, SpotConfig,
};

/// Format name written in the header of a turn job file.
pub const FORMAT_TURN: &str = "gtopen-turn-values";
/// Version of the file layout.
pub const FORMAT_TURN_VERSION: u32 = 1;
/// Name of the fixed bet menu: the turn and the river of the pool's flop
/// menu `lean-v2` (see [`turn_tree`]).
pub const MENU_TURN: &str = "lean-turn-v1";
/// The first generator that solves turn mixes.
pub const TURN_GENERATOR: u32 = 8;
/// Default examples per turn job. A turn solve takes about a second, so a
/// job of flop size would be over in a minute or two and the dataset would
/// fill with small files.
pub const DEFAULT_PER_JOB_TURN: u32 = 500;
/// Accuracy a turn spot is solved to, in % of the pot. The values of single
/// hands move by about twice this between two solves, which is well under
/// what a net misses them by.
pub const TARGET_TURN: f64 = 0.2;
/// The weight of a range's most played hand, in units of [`UNIT`].
pub const FULL: u16 = 10_000;
/// The smallest weight, one ten-thousandth of the largest: what a hand gets
/// that its range does not hold.
pub const UNIT: f64 = 1.0 / FULL as f64;

/// Index of the flop spot of deal `d` within a job (`DEAL_INDEX + d`), far
/// above the index of any example.
const DEAL_INDEX: u32 = 1 << 30;
const DEAL_SALT: u64 = 0x7E12_DEA1_0F10_9551;
const SPOT_SALT: u64 = 0x7E12_5B07_0A57_0B17;
/// Least of the pot that is still behind on a random turn.
const MIN_SPR: f64 = 0.05;
/// Largest number of times the flop pot a random turn pot is.
const MAX_GROWTH: f64 = 8.0;

// ------------------------------------------------------------- packing ----

/// Numbers kept as base64 text: 1,326 of them take a third of the room they
/// take written out, and any language reads them back in one call (numpy:
/// `np.frombuffer(base64.b64decode(text), "<u2")`).
mod packed {
    use serde::{de::Error, Deserialize, Deserializer, Serializer};

    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn encode(data: &[u8]) -> String {
        let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
        for chunk in data.chunks(3) {
            let n = chunk
                .iter()
                .chain([0u8, 0].iter())
                .take(3)
                .fold(0u32, |n, &b| n << 8 | b as u32);
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(ABC[(n >> (18 - 6 * i)) as usize & 63] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    pub fn decode(text: &str) -> Option<Vec<u8>> {
        let t = text.as_bytes();
        if !t.len().is_multiple_of(4) {
            return None;
        }
        let mut out = Vec::with_capacity(t.len() / 4 * 3);
        for (c, chunk) in t.chunks(4).enumerate() {
            let last = (c + 1) * 4 == t.len();
            let pad = chunk.iter().rev().take_while(|&&b| b == b'=').count();
            if pad > 2 || (pad > 0 && !last) {
                return None;
            }
            let mut n = 0u32;
            for &b in &chunk[..4 - pad] {
                n = n << 6 | ABC.iter().position(|&a| a == b)? as u32;
            }
            n <<= 6 * pad;
            out.extend_from_slice(&n.to_be_bytes()[1..4 - pad]);
        }
        Some(out)
    }

    /// Two lists of little-endian 16-bit numbers, one per player.
    pub trait Word: Copy {
        fn to(self) -> [u8; 2];
        fn from(b: [u8; 2]) -> Self;
    }
    impl Word for u16 {
        fn to(self) -> [u8; 2] {
            self.to_le_bytes()
        }
        fn from(b: [u8; 2]) -> Self {
            u16::from_le_bytes(b)
        }
    }
    impl Word for i16 {
        fn to(self) -> [u8; 2] {
            self.to_le_bytes()
        }
        fn from(b: [u8; 2]) -> Self {
            i16::from_le_bytes(b)
        }
    }

    pub fn serialize<S: Serializer, W: Word>(v: &[Vec<W>; 2], s: S) -> Result<S::Ok, S::Error> {
        let text = |v: &Vec<W>| encode(&v.iter().flat_map(|w| w.to()).collect::<Vec<u8>>());
        s.collect_seq([text(&v[0]), text(&v[1])])
    }

    pub fn deserialize<'de, D: Deserializer<'de>, W: Word>(d: D) -> Result<[Vec<W>; 2], D::Error> {
        let [a, b] = <[String; 2]>::deserialize(d)?;
        let list = |t: &str| -> Result<Vec<W>, D::Error> {
            let bytes = decode(t).ok_or_else(|| D::Error::custom("not base64"))?;
            if bytes.len() != 2 * super::NUM_COMBOS {
                return Err(D::Error::custom(format!(
                    "{} bytes, not 2 for each of the {} hands",
                    bytes.len(),
                    super::NUM_COMBOS
                )));
            }
            Ok(bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&b| W::from(b))
                .collect())
        };
        Ok([list(&a)?, list(&b)?])
    }
}

// -------------------------------------------------------------- inputs ----

/// Where a reached range comes from: the flop spot that was solved, and the
/// line that led to the turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlopSource {
    pub pot_bb: f64,
    pub stack_bb: f64,
    /// Draws rejected before this one (`datagen::ExampleInputs::attempt`).
    pub attempt: u32,
    /// Estimated GPU memory of the flop's tree (`datagen::estimated_vram_bytes`).
    pub tree_bytes: u64,
    /// The flop's betting, a letter an action (x check, b bet, c call, r raise): "xbc".
    pub line: String,
    /// Rounds the flop solve was run for.
    pub rounds: u32,
}

/// Everything that determines one turn solve.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnInputs {
    pub job: u64,
    pub index: u32,
    /// The flop and the turn card, in that order.
    pub board: String,
    /// "random" or "reached".
    pub source: String,
    /// limped, srp, 3bet or 4bet: the pot the flop was played in.
    pub pot_type: String,
    /// The pot at the start of the turn.
    pub pot_bb: f64,
    /// Chips behind at the start of the turn.
    pub stack_bb: f64,
    /// Rake as a fraction of the pot (0.05 = 5%).
    pub rake_pct: f64,
    pub rake_cap_bb: f64,
    /// Whether the first player may bet the turn. With the pool's menu they
    /// check to a player who made the flop's last bet or raise, so this is
    /// false after such a flop and true after one that was checked through
    /// or that the first player bet last.
    pub lead: bool,
    /// The preflop ranges the spot started from, when they come from a
    /// published list ("LIST/ID"); absent when they were random.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub situation: Option<String>,
    /// The flop solve behind a reached range; absent on a random one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flop: Option<FlopSource>,
    /// Weight of each hand (`cards::combo_index`), 0 = first to act, 1 =
    /// last, in ten-thousandths of the range's largest: 1 to [`FULL`], and 0
    /// for the hands that hold a board card.
    #[serde(with = "packed")]
    pub range: [Vec<u16>; 2],
}

/// The bet menu of a turn spot: exactly the turn and the river below a flop
/// line in the pool's flop menu (75% bets, raises to 60% of the pot, a bet
/// and two raises a street at most, all-in when a bet commits 85% of a
/// stack). `lead`: see [`TurnInputs::lead`].
pub fn turn_tree(
    pot_bb: f64,
    stack_bb: f64,
    rake_pct: f64,
    rake_cap_bb: f64,
    lead: bool,
) -> TreeConfig {
    let mut t = datagen::menu_tree(pot_bb, stack_bb, rake_pct, rake_cap_bb);
    if !lead {
        // the first player's turn bets are only ever read at the start of the turn
        t.oop[1].bet.clear();
    }
    t
}

/// One range as text for a solve: every hand by name with its weight.
fn weights_text(w: &[u16]) -> String {
    let mut out = String::with_capacity(NUM_COMBOS * 12);
    for (i, &x) in w.iter().enumerate() {
        if x == 0 {
            continue;
        }
        let (c1, c2) = combo_from_index(i);
        if !out.is_empty() {
            out.push(',');
        }
        out.push_str(&format!(
            "{}:{}.{:04}",
            combo_to_string(c1, c2),
            x / FULL,
            x % FULL
        ));
    }
    out
}

impl TurnInputs {
    pub fn spot_config(&self) -> SpotConfig {
        SpotConfig {
            board: self.board.clone(),
            range_oop: weights_text(&self.range[0]),
            range_ip: weights_text(&self.range[1]),
            tree: turn_tree(
                self.pot_bb,
                self.stack_bb,
                self.rake_pct,
                self.rake_cap_bb,
                self.lead,
            ),
        }
    }
}

/// Weights as the file holds them: the largest becomes [`FULL`], every other
/// hand its share of it and at least one unit, a hand that holds a board card
/// 0. None when no hand has any weight.
fn pack_weights(w: &[f64], board: u64) -> Option<Vec<u16>> {
    let live = |i: usize| {
        let (c1, c2) = combo_from_index(i);
        (card_mask(c1) | card_mask(c2)) & board == 0
    };
    let top = (0..NUM_COMBOS)
        .filter(|&i| live(i))
        .map(|i| w[i])
        .fold(0.0, f64::max);
    if !(top.is_finite() && top > 0.0) {
        return None;
    }
    Some(
        (0..NUM_COMBOS)
            .map(|i| {
                if live(i) {
                    ((w[i] / top * FULL as f64).round() as u16).clamp(1, FULL)
                } else {
                    0
                }
            })
            .collect(),
    )
}

fn round4(x: f64) -> f64 {
    (x * 10_000.0).round() / 10_000.0
}

// ------------------------------------------------------- random ranges ----

/// Each hand's strength on a four-card board: the share of other hands it
/// beats at showdown (ties count half), on average over the rivers. 0 for a
/// hand that holds a board card. This only orders hands for making random
/// ranges, so two hands that share a card are compared all the same.
pub fn board_strength(board: &[Card]) -> Vec<f64> {
    let dead = board.iter().fold(0u64, |m, &c| m | card_mask(c));
    let mut sum = vec![0f64; NUM_COMBOS];
    let mut rivers = vec![0u32; NUM_COMBOS];
    let mut seven = [0 as Card; 7];
    seven[..4].copy_from_slice(board);
    for river in 0..52 as Card {
        if card_mask(river) & dead != 0 {
            continue;
        }
        seven[4] = river;
        let gone = dead | card_mask(river);
        let mut hands: Vec<(u32, usize)> = Vec::with_capacity(1081);
        for i in 0..NUM_COMBOS {
            let (c1, c2) = combo_from_index(i);
            if (card_mask(c1) | card_mask(c2)) & gone != 0 {
                continue;
            }
            seven[5] = c1;
            seven[6] = c2;
            hands.push((evaluate7(&seven), i));
        }
        hands.sort_unstable();
        let n = hands.len() as f64;
        let mut a = 0;
        while a < hands.len() {
            let mut b = a;
            while b < hands.len() && hands[b].0 == hands[a].0 {
                b += 1;
            }
            let beats = (a + b) as f64 / 2.0 / n;
            for h in &hands[a..b] {
                sum[h.1] += beats;
                rivers[h.1] += 1;
            }
            a = b;
        }
    }
    sum.iter()
        .zip(&rivers)
        .map(|(s, &n)| if n > 0 { s / n as f64 } else { 0.0 })
        .collect()
}

/// What [`turn_strength`] tells about a hand.
pub const STRENGTHS: usize = 8;
/// The points of a hand's rivers, worst first, at which its river share is told.
const RIVER_POINTS: [f64; 5] = [0.1, 0.3, 0.5, 0.7, 0.9];

/// Hands of a full or four-card board in order of strength, weakest first,
/// as (value, hand). `hands`: every hand's two cards.
fn ranked(board: &[Card], dead: u64, hands: &[(Card, Card)]) -> Vec<(u32, usize)> {
    let mut cards = [0 as Card; 7];
    let n = board.len();
    cards[..n].copy_from_slice(board);
    let mut out: Vec<(u32, usize)> = Vec::with_capacity(1128);
    for (i, &(c1, c2)) in hands.iter().enumerate() {
        if (card_mask(c1) | card_mask(c2)) & dead == 0 {
            cards[n] = c1;
            cards[n + 1] = c2;
            out.push((evaluate7(&cards[..n + 2]), i));
        }
    }
    out.sort_unstable();
    out
}

/// For each hand of `ranked`: the weight it beats (ties count half) and the
/// weight it can meet, among the other player's hands that share no card
/// with it.
fn beats(
    ranked: &[(u32, usize)],
    hands: &[(Card, Card)],
    other: &[f64],
    mut each: impl FnMut(usize, f64, f64),
) {
    let cards = |i: usize| (hands[i].0 as usize, hands[i].1 as usize);
    let (mut all, mut by_card) = (0f64, [0f64; 52]);
    for &(_, i) in ranked {
        let (c1, c2) = cards(i);
        all += other[i];
        by_card[c1] += other[i];
        by_card[c2] += other[i];
    }
    let (mut below, mut below_card) = (0f64, [0f64; 52]);
    let mut a = 0;
    while a < ranked.len() {
        let b = a + ranked[a..]
            .iter()
            .take_while(|h| h.0 == ranked[a].0)
            .count();
        // the level itself goes in by half before its hands are read, and by half after
        for half in 0..2 {
            for &(_, i) in &ranked[a..b] {
                let (c1, c2) = cards(i);
                let w = other[i] / 2.0;
                below += w;
                below_card[c1] += w;
                below_card[c2] += w;
            }
            if half == 0 {
                for &(_, i) in &ranked[a..b] {
                    let (c1, c2) = cards(i);
                    let win = below - below_card[c1] - below_card[c2] + other[i] / 2.0;
                    let met = all - by_card[c1] - by_card[c2] + other[i];
                    each(i, win.max(0.0), met.max(0.0));
                }
            }
        }
        a = b;
    }
}

/// How each player's hands stand against the other's range on a four-card
/// board, with nothing solved. This is what the turn net reads beside the
/// ranges (tools/turnnet). Per hand, all between 0 and 1:
/// - 0: its showdown equity, over every river;
/// - 1: the share of the other range it is ahead of now;
/// - 2 to 6: its share on a river, at the 10%, 30%, 50%, 70% and 90% point
///   of its rivers from worst to best (a draw spreads, a made hand does not);
/// - 7: the share of its own range with less equity, ties by half.
///
/// All 0 for a hand that holds a board card.
pub fn turn_strength(board: &[Card], range: &[Vec<u16>; 2]) -> [Vec<[f32; STRENGTHS]>; 2] {
    let dead = board.iter().fold(0u64, |m, &c| m | card_mask(c));
    let weight = [0, 1].map(|p: usize| range[p].iter().map(|&w| w as f64).collect::<Vec<_>>());
    let share = |win: f64, met: f64| if met > 0.0 { win / met } else { 0.5 };
    let mut out = [0, 1].map(|_| vec![[0f32; STRENGTHS]; NUM_COMBOS]);
    let hands: Vec<(Card, Card)> = (0..NUM_COMBOS).map(combo_from_index).collect();
    let now = ranked(board, dead, &hands);
    let mut sums = vec![[(0f64, 0f64); 2]; NUM_COMBOS];
    let mut rivers: Vec<[Vec<f32>; 2]> = vec![[Vec::new(), Vec::new()]; NUM_COMBOS];
    for p in 0..2 {
        beats(&now, &hands, &weight[1 - p], |i, win, met| {
            out[p][i][1] = share(win, met) as f32;
        });
    }
    let mut five = [0 as Card; 5];
    five[..4].copy_from_slice(board);
    for river in 0..52 as Card {
        if card_mask(river) & dead != 0 {
            continue;
        }
        five[4] = river;
        let then = ranked(&five, dead | card_mask(river), &hands);
        for p in 0..2 {
            beats(&then, &hands, &weight[1 - p], |i, win, met| {
                sums[i][p].0 += win;
                sums[i][p].1 += met;
                rivers[i][p].push(share(win, met) as f32);
            });
        }
    }
    for p in 0..2 {
        let mut order: Vec<usize> = now.iter().map(|h| h.1).collect();
        for &i in &order {
            let (win, met) = sums[i][p];
            out[p][i][0] = share(win, met) as f32;
            let r = &mut rivers[i][p];
            r.sort_by(f32::total_cmp);
            for (k, at) in RIVER_POINTS.iter().enumerate() {
                out[p][i][2 + k] = r[((r.len() - 1) as f64 * at).round() as usize];
            }
        }
        order.sort_by(|&a, &b| out[p][a][0].total_cmp(&out[p][b][0]).then(a.cmp(&b)));
        let all: f64 = order.iter().map(|&i| weight[p][i]).sum();
        let mut below = 0.0;
        let mut a = 0;
        while a < order.len() {
            let level = out[p][order[a]][0];
            let b = a + order[a..]
                .iter()
                .take_while(|&&i| out[p][i][0] == level)
                .count();
            let same: f64 = order[a..b].iter().map(|&i| weight[p][i]).sum();
            for &i in &order[a..b] {
                out[p][i][7] = share(below + same / 2.0, all) as f32;
            }
            below += same;
            a = b;
        }
    }
    out
}

/// The hands that fit the board, strongest first, with noise on the strengths.
fn noisy_order(rng: &mut Rng, strength: &[f64], board: u64, noise: f64) -> Vec<usize> {
    let mut scored: Vec<(f64, usize)> = Vec::with_capacity(1128);
    for (i, s) in strength.iter().enumerate() {
        let (c1, c2) = combo_from_index(i);
        if (card_mask(c1) | card_mask(c2)) & board == 0 {
            scored.push((s + noise * rng.normal(), i));
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|x| x.1).collect()
}

/// A weight that falls from 1 to 0 around place `at` of an order (0 = its
/// strongest hand, 1 = its weakest), over a stretch `edge` wide.
fn step(place: f64, at: f64, edge: f64) -> f64 {
    (0.5 - (place - at) / edge.max(1e-6)).clamp(0.0, 1.0)
}

/// Multiply a range by what a round of betting leaves of it: the hands that
/// carry on, a range without its best hands, or good hands and bluffs.
fn thin_out(rng: &mut Rng, w: &mut [f64], strength: &[f64], board: u64) {
    let noise = rng.range(0.0, 0.15);
    let order = noisy_order(rng, strength, board, noise);
    let n = order.len() as f64;
    let kind = rng.f64();
    let edge = rng.range(0.02, 0.4);
    // a hand that should be gone is often still there now and then
    let left = rng.range(0.0, 0.25);
    let (top, low, high, size) = (
        rng.range(0.1, 0.9),
        rng.range(0.3, 0.8),
        rng.range(0.03, 0.35),
        rng.range(0.2, 1.0),
    );
    for (r, &i) in order.iter().enumerate() {
        let x = (r as f64 + 0.5) / n;
        let keep = if kind < 0.5 {
            step(x, top, edge) // the better part goes on
        } else if kind < 0.75 {
            1.0 - size * step(x, high, edge) // most of the best hands went another way
        } else {
            // good hands and some of the weaker ones
            step(x, high, edge * 0.5)
                .max(size * (step(x, low + 0.2, edge * 0.5) - step(x, low, edge * 0.5)))
        };
        w[i] *= left + (1.0 - left) * keep;
    }
}

/// Split a weight over hands in order of strength, half and half again, each
/// half getting a random share (DeepStack's way). `spread` 1 makes jagged
/// ranges, a small one smooth ones.
fn split(rng: &mut Rng, order: &[usize], mass: f64, spread: f64, out: &mut [f64]) {
    if order.len() == 1 {
        out[order[0]] = mass;
        return;
    }
    let mid = order.len() / 2;
    let u = 0.5 + (rng.f64() - 0.5) * spread;
    split(rng, &order[..mid], mass * u, spread, out);
    split(rng, &order[mid..], mass * (1.0 - u), spread, out);
}

/// A random range for a turn board: a third are split over the hands by
/// strength, the others are the preflop range `start` (169 classes) thinned
/// out once or twice.
fn random_range(rng: &mut Rng, start: &[f32], strength: &[f64], board: u64) -> Vec<u16> {
    let mut w = vec![0f64; NUM_COMBOS];
    if rng.f64() < 1.0 / 3.0 {
        let noise = rng.range(0.0, 0.15);
        let order = noisy_order(rng, strength, board, noise);
        let spread = rng.range(0.15, 1.0);
        split(rng, &order, 1.0, spread, &mut w);
    } else {
        for (i, x) in w.iter_mut().enumerate() {
            *x = start[class_of(i)] as f64;
        }
        for _ in 0..1 + rng.below(2) {
            thin_out(rng, &mut w, strength, board);
        }
    }
    // a preflop range the board blocks completely: every hand alike
    pack_weights(&w, board).unwrap_or_else(|| {
        pack_weights(&vec![1.0; NUM_COMBOS], board).expect("some hand fits every board")
    })
}

/// The preflop class of a hand.
fn class_of(combo: usize) -> usize {
    let (c1, c2) = combo_from_index(combo);
    let (r1, r2) = (rank(c1), rank(c2));
    class_index(r1.max(r2), r1.min(r2), suit(c1) == suit(c2))
}

/// A card that is not on the board.
fn deal_card(rng: &mut Rng, board: u64) -> Card {
    loop {
        let c = rng.below(52) as Card;
        if card_mask(c) & board == 0 {
            return c;
        }
    }
}

// ------------------------------------------------------------- drawing ----

/// One line of the flop's betting that reaches a turn with chips behind.
#[derive(Debug, Clone, PartialEq)]
pub struct FlopLine {
    /// Index of the action taken at each decision.
    pub actions: Vec<usize>,
    /// A letter an action: x check, b bet, c call, r raise.
    pub text: String,
    /// The pot at the turn, and what each player has left, in bb.
    pub pot_bb: f64,
    pub stack_bb: f64,
    /// Whether the first player may bet the turn ([`TurnInputs::lead`]).
    pub lead: bool,
}

/// Every line of a flop tree that reaches a turn with chips behind. The one
/// that is checked through always does, so there is at least one.
pub fn flop_lines(tree: &Tree) -> Vec<FlopLine> {
    fn walk(
        tree: &Tree,
        at: u32,
        actions: &mut Vec<usize>,
        text: &mut String,
        last: Option<u8>,
        out: &mut Vec<FlopLine>,
    ) {
        let node = &tree.nodes[at as usize];
        if node.kind == KIND_CHANCE {
            let stack =
                tree.config.effective_stack - (node.put[0] - tree.config.starting_pot / 2.0);
            if stack > 1e-6 {
                out.push(FlopLine {
                    actions: actions.clone(),
                    text: text.clone(),
                    pot_bb: round4((node.put[0] + node.put[1]) / CHIPS_PER_BB),
                    stack_bb: round4(stack / CHIPS_PER_BB),
                    lead: last != Some(1),
                });
            }
            return;
        }
        if node.kind != KIND_ACTION {
            return;
        }
        for a in 0..node.num_children as usize {
            let (letter, last) = match tree.actions[node.actions_start as usize + a] {
                Action::Fold => continue,
                Action::Check => ('x', last),
                Action::Call(_) => ('c', last),
                Action::Bet(_) => ('b', Some(node.player)),
                Action::Raise(_) => ('r', Some(node.player)),
            };
            actions.push(a);
            text.push(letter);
            walk(
                tree,
                tree.children[node.children_start as usize + a],
                actions,
                text,
                last,
                out,
            );
            actions.pop();
            text.pop();
        }
    }
    let mut out = Vec::new();
    walk(tree, 0, &mut Vec::new(), &mut String::new(), None, &mut out);
    out.retain(|l| l.stack_bb > 0.0);
    out
}

/// What a deal of a turn job is made of.
#[derive(Debug, Clone)]
pub enum Deal {
    /// Turn spots with random ranges, ready to solve.
    Random(Vec<TurnInputs>),
    /// Turn spots of one flop. Their ranges are still empty: they are read
    /// off a solve of `flop` run for `rounds` rounds ([`fill_ranges`]).
    Reached {
        flop: Box<ExampleInputs>,
        rounds: u32,
        /// Each spot with the actions that lead to it.
        spots: Vec<(TurnInputs, Vec<usize>)>,
    },
}

impl Book {
    /// Deal `d` of turn job `job` under mix `mix_id`: `spots` examples, the
    /// ones with index `d * spots` on. Fully determined by the mix, its
    /// lists and (job, d, cap); a flop that is to be solved is one whose
    /// tree fits `cap_gb`.
    pub fn turn_deal(
        &self,
        mix_id: u32,
        job: u64,
        d: u32,
        cap_gb: Option<f64>,
    ) -> Result<Deal, String> {
        let plan = self
            .mixes
            .get(&mix_id)
            .ok_or_else(|| format!("mix {mix_id} is not known"))?
            .turn
            .clone()
            .ok_or_else(|| format!("mix {mix_id} is not a turn mix"))?;
        let mut rng = Rng::new(attempt_seed(MIX_SEED_VERSION, job, DEAL_INDEX + d, 0) ^ DEAL_SALT);
        let first = d * plan.spots;
        if rng.f64() >= plan.reached {
            return (first..first + plan.spots)
                .map(|index| self.random_turn(mix_id, job, index))
                .collect::<Result<_, _>>()
                .map(Deal::Random);
        }
        let (flop, tree_bytes) = self.flop_of_mix(mix_id, job, DEAL_INDEX + d, cap_gb)?;
        let spots = reached_spots(&mut rng, &plan, job, first, &flop, tree_bytes)?;
        let rounds = spots[0].0.flop.as_ref().expect("a reached spot").rounds;
        Ok(Deal::Reached {
            flop: Box::new(flop),
            rounds,
            spots,
        })
    }

    /// A turn spot with random ranges: a flop spot of the mix, its pot grown
    /// by some flop betting, a turn card, and two ranges that know the board.
    fn random_turn(&self, mix_id: u32, job: u64, index: u32) -> Result<TurnInputs, String> {
        let flop = self.flop_of_mix_any_size(mix_id, job, index)?;
        let mut rng = Rng::new(attempt_seed(MIX_SEED_VERSION, job, index, 0) ^ SPOT_SALT);
        let mut cards = parse_cards(&flop.board)?;
        let mut board = cards.iter().fold(0u64, |m, &c| m | card_mask(c));
        let turn = deal_card(&mut rng, board);
        cards.push(turn);
        board |= card_mask(turn);
        // The pot after the flop: as it was (checked through), or grown by bets that were called,
        // with something left behind.
        let most = (flop.pot_bb + 2.0 * flop.stack_bb) / flop.pot_bb / (1.0 + 2.0 * MIN_SPR);
        let checked = rng.f64() < 0.25;
        let growth = if checked || most <= 1.2 {
            1.0
        } else {
            rng.log_range(1.2, most.min(MAX_GROWTH))
        };
        let pot_bb = datagen::round2(flop.pot_bb * growth);
        let stack_bb = datagen::round2(flop.stack_bb - (pot_bb - flop.pot_bb) / 2.0).max(0.01);
        let lead = growth == 1.0 || rng.f64() < 0.5;
        let strength = board_strength(&cards);
        let range = [0, 1].map(|p| random_range(&mut rng, &flop.range[p], &strength, board));
        Ok(TurnInputs {
            job,
            index,
            board: cards_to_string(&cards),
            source: "random".into(),
            pot_type: flop.pot_type,
            pot_bb,
            stack_bb,
            rake_pct: flop.rake_pct,
            rake_cap_bb: flop.rake_cap_bb,
            lead,
            situation: flop.situation,
            flop: None,
            range,
        })
    }
}

/// The turn spots to read off a solve of `flop`: each a line and a turn card,
/// no two alike. Lines with a raise in them come up half as often per raise,
/// whatever the solve will say about how often they are taken: a net is asked
/// about all of them in every round.
fn reached_spots(
    rng: &mut Rng,
    plan: &TurnPlan,
    job: u64,
    first: u32,
    flop: &ExampleInputs,
    tree_bytes: u64,
) -> Result<Vec<(TurnInputs, Vec<usize>)>, String> {
    let cards = parse_cards(&flop.board)?;
    let board = cards.iter().fold(0u64, |m, &c| m | card_mask(c));
    let config = datagen::menu_tree(flop.pot_bb, flop.stack_bb, flop.rake_pct, flop.rake_cap_bb);
    let lines = flop_lines(&flop_betting(&config, &cards)?);
    let chance: Vec<f64> = lines
        .iter()
        .map(|l| 0.5f64.powi(l.text.matches('r').count() as i32))
        .collect();
    let total: f64 = chance.iter().sum();
    let (lo, hi) = (plan.rounds[0] as f64, plan.rounds[1] as f64 + 1.0);
    let rounds = (rng.log_range(lo, hi) as u32).clamp(plan.rounds[0], plan.rounds[1]);
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::with_capacity(plan.spots as usize);
    while out.len() < plan.spots as usize {
        let mut x = rng.f64() * total;
        let mut l = 0;
        while l + 1 < lines.len() && x >= chance[l] {
            x -= chance[l];
            l += 1;
        }
        let turn = deal_card(rng, board);
        // the checked-through line alone has 49 turn cards, and a deal has fewer spots than that
        if !seen.insert((l, turn)) {
            continue;
        }
        let line = &lines[l];
        let mut four = cards.clone();
        four.push(turn);
        out.push((
            TurnInputs {
                job,
                index: first + out.len() as u32,
                board: cards_to_string(&four),
                source: "reached".into(),
                pot_type: flop.pot_type.clone(),
                pot_bb: line.pot_bb,
                stack_bb: line.stack_bb,
                rake_pct: flop.rake_pct,
                rake_cap_bb: flop.rake_cap_bb,
                lead: line.lead,
                situation: flop.situation.clone(),
                flop: Some(FlopSource {
                    pot_bb: flop.pot_bb,
                    stack_bb: flop.stack_bb,
                    attempt: flop.attempt,
                    tree_bytes,
                    line: line.text.clone(),
                    rounds,
                }),
                range: [Vec::new(), Vec::new()],
            },
            line.actions.clone(),
        ));
    }
    Ok(out)
}

/// A flop tree whose turns and rivers hold no bets: all that is needed to
/// list the flop's lines, in a hundredth of the time of the whole tree.
fn flop_betting(config: &TreeConfig, board: &[Card]) -> Result<Tree, String> {
    let mut c = config.clone();
    for street in 1..3 {
        c.oop[street] = Default::default();
        c.ip[street] = Default::default();
    }
    TreeBuilder::build(&c, board, [1, 1])
}

/// Read a reached spot's ranges off the flop solve `solver`, after the
/// flop `actions` and the spot's own turn card. A player whose hands never
/// take the line at all (a strategy can put an exact zero on an action) keeps
/// the range they had on the flop.
pub fn fill_ranges(
    spot: &mut TurnInputs,
    actions: &[usize],
    solver: &Solver,
) -> Result<(), String> {
    let cards = parse_cards(&spot.board)?;
    let board = cards.iter().fold(0u64, |m, &c| m | card_mask(c));
    let mut path: Vec<PathStep> = actions
        .iter()
        .map(|&index| PathStep::Action { index })
        .collect();
    path.push(PathStep::Card {
        card: card_to_string(cards[3]),
    });
    let walk = solver.walk_path(&path)?;
    for p in 0..2 {
        let spread = |w: &[f32]| {
            let mut all = vec![0f64; NUM_COMBOS];
            for (h, &x) in solver.spot.hands[p].iter().zip(w) {
                all[combo_index(h.c1, h.c2)] = x as f64;
            }
            pack_weights(&all, board)
        };
        spot.range[p] = spread(&walk.reach[p])
            .or_else(|| spread(&solver.spot.weights[p]))
            .ok_or("a range has no hand left on this turn")?;
    }
    Ok(())
}

/// How far apart two ranges are: the share of the weight that would have to
/// move to turn one into the other (0 = the same mix of hands, 1 = none in common).
pub fn range_distance(a: &[u16], b: &[u16]) -> f64 {
    let sum = |v: &[u16]| v.iter().map(|&x| x as f64).sum::<f64>().max(1.0);
    let (sa, sb) = (sum(a), sum(b));
    a.iter()
        .zip(b)
        .map(|(&x, &y)| (x as f64 / sa - y as f64 / sb).abs())
        .sum::<f64>()
        / 2.0
}

// ------------------------------------------------------------- outputs ----

/// What a hand that holds a board card has in the place of a value.
pub const NO_VALUE: i16 = i16::MIN;

/// Each hand's value for both players.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnValues {
    /// Value of each hand as `value / 32767 * scale[player]`, a fraction of
    /// the pot at the start of the turn (pot-share convention: what a hand
    /// ends up with of the pot, later bets included, so the two ranges'
    /// averages add up to 1 minus the rake).
    #[serde(with = "packed")]
    pub value: [Vec<i16>; 2],
    pub scale: [f64; 2],
}

impl TurnValues {
    /// Player `p`'s value for a hand (None: the hand holds a board card).
    pub fn get(&self, p: usize, combo: usize) -> Option<f64> {
        let v = self.value[p][combo];
        (v != NO_VALUE).then(|| v as f64 / i16::MAX as f64 * self.scale[p])
    }

    fn pack(values: [Vec<Option<f64>>; 2]) -> TurnValues {
        let scale = [0, 1].map(|p: usize| {
            let top = values[p].iter().flatten().fold(0f64, |m, v| m.max(v.abs()));
            (top * 1e6).ceil().max(1.0) / 1e6
        });
        let value = [0, 1].map(|p: usize| {
            values[p]
                .iter()
                .map(|v| {
                    v.map_or(NO_VALUE, |v| {
                        (v / scale[p] * i16::MAX as f64).round() as i16
                    })
                })
                .collect()
        });
        TurnValues { value, scale }
    }
}

/// The values at the root of a solved turn spot (symmetric, see
/// `Solver::ensure_symmetric`).
pub fn turn_values(solver: &Solver) -> Result<TurnValues, String> {
    let view = solver.node_view(&[])?;
    let pot = solver.spot.tree.config.starting_pot;
    Ok(TurnValues::pack([0, 1].map(|p: usize| {
        let mut out = vec![None; NUM_COMBOS];
        for h in &view.players[p].hands {
            out[combo_index(h.c1, h.c2)] = h.ev.filter(|v| v.is_finite()).map(|v| v as f64 / pot);
        }
        out
    })))
}

/// One solved example: a line of a turn job file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnRecord {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(flatten)]
    pub inputs: TurnInputs,
    #[serde(flatten)]
    pub values: TurnValues,
    pub iterations: u32,
    pub exploit_pct_pot: f64,
    pub seconds: f64,
}

/// A hand this far off between two solves of one spot (a fraction of the pot)
/// counts as far off in [`TurnGap::far`].
pub const FAR_OFF: f64 = 0.06;

/// How far apart two solves of one spot are, in fractions of the pot.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TurnGap {
    /// The average over both ranges, each hand by its weight.
    pub mean: f64,
    /// The largest among hands with at least 5% of their range's largest
    /// weight. Says little by itself: a solve stops when nobody can win more
    /// than a sliver of the pot, and one hand is so small a part of a range
    /// that two good solves can price it very differently.
    pub max: f64,
    /// The part of a range that is more than [`FAR_OFF`] apart, by weight, of
    /// the player where it is larger.
    pub far: f64,
}

/// How far apart the values `a` and `b` of one spot are.
pub fn compare_turn_values(range: &[Vec<u16>; 2], a: &TurnValues, b: &TurnValues) -> TurnGap {
    let mut gap = TurnGap::default();
    let (mut sum, mut mass) = (0f64, 0f64);
    for (p, range) in range.iter().enumerate() {
        let (mut far, mut held) = (0f64, 0f64);
        for (i, &w) in range.iter().enumerate() {
            if let (Some(x), Some(y)) = (a.get(p, i), b.get(p, i)) {
                let (d, w) = ((x - y).abs(), w as f64);
                sum += w * d;
                held += w;
                if d > FAR_OFF {
                    far += w;
                }
                if w >= (FULL / 20) as f64 {
                    gap.max = gap.max.max(d);
                }
            }
        }
        mass += held;
        if held > 0.0 {
            gap.far = gap.far.max(far / held);
        }
    }
    if mass > 0.0 {
        gap.mean = sum / mass;
    }
    gap
}

/// What both ranges' average values add up to, as a fraction of the pot: 1
/// without rake, 1 minus what the rake takes with it. A hand counts by its
/// weight times the weight of the other player's hands it can meet.
pub fn total_value(range: &[Vec<u16>; 2], v: &TurnValues) -> f64 {
    let mut total = 0.0;
    for p in 0..2 {
        let other = &range[1 - p];
        let mut all = 0f64;
        let mut by_card = [0f64; 52];
        for (i, &w) in other.iter().enumerate() {
            let (c1, c2) = combo_from_index(i);
            all += w as f64;
            by_card[c1 as usize] += w as f64;
            by_card[c2 as usize] += w as f64;
        }
        let (mut sum, mut mass) = (0f64, 0f64);
        for (i, &w) in range[p].iter().enumerate() {
            let Some(x) = v.get(p, i) else { continue };
            let (c1, c2) = combo_from_index(i);
            // the hand itself was taken off twice, once for each of its cards
            let meets = all - by_card[c1 as usize] - by_card[c2 as usize] + other[i] as f64;
            sum += w as f64 * meets * x;
            mass += w as f64 * meets;
        }
        total += if mass > 0.0 { sum / mass } else { 0.0 };
    }
    total
}

/// Checks a record's numbers for plausibility (None = fine).
pub fn sanity_turn(r: &TurnRecord) -> Option<String> {
    let ex = &r.inputs;
    let board = match parse_cards(&ex.board) {
        Ok(cards) if cards.len() == 4 => cards.iter().fold(0u64, |m, &c| m | card_mask(c)),
        _ => return Some(format!("board {:?} is not a turn", ex.board)),
    };
    if board.count_ones() != 4 {
        return Some(format!("board {:?} holds a card twice", ex.board));
    }
    let spr = ex.stack_bb / ex.pot_bb;
    if !(ex.pot_bb > 0.0 && ex.stack_bb > 0.0 && spr.is_finite())
        || !(0.0..=0.25).contains(&ex.rake_pct)
        || !(ex.rake_cap_bb.is_finite() && ex.rake_cap_bb >= 0.0)
    {
        return Some("pot, stack or rake out of range".into());
    }
    for p in 0..2 {
        if !(r.values.scale[p].is_finite() && r.values.scale[p] > 0.0) {
            return Some(format!("player {p}: scale {}", r.values.scale[p]));
        }
        if ex.range[p].iter().max() != Some(&FULL) {
            return Some(format!("player {p}: the largest weight is not {FULL}"));
        }
        for (i, &w) in ex.range[p].iter().enumerate() {
            let (c1, c2) = combo_from_index(i);
            let live = (card_mask(c1) | card_mask(c2)) & board == 0;
            if (w > 0) != live {
                let hand = combo_to_string(c1, c2);
                return Some(format!("player {p}: {hand} has the wrong weight"));
            }
            let v = r.values.get(p, i);
            if v.is_some() != live {
                return Some(format!(
                    "player {p}: {} {} a value",
                    combo_to_string(c1, c2),
                    if live { "is without" } else { "has" }
                ));
            }
            // nobody wins more than the pot and the other stack, or loses more than their own
            if v.is_some_and(|v| v < -spr - 1e-3 || v > 1.0 + spr + 1e-3) {
                return Some(format!(
                    "player {p}: {} is worth {:.3} of the pot",
                    combo_to_string(c1, c2),
                    v.unwrap_or(0.0)
                ));
            }
        }
    }
    let mut rake = ex.rake_pct * (ex.pot_bb + 2.0 * ex.stack_bb);
    if ex.rake_cap_bb > 0.0 {
        rake = rake.min(ex.rake_cap_bb);
    }
    let total = total_value(&ex.range, &r.values);
    // the room is for values rounded to 1/32767 of the largest
    let slack = 2e-3 + 1e-4 * spr;
    let least = 1.0 - rake / ex.pot_bb;
    if !(least - slack..=1.0 + slack).contains(&total) {
        return Some(format!(
            "the two ranges' values add up to {total:.4} of the pot ({least:.4} to 1 expected)"
        ));
    }
    if !(r.exploit_pct_pot.is_finite() && r.exploit_pct_pot >= 0.0) || r.iterations == 0 {
        return Some("bad exploitability".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use std::sync::{atomic::AtomicBool, Arc};

    use super::*;
    use crate::{RunOptions, Spot, Storage};

    /// A short-stacked flop with narrow ranges: a tree small enough for a test.
    fn flop() -> ExampleInputs {
        let mut range = [
            vec![0f32; crate::preflop::equity::NUM_CLASSES],
            vec![0f32; crate::preflop::equity::NUM_CLASSES],
        ];
        for (p, text) in [
            "AA,QQ,TT,88,AKs,KQs,JTs,87s,65s",
            "KK,JJ,99,77,AQs,KJs,T9s,98s,A5s",
        ]
        .iter()
        .enumerate()
        {
            for (i, &w) in crate::range::Range::parse(text)
                .unwrap()
                .weights
                .iter()
                .enumerate()
            {
                if w > 0.0 {
                    range[p][class_of(i)] = 1.0;
                }
            }
        }
        ExampleInputs {
            job: 0,
            index: 0,
            board: "Js7d2c".into(),
            pot_type: "3bet".into(),
            pot_bb: 20.0,
            stack_bb: 36.0,
            rake_pct: 0.05,
            rake_cap_bb: 3.0,
            range,
            attempt: 0,
            pot_scale: 1.0,
            situation: None,
        }
    }

    fn solved(config: SpotConfig, rounds: u32) -> Solver {
        let mut s = Solver::with_storage(Arc::new(Spot::new(config).unwrap()), Storage::F32);
        let opts = RunOptions {
            max_iterations: rounds,
            target_exploit_pct: 0.02,
            check_every: 20,
        };
        s.run(&opts, &AtomicBool::new(false), |_| {});
        s.ensure_symmetric();
        s
    }

    fn plan() -> TurnPlan {
        TurnPlan {
            reached: 1.0,
            spots: 12,
            rounds: [40, 80],
        }
    }

    #[test]
    fn numbers_survive_the_packing() {
        for n in 0..70usize {
            let data: Vec<u8> = (0..n).map(|i| (i * 37 + n) as u8).collect();
            let text = packed::encode(&data);
            assert_eq!(text.len(), n.div_ceil(3) * 4);
            assert_eq!(packed::decode(&text).unwrap(), data);
        }
        // the standard's own examples
        assert_eq!(packed::encode(b"foob"), "Zm9vYg==");
        assert_eq!(packed::encode(b"foobar"), "Zm9vYmFy");
        for bad in ["Zm9", "Zm9v=mFy", "Zm9vYg==Zm9v", "Zm9*", "Zg==="] {
            assert_eq!(packed::decode(bad), None, "{bad}");
        }
        // values come back to a 32,767th of the largest
        let mut v = [vec![None; NUM_COMBOS], vec![None; NUM_COMBOS]];
        v[0][5] = Some(-3.21);
        v[0][9] = Some(0.0375);
        let t = TurnValues::pack(v);
        assert!((t.get(0, 5).unwrap() + 3.21).abs() < 1e-4);
        assert!((t.get(0, 9).unwrap() - 0.0375).abs() < 1e-4);
        assert_eq!(t.get(0, 6), None);
        let back: TurnValues = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        assert_eq!(back, t);
    }

    /// The turn spot of a line is the very game the flop tree holds below
    /// that line: the same choices, bets and payoffs, so a net trained on
    /// turn spots prices what the flop solve would have worked out.
    #[test]
    fn a_turn_spot_is_the_game_below_its_flop_line() {
        fn same(a: &Tree, i: u32, b: &Tree, j: u32, lost: u8, checked: &mut u32) {
            let (x, y) = (&a.nodes[i as usize], &b.nodes[j as usize]);
            assert_eq!((x.kind, x.street), (y.kind, y.street));
            assert_eq!(x.num_children, y.num_children);
            for p in 0..2 {
                assert!((x.put[p] - y.put[p]).abs() < 2e-3);
            }
            // what a player wins or loses is counted from the flop in one and from the turn in the
            // other: the pot itself is the same
            assert!((x.t_win - x.t_lose - (y.t_win - y.t_lose)).abs() < 4e-3);
            if x.kind == KIND_ACTION {
                assert_eq!(x.player, y.player);
                for k in 0..x.num_children as usize {
                    let (s, t) = (
                        a.actions[x.actions_start as usize + k],
                        b.actions[y.actions_start as usize + k],
                    );
                    assert_eq!(std::mem::discriminant(&s), std::mem::discriminant(&t));
                }
            }
            *checked += 1;
            let n = if x.kind == KIND_CHANCE {
                52
            } else {
                x.num_children as usize
            };
            for k in 0..n {
                let (s, t) = (
                    a.children[x.children_start as usize + k],
                    b.children[y.children_start as usize + k],
                );
                if x.kind == KIND_CHANCE && k == lost as usize {
                    continue;
                }
                assert_eq!(s == u32::MAX, t == u32::MAX, "card {k}");
                if s != u32::MAX && t != u32::MAX {
                    same(a, s, b, t, lost, checked);
                }
            }
        }
        let ex = flop();
        let cards = parse_cards(&ex.board).unwrap();
        let config = datagen::menu_tree(ex.pot_bb, ex.stack_bb, ex.rake_pct, ex.rake_cap_bb);
        let whole = TreeBuilder::build(&config, &cards, [1, 1]).unwrap();
        let lines = flop_lines(&flop_betting(&config, &cards).unwrap());
        assert_eq!(
            lines,
            flop_lines(&whole),
            "the short tree has the same lines"
        );
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert!(texts.contains(&"xx") && texts.contains(&"xbc") && texts.contains(&"brc"));
        // who may bet the turn: nobody checks to a player who gave up the lead
        for l in &lines {
            let last = l.text.trim_end_matches('c');
            let first_player_last = last.len() % 2 == 1; // actions alternate, the first player begins
            assert_eq!(l.lead, l.text == "xx" || first_player_last, "{}", l.text);
        }
        let turn = crate::cards::card_from_str("9h").unwrap();
        for l in &lines {
            let mut at = 0u32;
            for &a in &l.actions {
                at = whole.children[whole.nodes[at as usize].children_start as usize + a];
            }
            let below =
                whole.children[whole.nodes[at as usize].children_start as usize + turn as usize];
            let mut four = cards.clone();
            four.push(turn);
            let t = turn_tree(l.pot_bb, l.stack_bb, ex.rake_pct, ex.rake_cap_bb, l.lead);
            let alone = TreeBuilder::build(&t, &four, [1, 1]).unwrap();
            let mut checked = 0;
            same(&whole, below, &alone, 0, turn, &mut checked);
            assert_eq!(checked as usize, alone.nodes.len(), "{}", l.text);
        }
    }

    /// A flop solved to the end, one of its turns solved again on its own
    /// from the ranges read off: the values agree.
    #[test]
    fn a_turn_solved_alone_agrees_with_the_flop_solve() {
        let ex = flop();
        let s = solved(ex.spot_config(), 400);
        let mut spots = reached_spots(&mut Rng::new(3), &plan(), 7, 20, &ex, 1).unwrap();
        assert_eq!(spots.len(), 12);
        for (i, (spot, actions)) in spots.iter_mut().enumerate() {
            assert_eq!(spot.index, 20 + i as u32);
            fill_ranges(spot, actions, &s).unwrap();
        }
        let distinct: std::collections::BTreeSet<_> = spots
            .iter()
            .map(|(s, _)| (s.board.clone(), s.flop.as_ref().unwrap().line.clone()))
            .collect();
        assert_eq!(distinct.len(), 12, "no spot comes twice");
        // Lines that are really taken: where hardly anyone goes, the flop solve's own values are
        // poor, which is why turn spots are solved again.
        let mut compared = 0;
        for line in ["xx", "xbc", "bc"] {
            let (spot, actions) = spots
                .iter()
                .find(|(s, _)| s.flop.as_ref().unwrap().line == line)
                .unwrap();
            let mut path: Vec<PathStep> = actions
                .iter()
                .map(|&index| PathStep::Action { index })
                .collect();
            path.push(PathStep::Card {
                card: spot.board[6..].to_string(),
            });
            let view = s.node_view(&path).unwrap();
            let taken = |p: usize| {
                let sum = |f: &dyn Fn(&crate::query::HandView) -> f32| -> f32 {
                    view.players[p].hands.iter().map(f).sum()
                };
                sum(&|h| h.reach) / sum(&|h| h.weight)
            };
            if taken(0).min(taken(1)) < 0.05 {
                continue;
            }
            compared += 1;
            let v = turn_values(&solved(spot.spot_config(), 400)).unwrap();
            for p in 0..2 {
                let (mut sum, mut mass) = (0.0, 0.0);
                for h in &view.players[p].hands {
                    if let (Some(a), Some(b)) = (h.ev, v.get(p, combo_index(h.c1, h.c2))) {
                        let w = h.reach as f64 * h.valid as f64;
                        sum += w * (a as f64 / view.pot - b);
                        mass += w;
                    }
                }
                let apart = (sum / mass).abs();
                assert!(
                    apart < 0.01,
                    "{} {line} player {p}: {apart:.4} of the pot apart",
                    spot.board
                );
            }
        }
        assert!(compared >= 2, "{compared} of the three lines are taken");
    }

    #[test]
    fn a_record_is_checked_for_what_cannot_be() {
        let ex = flop();
        let s = solved(ex.spot_config(), 60);
        let (mut spot, actions) = reached_spots(&mut Rng::new(5), &plan(), 7, 0, &ex, 1)
            .unwrap()
            .swap_remove(0);
        fill_ranges(&mut spot, &actions, &s).unwrap();
        for r in &spot.range {
            assert_eq!(
                r.iter().filter(|&&w| w > 0).count(),
                1128,
                "every hand is priced"
            );
            assert_eq!(*r.iter().max().unwrap(), FULL);
        }
        let t = solved(spot.spot_config(), 400);
        let rec = TurnRecord {
            kind: "example".into(),
            inputs: spot,
            values: turn_values(&t).unwrap(),
            iterations: 400,
            exploit_pct_pot: 0.1,
            seconds: 0.1,
        };
        assert_eq!(sanity_turn(&rec), None);
        let total = total_value(&rec.inputs.range, &rec.values);
        assert!(
            total < 1.0 && total > 0.85,
            "the rake takes a little: {total}"
        );
        let back: TurnRecord = serde_json::from_str(&serde_json::to_string(&rec).unwrap()).unwrap();
        assert_eq!(back.inputs, rec.inputs);
        assert_eq!(
            compare_turn_values(&rec.inputs.range, &back.values, &rec.values),
            TurnGap::default()
        );
        // one rare hand far off shows as such and hardly moves the rest; a
        // player's whole range far off is a wrong solve
        let mut odd = rec.values.clone();
        let hands: Vec<usize> = (0..NUM_COMBOS)
            .filter(|&i| rec.inputs.range[0][i] >= FULL / 2 && odd.get(0, i).is_some())
            .collect();
        let shift = |v: &mut TurnValues, i: usize| {
            let by = (0.2 / v.scale[0] * i16::MAX as f64).round() as i32;
            let x = v.value[0][i] as i32;
            v.value[0][i] = (if x > 0 { x - by } else { x + by }) as i16;
        };
        shift(&mut odd, hands[0]);
        let gap = compare_turn_values(&rec.inputs.range, &odd, &rec.values);
        assert!((gap.max - 0.2).abs() < 0.01 && gap.mean < 0.01, "{gap:?}");
        assert!(gap.far > 0.0 && gap.far < 0.1, "{gap:?}");
        hands[1..].iter().for_each(|&i| shift(&mut odd, i));
        let gap = compare_turn_values(&rec.inputs.range, &odd, &rec.values);
        assert!(gap.far > 0.5 && gap.mean > 0.05, "{gap:?}");
        let live = (0..NUM_COMBOS)
            .find(|&i| rec.inputs.range[0][i] > 0)
            .unwrap();
        let wrong = |change: &dyn Fn(&mut TurnRecord)| {
            let mut r = rec.clone();
            change(&mut r);
            sanity_turn(&r).unwrap_or_default()
        };
        assert!(wrong(&|r| r.values.scale[0] *= 1.2).contains("add up to"));
        assert!(wrong(&|r| r.values.scale[0] = 1e3).contains("worth"));
        assert!(wrong(&|r| r.values.value[0][live] = NO_VALUE).contains("without"));
        assert!(wrong(&|r| r.inputs.range[0][live] = 0).contains("weight"));
        assert!(wrong(&|r| r.inputs.board = "Js7d2c".into()).contains("not a turn"));
        assert!(wrong(&|r| r.exploit_pct_pot = f64::NAN).contains("exploitability"));
    }

    #[test]
    fn strength_agrees_with_dealing_every_river() {
        let board = parse_cards("As9s4s2d").unwrap();
        let dead = board.iter().fold(0u64, |m, &c| m | card_mask(c));
        let mask = |i: usize| {
            let (a, b) = combo_from_index(i);
            card_mask(a) | card_mask(b)
        };
        let mut rng = Rng::new(11);
        // a sparse second range, so the slow way stays quick
        let range = [0, 1].map(|p: usize| {
            (0..NUM_COMBOS)
                .map(|i| match mask(i) & dead == 0 {
                    true if p == 0 || rng.f64() < 0.05 => 1 + (rng.f64() * 9_999.0) as u16,
                    true => 1,
                    false => 0,
                })
                .collect::<Vec<u16>>()
        });
        let got = turn_strength(&board, &range);
        let hand = |text: &str| {
            let c = parse_cards(text).unwrap();
            combo_index(c[0], c[1])
        };
        for i in ["AcAd", "7s6s", "KdQh"].map(hand) {
            let (c1, c2) = combo_from_index(i);
            assert_eq!(mask(i) & dead, 0);
            let (mut win, mut met) = (0f64, 0f64);
            let mut shares = Vec::new();
            for river in 0..52 as Card {
                if card_mask(river) & (dead | mask(i)) != 0 {
                    continue;
                }
                let five = [board[0], board[1], board[2], board[3], river];
                let rank = |a, b| evaluate7(&[five[0], five[1], five[2], five[3], five[4], a, b]);
                let mine = rank(c1, c2);
                let (mut w, mut m) = (0f64, 0f64);
                for (j, &weight) in range[1].iter().enumerate() {
                    if mask(j) & (dead | mask(i) | card_mask(river)) != 0 {
                        continue;
                    }
                    let (a, b) = combo_from_index(j);
                    let theirs = rank(a, b);
                    m += weight as f64;
                    w += weight as f64
                        * match mine.cmp(&theirs) {
                            std::cmp::Ordering::Greater => 1.0,
                            std::cmp::Ordering::Equal => 0.5,
                            std::cmp::Ordering::Less => 0.0,
                        };
                }
                shares.push(w / m);
                win += w;
                met += m;
            }
            shares.sort_by(f64::total_cmp);
            let s = got[0][i];
            assert!((s[0] as f64 - win / met).abs() < 1e-5, "{i}: {s:?}");
            assert!((s[4] as f64 - shares[23]).abs() < 1e-5, "{i}: {s:?}");
            assert!(s[2..7].is_sorted());
        }
        // what one range wins the other loses
        let total: f64 = (0..2)
            .map(|p| {
                let (mut sum, mut all) = (0f64, 0f64);
                for i in 0..NUM_COMBOS {
                    let met: f64 = (0..NUM_COMBOS)
                        .filter(|&j| mask(i) & mask(j) == 0)
                        .map(|j| range[1 - p][j] as f64)
                        .sum();
                    sum += range[p][i] as f64 * met * got[p][i][0] as f64;
                    all += range[p][i] as f64 * met;
                }
                sum / all
            })
            .sum();
        assert!((total - 1.0).abs() < 1e-6, "{total}");
        assert_eq!(got[0][combo_index(board[0], board[1])], [0.0; STRENGTHS]);
    }

    #[test]
    fn random_ranges_know_the_board() {
        let cards = parse_cards("As9s4s2d").unwrap();
        let board = cards.iter().fold(0u64, |m, &c| m | card_mask(c));
        let s = board_strength(&cards);
        let of = |a: &str| {
            let c = parse_cards(a).unwrap();
            s[combo_index(c[0], c[1])]
        };
        assert!(of("KsQs") > of("AhAd") && of("AhAd") > of("AhKd") && of("AhKd") > of("7h6h"));
        // the last spade makes most of its strength on the river
        assert!(of("KsTd") > of("KhTd") + 0.05);
        assert_eq!(of("As3h"), 0.0);
        let start = datagen::sample_range(&mut Rng::new(1));
        let mut seen = Vec::new();
        for seed in 0..40 {
            let w = random_range(&mut Rng::new(seed), &start, &s, board);
            assert_eq!(w, random_range(&mut Rng::new(seed), &start, &s, board));
            assert_eq!(w.iter().filter(|&&x| x > 0).count(), 1128);
            assert_eq!(*w.iter().max().unwrap(), FULL);
            seen.push(w);
        }
        for a in 0..seen.len() {
            for b in 0..a {
                assert!(range_distance(&seen[a], &seen[b]) > 0.02, "{a} and {b}");
            }
        }
        // a range the board blocks completely still gives a spot
        let mut only = vec![0f32; crate::preflop::equity::NUM_CLASSES];
        only[class_of(combo_index(cards[0], cards[0] ^ 1))] = 0.0;
        assert_eq!(
            random_range(&mut Rng::new(8), &only, &s, board)
                .iter()
                .filter(|&&x| x > 0)
                .count(),
            1128
        );
    }

    #[test]
    fn distance_of_ranges_is_the_weight_that_moves() {
        let mut a = vec![0u16; NUM_COMBOS];
        let mut b = a.clone();
        a[1] = 10_000;
        a[2] = 10_000;
        b[1] = 5_000;
        b[2] = 5_000;
        assert_eq!(range_distance(&a, &b), 0.0, "only the shape counts");
        b[2] = 0;
        b[3] = 5_000;
        assert!((range_distance(&a, &b) - 0.5).abs() < 1e-12);
    }
}
