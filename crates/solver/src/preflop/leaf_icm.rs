//! What tournament payouts and bounties change about a flop, learned (the
//! "payout net", tools/leafnet/money.py).
//!
//! In a tournament game the leaf net gives a hand's share of the pot in
//! chips, and a formula turns the share into prize money: the pot ends
//! all-in with a chance that depends on the stacks alone (`icm.stack_off`,
//! icm.rs). Flops solved for the money show what that leaves out: with a
//! large bounty in the pot the stacks go in more often, with a prize jump
//! ahead less often, and not with every hand alike. This net predicts the
//! difference per class, from both ranges, the chip shares and what the
//! payouts add to winning and losing at that flop ([`PayoutFlop`]).
//!
//! The formula is linear in the share, so a difference in money is the same
//! as a difference in share. The refresh of the leaf net (leaf_model.rs)
//! adds it to the net's correction, and neither engine's pricing knows about
//! it. In a game for chips the formula gives one price whatever the all-in
//! chance, and everything else the net puts out is multiplied by what the
//! payouts add, which is zero there: the difference is exactly zero.
//!
//! On for a game that names a shipped net (`PreflopConfig::leaf_net_icm`),
//! under realization "leafnet", with tournament payouts at the default
//! `stack_off`, the one it was trained with.
use std::{path::Path, sync::Arc};

use super::{
    equity::{class_combos, class_parts, NUM_CLASSES},
    leafnet::{eights, flat, Eight, Strips},
};
use crate::icm::postflop::PostflopIcm;

const MAGIC: &[u8; 8] = b"GTOLEAF1";
/// A hand's inputs: its weight in the range, its chip share less a half, its cards.
const HAND: usize = 8;
/// The numbers of the flop: ln(stack / pot), the formula's all-in chance,
/// the seat, the pot type, and gain, risk and bounty of both players.
const TABLE: usize = 13;
/// What the payouts add: gain, risk and bounty, the player's own first.
const ADDS: usize = 6;
const OUT: usize = ADDS + 1;
/// The numbers of one player at one flop, as the card reads them.
#[cfg(feature = "card")]
pub(crate) const PER_SIDE: usize = TABLE + ADDS + 5;

/// A payout net that ships in cache/.
pub struct ShippedNetIcm {
    pub name: &'static str,
    pub file: &'static str,
    pub desc: &'static str,
}

/// The shipped payout nets, newest first.
pub const SHIPPED_NETS_ICM: [ShippedNetIcm; 1] = [ShippedNetIcm {
    name: "v1",
    file: "leaf_net_icm_v1.bin",
    desc: "shipped with GTOpen: mean of five nets, trained on flops of solved tournament games, each solved for chips and for the prize money",
}];

/// The shipped payout net of that name (`PreflopConfig::leaf_net_icm`).
pub fn shipped_icm(name: &str) -> Result<&'static ShippedNetIcm, String> {
    SHIPPED_NETS_ICM
        .iter()
        .find(|n| n.name == name)
        .ok_or_else(|| format!("payout net \"{name}\" is not a shipped net"))
}

pub(crate) struct Dense {
    pub cols: usize,
    /// Input-major: `w[i * cols + j]` links input i to output j.
    pub w: Vec<f32>,
    pub b: Vec<f32>,
}

/// One net: a hand becomes `pool` numbers (two layers), a range is their
/// average over its hands, and a hand with both ranges and the flop's
/// numbers becomes [`OUT`] outputs (three layers). ReLU in between.
pub(crate) struct Member {
    pub hand: [Dense; 2],
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    pub head: [Dense; 3],
    run: Run,
}

/// A member's layers as the processor runs them.
struct Run {
    hand: [Strips; 2],
    /// The first layer of the head for what all hands of a player share: the
    /// ranges and the flop's numbers.
    shared: Strips,
    /// The head, its first layer for the hand's own inputs.
    head: [Strips; 3],
}

impl Run {
    fn new(hand: &[Dense; 2], head: &[Dense; 3]) -> Self {
        let whole = |d: &Dense| Strips::new(d.cols, &d.w, &d.b);
        let [first, second, last] = head;
        let (own, shared) = first.w.split_at(HAND * first.cols);
        Run {
            hand: [whole(&hand[0]), whole(&hand[1])],
            shared: Strips::new(first.cols, shared, &first.b),
            head: [
                Strips::new(first.cols, own, &first.b),
                whole(second),
                whole(last),
            ],
        }
    }
}

/// The hands a player holds at a flop, as every member reads them.
struct Held {
    /// Each hand's part of the average over the range, before the division
    /// by their sum.
    weight: Vec<f32>,
    /// One over that sum.
    inv: f32,
    /// Each hand's inputs.
    x: Vec<Eight>,
}

/// A loaded payout net (the mean of its members).
pub struct PayoutNet {
    pub header: serde_json::Value,
    pub(crate) members: Vec<Member>,
    /// Smallest and largest gain, risk, bounty and stack / pot it was
    /// trained on: what lies outside is read as the nearest of them.
    limits: [[f32; 2]; 4],
}

/// What the payouts make of one flop, per player (out of position first).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PayoutFlop {
    table: [[f32; TABLE]; 2],
    adds: [[f32; ADDS]; 2],
    /// Winning the stacks less winning the pot alone, in pots of what the
    /// pot is worth, is `gap[0] + gap[1] x share`.
    gap: [[f32; 2]; 2],
    /// The least and the most a hand can be worth, counted from losing the
    /// pot, in the same unit.
    bounds: [[f32; 2]; 2],
    /// The formula's all-in chance.
    all_in: f32,
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

/// The inputs of class `h` that do not change: ranks, pair, suited, gap, ace.
pub(crate) fn card_inputs(h: usize) -> [f32; HAND - 2] {
    let (hi, lo, suited) = class_parts(h);
    let f = |x: u8| x as f32 / 12.0;
    let one = |x: bool| if x { 1.0 } else { 0.0 };
    [
        f(hi),
        f(lo),
        one(hi == lo),
        one(suited),
        f(hi - lo),
        one(hi == 12),
    ]
}

/// A class's combos over 12, its weight in a range's average.
pub(crate) fn pool_weight(h: usize) -> f32 {
    class_combos(h) / 12.0
}

impl PayoutNet {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 12 || &bytes[..8] != MAGIC {
            return Err("not a GTOpen leaf net file".into());
        }
        let body = 12 + u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        if bytes.len() < body {
            return Err("its header is truncated".into());
        }
        let header: serde_json::Value =
            serde_json::from_slice(&bytes[12..body]).map_err(|e| format!("its header: {e}"))?;
        #[derive(serde::Deserialize)]
        struct Shape {
            hand: [usize; 3],
            head: [usize; 4],
        }
        let read = |key: &str| header.get(key).cloned().unwrap_or_default();
        let shapes: Vec<Shape> = serde_json::from_value(read("payout_nets"))
            .map_err(|_| "not a payout net (its header has no \"payout_nets\")")?;
        let limits: [[f32; 2]; 4] = serde_json::from_value(read("limits"))
            .map_err(|e| format!("its header's \"limits\": {e}"))?;
        let ordered = |[lo, hi]: &[f32; 2]| lo <= hi; // false for a NaN
        if !limits.iter().all(ordered) || limits[3][0] <= 0.0 {
            return Err("its limits are not ranges".into());
        }
        if limits[..3].iter().any(|[lo, hi]| *lo > 0.0 || *hi < 0.0) {
            return Err("its limits leave out a game for chips".into());
        }
        let data = &bytes[body..];
        if !data.len().is_multiple_of(4) {
            return Err("its data is not whole f32 values".into());
        }
        let mut values = data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c));
        let mut take = |n: usize| -> Result<Vec<f32>, String> {
            let v: Vec<f32> = values.by_ref().take(n).collect();
            if v.len() != n || v.iter().any(|x| !x.is_finite()) {
                return Err("its data is truncated or has invalid numbers".into());
            }
            Ok(v)
        };
        let mut dense = |rows: usize, cols: usize| -> Result<Dense, String> {
            Ok(Dense {
                cols,
                w: take(rows * cols)?,
                b: take(cols)?,
            })
        };
        let mut members = Vec::new();
        for Shape { hand: a, head: b } in &shapes {
            let empty = a.iter().chain(b).any(|&n| n == 0);
            if empty || a[0] != HAND || b[0] != HAND + 2 * a[2] + TABLE || b[3] != OUT {
                return Err(format!(
                    "its layers {a:?} and {b:?} do not fit the inputs here"
                ));
            }
            let hand = [dense(a[0], a[1])?, dense(a[1], a[2])?];
            let head = [dense(b[0], b[1])?, dense(b[1], b[2])?, dense(b[2], b[3])?];
            let run = Run::new(&hand, &head);
            members.push(Member { hand, head, run });
        }
        if members.is_empty() || values.next().is_some() {
            return Err("its data does not match its header".into());
        }
        Ok(PayoutNet {
            header,
            members,
            limits,
        })
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, String> {
        let p = path.as_ref();
        let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        Self::from_bytes(&bytes).map_err(|e| format!("{}: {e}", p.display()))
    }

    /// A shipped net by its name, from cache/.
    pub fn load_shipped(name: &str) -> Result<Arc<Self>, String> {
        let file = shipped_icm(name)?.file;
        Self::load(crate::files::shipped(&format!("cache/{file}")))
            .map(Arc::new)
            .map_err(|e| format!("payout net {name}: {e}"))
    }

    /// What the payouts make of a flop with `pot` in the middle and `stack`
    /// behind. `stack_off` is the formula's (`icm.stack_off`).
    pub fn flop(
        &self,
        icm: &PostflopIcm,
        pot: f64,
        stack: f64,
        pot_type: usize,
        stack_off: f64,
    ) -> PayoutFlop {
        let spr = stack / pot;
        let prices = icm.flop_prices(pot, stack);
        // gain, risk and bounty: money.py, money_inputs
        let adds = prices.map(|[win, lose, win_all, lose_all, before]| {
            let unit = win - lose;
            let gain = (before - win) / (unit * spr * 0.999) - 1.0;
            let risk = (lose - lose_all) / (unit * spr) - 1.0;
            let bounty = (win_all - before) / unit - 0.001 * spr * (1.0 + gain);
            let mut adds = [gain as f32, risk as f32, bounty as f32];
            for (x, [lo, hi]) in adds.iter_mut().zip(self.limits) {
                *x = if x.is_finite() { x.clamp(lo, hi) } else { 0.0 };
            }
            adds
        });
        let seen = (spr as f32).clamp(self.limits[3][0], self.limits[3][1]);
        let all_in = (stack_off / (stack_off + spr)) as f32;
        let k = stack_off as f32;
        let mut flop = PayoutFlop {
            all_in,
            ..Default::default()
        };
        for side in 0..2 {
            flop.adds[side][..3].copy_from_slice(&adds[side]);
            flop.adds[side][3..].copy_from_slice(&adds[1 - side]);
            let table = &mut flop.table[side];
            table[0] = seen.ln();
            table[1] = k / (k + seen);
            table[2] = side as f32;
            table[3 + pot_type.min(3)] = 1.0;
            for (t, x) in table[7..].iter_mut().zip(&flop.adds[side]) {
                *t = x.tanh();
            }
            let [win, lose, win_all, lose_all, _] = prices[side];
            let unit = win - lose;
            let all = (win_all - lose_all) / unit;
            let low = (lose_all - lose) / unit;
            flop.gap[side] = [
                (low + spr / (1.0 + 2.0 * spr) * all) as f32,
                (all / (1.0 + 2.0 * spr) - 1.0) as f32,
            ];
            flop.bounds[side] = [low.min(0.0) as f32, (low + all).max(1.0) as f32];
        }
        flop
    }

    /// Per class, out of position first, what to add to its share of the
    /// pot. `range`: weights whose largest is 1; `share`: the chip shares,
    /// laid out like the result.
    pub fn correction(&self, flop: &PayoutFlop, range: [&[f32]; 2], share: &[f32]) -> Vec<f32> {
        let mut sum = vec![0f32; 2 * NUM_CLASSES];
        let hands = [0, 1].map(|side| hand_inputs(range[side], &share[side * NUM_CLASSES..]));
        let held = [0, 1].map(|side| Held::new(range[side], &hands[side]));
        for m in &self.members {
            m.add(flop, &hands, &held, share, &mut sum);
        }
        let mean = 1.0 / self.members.len() as f32;
        for (i, x) in sum.iter_mut().enumerate() {
            *x = flop.in_share(i / NUM_CLASSES, share[i], *x * mean);
        }
        sum
    }
}

impl PayoutFlop {
    /// A difference in money (pots of what the pot is worth) as a difference
    /// in share, for a hand with chip share `share`. The hand stays between
    /// the worst and the best that can happen to it.
    fn in_share(&self, side: usize, share: f32, more: f32) -> f32 {
        let gap = self.gap[side];
        let slope = 1.0 + self.all_in * gap[1];
        if !(slope > 1e-6 && more.is_finite()) {
            return 0.0;
        }
        let worth = share + self.all_in * (gap[0] + gap[1] * share);
        let [lo, hi] = self.bounds[side];
        // a chip share is an estimate and may lie outside by itself
        more.clamp((lo - worth).min(0.0), (hi - worth).max(0.0)) / slope
    }

    /// The numbers of both players for the card: table, adds, gap, bounds and
    /// the all-in chance, [`PER_SIDE`] each.
    #[cfg(feature = "card")]
    pub(crate) fn numbers(&self) -> [f32; 2 * PER_SIDE] {
        let mut out = [0f32; 2 * PER_SIDE];
        for side in 0..2 {
            let it = self.table[side]
                .iter()
                .chain(&self.adds[side])
                .chain(&self.gap[side])
                .chain(&self.bounds[side])
                .chain(std::iter::once(&self.all_in));
            for (o, x) in out[side * PER_SIDE..].iter_mut().zip(it) {
                *o = *x;
            }
        }
        out
    }
}

/// Every hand's inputs, an [`Eight`] each: its weight in the range, its chip
/// share less a half, its cards.
fn hand_inputs(range: &[f32], share: &[f32]) -> Vec<Eight> {
    const { assert!(HAND == 8 && OUT <= 8) }; // an Eight holds either
    (range.iter().zip(share).take(NUM_CLASSES).enumerate())
        .map(|(h, (&r, &s))| {
            let c = card_inputs(h);
            Eight([r, s - 0.5, c[0], c[1], c[2], c[3], c[4], c[5]])
        })
        .collect()
}

impl Held {
    fn new(range: &[f32], hands: &[Eight]) -> Self {
        let (mut weight, mut x, mut mass) = (Vec::new(), Vec::new(), 0f32);
        for (h, (r, inputs)) in range.iter().zip(hands).enumerate() {
            let w = r * pool_weight(h);
            if w <= 0.0 {
                continue;
            }
            mass += w;
            weight.push(w);
            x.push(*inputs);
        }
        let inv = 1.0 / mass.max(1e-6);
        Held { weight, inv, x }
    }
}

impl Member {
    /// Add this net's output, in pots of what the pot is worth.
    fn add(
        &self,
        flop: &PayoutFlop,
        hands: &[Vec<Eight>; 2],
        held: &[Held; 2],
        share: &[f32],
        sum: &mut [f32],
    ) {
        let Run {
            hand,
            shared,
            head: [own, second, last],
        } = &self.run;
        let (mut a, mut b, mut out) = (Vec::new(), Vec::new(), Vec::new());
        // each range's average
        let pool = self.hand[1].cols;
        let average = held.each_ref().map(|held| {
            hand[0].run(&held.x, true, &mut a);
            hand[1].run(&a, false, &mut b);
            let mut average = vec![Eight::default(); pool.div_ceil(8)];
            for (w, hand) in held.weight.iter().zip(b.chunks_exact(average.len())) {
                for (sum, x) in average.iter_mut().zip(hand) {
                    for k in 0..8 {
                        sum.0[k] += w * x.0[k];
                    }
                }
            }
            let mut average = flat(&average)[..pool].to_vec();
            average.iter_mut().for_each(|p| *p *= held.inv);
            average
        });
        let logit = (flop.all_in / (1.0 - flop.all_in)).ln();
        for side in 0..2 {
            // the part of the first layer that every hand of this player shares
            let flops = [&average[side], &average[1 - side], &flop.table[side][..]].concat();
            let mut start = Vec::new();
            shared.run(&eights(&flops).collect::<Vec<_>>(), false, &mut start);
            a.clear();
            (0..NUM_CLASSES).for_each(|_| a.extend_from_slice(&start));
            own.add(&hands[side], true, &mut a);
            second.run(&a, true, &mut b);
            last.run(&b, false, &mut out);
            for (h, Eight(out)) in out.iter().enumerate() {
                let at = side * NUM_CLASSES + h;
                let gap = flop.gap[side][0] + flop.gap[side][1] * share[at];
                let added: f32 = out.iter().zip(&flop.adds[side]).map(|(o, x)| o * x).sum();
                sum[at] += added + (sigmoid(logit + out[ADDS]) - flop.all_in) * gap;
            }
        }
    }
}

/// A file of random nets, for tests.
#[cfg(test)]
pub(crate) fn random_net(members: usize, seed: u64) -> PayoutNet {
    let (width, pool) = (32usize, 12usize);
    let mut x = seed.wrapping_mul(0x9E3779B97F4A7C15) | 1;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 40) as f32 / (1u64 << 24) as f32 - 0.5
    };
    let hand = [HAND, width, pool];
    let head = [HAND + 2 * pool + TABLE, width, width, OUT];
    let header = serde_json::json!({
        "payout_nets": vec![serde_json::json!({"hand": hand, "head": head}); members],
        "limits": [[-0.5, 0.5], [-0.5, 1.0], [0.0, 3.0], [0.1, 30.0]],
    })
    .to_string();
    let mut bytes = MAGIC.to_vec();
    bytes.extend((header.len() as u32).to_le_bytes());
    bytes.extend(header.as_bytes());
    for _ in 0..members {
        for (r, c) in [
            (hand[0], hand[1]),
            (hand[1], hand[2]),
            (head[0], head[1]),
            (head[1], head[2]),
            (head[2], head[3]),
        ] {
            let scale = 2.0 / (r as f32).sqrt();
            for _ in 0..(r + 1) * c {
                bytes.extend((next() * scale).to_le_bytes());
            }
        }
    }
    PayoutNet::from_bytes(&bytes).expect("random payout net")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Case {
        icm: PostflopIcm,
        pot: f64,
        stack: f64,
        pot_type: usize,
        prices: [[f64; 5]; 2],
        range: Vec<f32>,
        share: Vec<f32>,
        want: Vec<f32>,
    }

    fn case() -> (PayoutNet, Case) {
        let net = PayoutNet::from_bytes(include_bytes!("../../tests/fixtures/payout_net.bin"));
        let case = serde_json::from_str(include_str!("../../tests/fixtures/payout_net.json"));
        (net.unwrap(), case.unwrap())
    }

    /// The fixture is a real flop of a small bounty game and two small random
    /// nets; `want` is what `money.py` (correction, as a share of the pot)
    /// makes of them.
    #[test]
    fn the_net_gives_what_it_gave_in_training() {
        let (net, c) = case();
        for (a, b) in c
            .icm
            .flop_prices(c.pot, c.stack)
            .iter()
            .flatten()
            .zip(c.prices.iter().flatten())
        {
            assert!((a - b).abs() < 1e-9, "{a} vs {b}");
        }
        let flop = net.flop(&c.icm, c.pot, c.stack, c.pot_type, 0.4);
        let range = [&c.range[..NUM_CLASSES], &c.range[NUM_CLASSES..]];
        let got = net.correction(&flop, range, &c.share);
        let mut size = 0.0;
        for (h, (a, b)) in got.iter().zip(&c.want).enumerate() {
            assert!((a - b).abs() < 2e-5, "class {h}: {a} vs {b}");
            size += b.abs() / c.want.len() as f32;
        }
        assert!(size > 0.01, "the fixture's corrections are all small");
    }

    /// The net by plain loops: hand after hand, input after input.
    fn plain(net: &PayoutNet, flop: &PayoutFlop, range: [&[f32]; 2], share: &[f32]) -> Vec<f32> {
        fn add(d: &Dense, from: usize, x: &[f32], out: &mut [f32]) {
            for (&x, w) in x.iter().zip(d.w[from * d.cols..].chunks_exact(d.cols)) {
                if x != 0.0 {
                    out.iter_mut().zip(w).for_each(|(o, w)| *o += x * w);
                }
            }
        }
        let relu = |v: &mut [f32]| v.iter_mut().for_each(|x| *x = x.max(0.0));
        let hand = |side: usize, h: usize| {
            let own = [range[side][h], share[side * NUM_CLASSES + h] - 0.5];
            [&own[..], &card_inputs(h)[..]].concat()
        };
        let mut sum = vec![0f32; 2 * NUM_CLASSES];
        for m in &net.members {
            let averages = [0, 1].map(|side| {
                let (mut average, mut mass) = (vec![0f32; m.hand[1].cols], 0f32);
                for (h, r) in range[side].iter().enumerate() {
                    let w = r * pool_weight(h);
                    if w > 0.0 {
                        mass += w;
                        let (mut a, mut e) = (m.hand[0].b.clone(), m.hand[1].b.clone());
                        add(&m.hand[0], 0, &hand(side, h), &mut a);
                        relu(&mut a);
                        add(&m.hand[1], 0, &a, &mut e);
                        average.iter_mut().zip(&e).for_each(|(p, x)| *p += w * x);
                    }
                }
                let inv = 1.0 / mass.max(1e-6);
                average.iter().map(|p| p * inv).collect::<Vec<f32>>()
            });
            let logit = (flop.all_in / (1.0 - flop.all_in)).ln();
            for side in 0..2 {
                let shared = [&averages[side], &averages[1 - side], &flop.table[side][..]].concat();
                for h in 0..NUM_CLASSES {
                    let [mut a, mut b, mut out] = [0, 1, 2].map(|k| m.head[k].b.clone());
                    add(&m.head[0], HAND, &shared, &mut a);
                    add(&m.head[0], 0, &hand(side, h), &mut a);
                    relu(&mut a);
                    add(&m.head[1], 0, &a, &mut b);
                    relu(&mut b);
                    add(&m.head[2], 0, &b, &mut out);
                    let at = side * NUM_CLASSES + h;
                    let gap = flop.gap[side][0] + flop.gap[side][1] * share[at];
                    let added: f32 = out.iter().zip(&flop.adds[side]).map(|(o, x)| o * x).sum();
                    sum[at] += added + (sigmoid(logit + out[ADDS]) - flop.all_in) * gap;
                }
            }
        }
        let mean = 1.0 / net.members.len() as f32;
        (sum.iter().enumerate())
            .map(|(i, x)| flop.in_share(i / NUM_CLASSES, share[i], x * mean))
            .collect()
    }

    #[test]
    fn the_net_runs_as_the_plain_loops_do() {
        let (small, c) = case();
        let nets = [Arc::new(small), PayoutNet::load_shipped("v1").unwrap()];
        for (n, net) in nets.iter().enumerate() {
            for k in 0..6 {
                // the fixture's ranges as they are, then with more and more hands folded
                let range: Vec<f32> = (c.range.iter().enumerate())
                    .map(|(h, r)| if h * 7 % 11 < 2 * k { 0.0 } else { *r })
                    .collect();
                let share: Vec<f32> = c
                    .share
                    .iter()
                    .map(|s| s * (1.0 - 0.05 * k as f32))
                    .collect();
                let range = [&range[..NUM_CLASSES], &range[NUM_CLASSES..]];
                let (pot, stack) = (c.pot * (1.0 + 0.3 * k as f64), c.stack / (1.0 + k as f64));
                let flop = net.flop(&c.icm, pot, stack, k % 4, 0.4);
                let (got, want) = (
                    net.correction(&flop, range, &share),
                    plain(net, &flop, range, &share),
                );
                assert!(want.iter().any(|x| x.abs() > 1e-4), "net {n}, flop {k}");
                assert!(
                    got.iter()
                        .zip(&want)
                        .all(|(a, b)| a.to_bits() == b.to_bits()),
                    "net {n}, flop {k}"
                );
            }
        }
    }

    #[test]
    fn a_game_for_chips_is_left_alone() {
        let (_, c) = case();
        let net = random_net(2, 7);
        let icm: PostflopIcm = serde_json::from_value(
            serde_json::json!({"payouts": [100.0], "others": [20.0, 35.0], "behind": [12.0, 30.0]}),
        )
        .unwrap();
        let flop = net.flop(&icm, 5.5, 12.0, 1, 0.4);
        let range = [&c.range[..NUM_CLASSES], &c.range[NUM_CLASSES..]];
        for x in net.correction(&flop, range, &c.share) {
            assert!(x.abs() < 1e-5, "{x}");
        }
    }
}
