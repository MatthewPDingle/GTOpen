//! Small saves: a solve in about two bits a number.
//!
//! A full save (`save.rs`) holds every regret and every strategy sum as four
//! bytes, 8 bytes for each hand and action, so a flop takes gigabytes. What
//! a solve is opened for needs far less: how often each hand takes each
//! action. This module writes those shares in steps of about a tenth of a
//! percent and packs them, for the two-player and the three-player engine
//! (`PackedSolve`).
//!
//! What else a solve needs to go on is worked out again when it is read:
//!
//! * A strategy sum is the share times how often the hand gets to the
//!   decision times the weight of the rounds so far. The first two are the
//!   play itself, the third follows from the number of rounds.
//! * Regrets start as the shares times what the hand's regrets add up to, which
//!   is written to half an octave (`Street::sizes`). What an action was behind
//!   by is not kept: DCFR halves it every round, so the first few rounds find it
//!   again. The size has to be the hand's own. With one for all hands that play
//!   alike (`Holds::sizes`) an accurate solve got worse before it got better,
//!   as its regrets, and with them the play, moved too fast. Measured
//!   (2026-12-28, twelve turns, on to 0.4 times where they were): from 0.07% of
//!   the pot 1.25 times the rounds of the solve itself and never worse than at
//!   the start, against 1.4 times and up to 3.7 times worse on the way.
//!
//! Less than half a step is no step. The file also says how
//! many octaves below that such a share lies (`trace`), and its strategy sum
//! starts from the middle of the octave. The play is the same without it, but a
//! player model multiplies the shares it finds (`rake_to_target`): a hand that
//! folds once in 10,000 times can be made to fold, one that never does cannot.
//! Files for three players are without it (`Holds::traces`) up to 1.103, when
//! they had no such models. So are those of the fork that had small saves first.
//!
//! Only the branches the solver walks are written; the suits that mirror
//! them are filled in when they are looked at, as after a solve.
//!
//! The shares are packed with an arithmetic coder whose odds follow what the
//! same two ranks did in other suits. A hand that hardly gets to a decision
//! is kept in coarser steps. Writing and reading run through the same code
//! (`Coder`), so the two cannot disagree about it.
//!
//! The data is a list of blocks: one for the first street, then one for each
//! deal, holding the street after it for every card. Blocks of the last
//! street are packed and unpacked in parallel. A solve with a free villain
//! (`rnr.rs`) has a second list, of his play alone.

use std::{
    io::{Read, Write},
    sync::Arc,
};

use rayon::prelude::*;

use crate::{
    cfr::{Algorithm, Discounts},
    game::HandInfo,
    warm::MODEL_KEEP,
};

/// Steps a share is counted in, by how rarely a hand gets to the decision.
/// All of them divide evenly by 2 to 6 actions, so an even split is exact.
const STEPS: [u16; 3] = [960, 240, 60];
/// Where the coarser steps begin, in quarter bits behind the hand that gets
/// there most: 1/16 and 1/1024 as often.
const COARSER: [u16; 2] = [16, 40];
/// A hand that cannot be there: it holds a card that was dealt.
const GONE: u16 = u16::MAX;
/// The least an action nobody takes counts for in what gets behind it, so
/// that play behind it is still kept.
const LEAST_SHARE: f32 = 1.0 / 4096.0;
/// The least a hand counts for in a decision's sums, next to the hand that
/// gets there most, for each of `STEPS`. Every step of a rare hand must
/// survive 16-bit storage, so that saving a loaded solve again gives the same
/// file: that takes more than steps x (actions + 1) of the 65,535 there are.
const LEAST_ARRIVAL: [f32; 3] = [1.0 / 8.0, 1.0 / 32.0, 1.0 / 128.0];
/// How many octaves below half a step a share is told apart in, at most.
const TRACES: u8 = 5;
/// How far a hand's regrets may lie below the largest of its decision, in half
/// octaves: a thousandth, so that they too survive 16-bit storage.
const REGRET_SPAN: u8 = 20;
/// Up to how far off its guess a hand's regret size has odds of its own.
const SIZE_LEVELS: usize = 8;
/// Blocks packed or unpacked at once.
const BATCH: usize = 256;
/// The length that stands for the end of the blocks.
const END: u32 = u32::MAX;

/// What the walk needs to know about a node.
pub(crate) enum Step {
    Decision { player: usize, actions: usize },
    Deal,
    End,
}

/// A solve that can be packed: the two-player and the three-player engine.
pub(crate) trait PackedSolve: Sync {
    fn hands(&self) -> &[Vec<HandInfo>];
    fn weights(&self) -> &[Vec<f32>];
    fn step(&self, node: u32) -> Step;
    /// The node after action `a` of a decision.
    fn after(&self, node: u32, a: usize) -> u32;
    /// The cards the solver walks at a deal, with the node after each.
    fn deals(&self, node: u32, dealt: &[u8]) -> Vec<(u8, u32)>;
    /// Cards still to come at the start of the tree.
    fn to_come(&self) -> usize;
    /// Whether this player's decisions are packed. Those of one whose are not
    /// are only walked through.
    fn packs(&self, _player: usize) -> bool {
        true
    }
    /// The solved shares of a decision (what a lock says is not in them) and
    /// its regrets, both actions x hands.
    fn read(&self, node: u32, shares: &mut [f32], regrets: &mut [f32]);
    /// Strategy sums and regrets of a decision. Called once for each node,
    /// from several threads.
    fn write(&self, node: u32, sums: &[f32], regrets: &[f32]);
    fn lock(&self, node: u32) -> Option<&[f32]>;
}

// ---------------------------------------------------------------------------
// The coder
// ---------------------------------------------------------------------------

/// How likely the next bit is a 0: a quick average that learns from a few
/// bits and a slow one that comes closer in the long run.
#[derive(Clone, Copy)]
struct Odds([u16; 2]);

impl Odds {
    const EVEN: Odds = Odds([1 << 15; 2]);

    /// The chance of a 0 in 1/32768, never none and never all.
    #[inline(always)]
    fn of_zero(self) -> u32 {
        ((self.0[0] as u32 + self.0[1] as u32) >> 2).clamp(24, 32768 - 24)
    }

    #[inline(always)]
    fn learn(&mut self, bit: bool) {
        for (p, rate) in self.0.iter_mut().zip([4, 7]) {
            if bit {
                *p -= *p >> rate;
            } else {
                *p += (u16::MAX - *p) >> rate;
            }
        }
    }
}

/// Writes bits, or reads them: `bit` is what to write and is ignored by a
/// reader; what comes back is the bit either way.
trait Coder {
    fn bit(&mut self, odds: &mut Odds, bit: bool) -> bool;
    /// `n` bits (at most 16) nothing is known about.
    fn plain(&mut self, v: u32, n: u32) -> u32;
}

const TOP: u32 = 1 << 24;

struct Writer {
    low: u64,
    range: u32,
    held: u8,
    run: u64,
    out: Vec<u8>,
}

impl Writer {
    fn new() -> Writer {
        Writer {
            low: 0,
            range: u32::MAX,
            held: 0,
            run: 1,
            out: Vec::new(),
        }
    }

    fn shift(&mut self) {
        // a byte is certain once no carry can reach it any more
        if self.low < 0xff00_0000 || self.low > 0xffff_ffff {
            let carry = (self.low >> 32) as u8;
            let mut b = self.held;
            while self.run > 0 {
                self.out.push(b.wrapping_add(carry));
                b = 0xff;
                self.run -= 1;
            }
            self.held = (self.low >> 24) as u8;
        }
        self.run += 1;
        self.low = (self.low & 0x00ff_ffff) << 8;
    }

    #[inline(always)]
    fn settle(&mut self) {
        while self.range < TOP {
            self.range <<= 8;
            self.shift();
        }
    }

    fn finish(mut self) -> Vec<u8> {
        for _ in 0..5 {
            self.shift();
        }
        self.out
    }
}

impl Coder for Writer {
    #[inline(always)]
    fn bit(&mut self, odds: &mut Odds, bit: bool) -> bool {
        let bound = (self.range >> 15) * odds.of_zero();
        if bit {
            self.low += bound as u64;
            self.range -= bound;
        } else {
            self.range = bound;
        }
        odds.learn(bit);
        self.settle();
        bit
    }

    #[inline(always)]
    fn plain(&mut self, v: u32, n: u32) -> u32 {
        self.range >>= n;
        self.low += v as u64 * self.range as u64;
        self.settle();
        v
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
    code: u32,
    range: u32,
}

impl Reader<'_> {
    fn new(data: &[u8]) -> Reader<'_> {
        let mut r = Reader {
            data,
            at: 1,
            code: 0,
            range: u32::MAX,
        };
        for _ in 0..4 {
            r.code = r.code << 8 | r.byte();
        }
        r
    }

    /// Past the end come zeros: `at` tells the caller.
    #[inline(always)]
    fn byte(&mut self) -> u32 {
        let b = self.data.get(self.at).copied().unwrap_or(0);
        self.at += 1;
        b as u32
    }

    #[inline(always)]
    fn settle(&mut self) {
        while self.range < TOP {
            self.range <<= 8;
            self.code = self.code << 8 | self.byte();
        }
    }
}

impl Coder for Reader<'_> {
    #[inline(always)]
    fn bit(&mut self, odds: &mut Odds, _: bool) -> bool {
        let bound = (self.range >> 15) * odds.of_zero();
        let bit = self.code >= bound;
        if bit {
            self.code -= bound;
            self.range -= bound;
        } else {
            self.range = bound;
        }
        odds.learn(bit);
        self.settle();
        bit
    }

    #[inline(always)]
    fn plain(&mut self, _: u32, n: u32) -> u32 {
        self.range >>= n;
        let v = (self.code / self.range).min((1 << n) - 1);
        self.code -= v * self.range;
        self.settle();
        v
    }
}

// ---------------------------------------------------------------------------
// One decision
// ---------------------------------------------------------------------------

/// What a neighbouring hand did with an action: none, a third at most, two
/// thirds at most, more, all, or no such hand.
const DID: usize = 6;
/// The first action, the second, any later one.
const PLACE: usize = 3;
/// Levels of halving with odds of their own when a share is in between.
const LEVELS: u32 = 4;
/// What a neighbouring hand did with an action this one takes no step of: its
/// trace (0 is never), a step or more, or no such hand.
const LEFT: usize = TRACES as usize + 3;

/// How well the hands a regret size is guessed from agree: 0 to 3 half octaves
/// apart, one such hand, or none.
const AGREE: usize = 6;
/// Odds for one regret size: as guessed, above it, and further off than that.
const SIZE_ODDS: usize = 2 + SIZE_LEVELS;

/// The odds of one block. They start even and follow the block.
struct Model {
    none: Vec<Odds>,
    all: Vec<Odds>,
    between: Vec<Odds>,
    traces: Vec<Odds>,
    sizes: Vec<Odds>,
}

impl Model {
    fn new() -> Model {
        Model {
            none: vec![Odds::EVEN; DID * DID * PLACE * 2 * STEPS.len()],
            all: vec![Odds::EVEN; DID * DID * PLACE * 2 * STEPS.len()],
            between: vec![Odds::EVEN; (DID * DID * PLACE) << LEVELS],
            traces: vec![Odds::EVEN; LEFT * LEFT * (TRACES as usize + 1)],
            sizes: vec![Odds::EVEN; AGREE * 2 * SIZE_ODDS],
        }
    }
}

#[inline(always)]
fn did(share: u16, steps: u16) -> usize {
    if share == 0 {
        0
    } else if share == steps {
        4
    } else {
        1 + share as usize * 3 / steps as usize
    }
}

/// A share strictly between nothing and `left`, by halving what it can be.
#[inline(always)]
fn between<C: Coder>(c: &mut C, odds: &mut [Odds], v: u16, left: u16) -> u16 {
    let (mut lo, mut hi) = (1u16, left - 1);
    let mut at = 1usize;
    while lo < hi && at < 1 << LEVELS {
        let mid = lo + (hi - lo) / 2;
        let upper = c.bit(&mut odds[at], v > mid);
        if upper {
            lo = mid + 1;
        } else {
            hi = mid;
        }
        at = at * 2 + upper as usize;
    }
    // what is left is as good as even
    while lo < hi {
        let n = (hi - lo + 1).ilog2();
        let span = 1u16 << n;
        if (hi - lo + 1).is_power_of_two() {
            lo += c.plain(v.wrapping_sub(lo) as u32 & (span as u32 - 1), n) as u16;
            hi = lo;
        } else {
            let mid = lo + (hi - lo) / 2;
            if c.plain((v > mid) as u32, 1) == 1 {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
    }
    lo
}

/// Shares of `steps` out of a hand's frequencies, adding up to `steps`.
/// `rest` is room for as many numbers as `out`.
fn round(freq: impl Fn(usize) -> f32, steps: u16, out: &mut [u16], rest: &mut [f32]) {
    let mut left = steps as i32;
    for (a, (v, r)) in out.iter_mut().zip(rest.iter_mut()).enumerate() {
        let x = (freq(a) * steps as f32).clamp(0.0, steps as f32);
        *v = x as u16;
        *r = x - *v as f32;
        left -= *v as i32;
    }
    while left != 0 {
        let by = |a: &usize, b: &usize| rest[*a].total_cmp(&rest[*b]);
        if left > 0 {
            let a = (0..out.len()).max_by(by).unwrap();
            out[a] += 1;
            rest[a] -= 1.0;
            left -= 1;
        } else {
            let a = (0..out.len()).filter(|&a| out[a] > 0).min_by(by).unwrap();
            out[a] -= 1;
            rest[a] += 1.0;
            left += 1;
        }
    }
}

/// How many levels the traces of a hand have that counts for `part` in a
/// decision's sums, next to the hand that gets there most. Of the 65,535 steps
/// of 16-bit storage a step of the latter is 68. The middle of every level is
/// 1.6 of them or more: from there on it rounds to a number of the same level,
/// so that saving a loaded solve again gives the same file.
fn trace_levels(part: f32, most: f32) -> u8 {
    let deep = |&t: &u8| part * 32.0 >= most * (1u32 << t) as f32;
    (1..=TRACES).filter(deep).count() as u8
}

/// The level of a share of `x` steps that comes to no step: 1 from a quarter of
/// one up, 2 from an eighth, and so on. The last of the hand's `levels` is for
/// all that is rarer, and 0 for what the hand never does.
fn trace(x: f32, levels: u8) -> u8 {
    if x <= 0.0 {
        return 0;
    }
    let within = |&t: &u8| x * (2u32 << t) as f32 >= 1.0;
    (1..levels).find(within).unwrap_or(levels)
}

/// The steps a trace stands for: the middle of its octave.
fn trace_steps(level: u8) -> f32 {
    match level {
        0 => 0.0,
        t => 0.75 / (1u32 << t) as f32,
    }
}

/// How many quarter bits rarer a hand gets behind an action with this share:
/// `COST[k][v]` for `STEPS[k]`. Whole numbers, so that every computer
/// chooses the same steps.
struct Costs([Vec<u16>; 3]);

impl Costs {
    fn new() -> Costs {
        Costs(STEPS.map(|steps| {
            let whole = (steps as u128).pow(4);
            (0..=steps)
                .map(|v| match v {
                    0 => 48,
                    _ => {
                        let v = (v as u128).pow(4);
                        (0..48).rev().find(|&k| v << k <= whole).unwrap_or(0)
                    }
                })
                .collect()
        }))
    }
}

/// Which hands come up next to one another: hands of the same two ranks,
/// suited or not, share a class.
fn classes(hands: &[HandInfo]) -> Vec<u16> {
    hands
        .iter()
        .map(|h| {
            let (a, b) = ((h.c1 / 4) as u16, (h.c2 / 4) as u16);
            let suited = (h.c1 % 4 == h.c2 % 4) as u16;
            (a.max(b) * 13 + a.min(b)) * 2 + suited
        })
        .collect()
}

/// The hands to go by for the next one: the last two of its class. The first
/// of a class goes by the last hand of any.
struct Near {
    seen: Vec<[u16; 2]>,
    last: u16,
}

impl Near {
    /// No such hand.
    const NONE: u16 = u16::MAX;

    fn new() -> Near {
        Near {
            seen: vec![[Near::NONE; 2]; 13 * 13 * 2],
            last: Near::NONE,
        }
    }

    /// The two for hand `h`, which the ones after it will go by.
    fn next(&mut self, class: u16, h: usize) -> [u16; 2] {
        let seen = &mut self.seen[class as usize];
        let near = match seen[0] {
            Near::NONE => [self.last, Near::NONE],
            _ => *seen,
        };
        *seen = [h as u16, seen[0]];
        self.last = h as u16;
        near
    }
}

// ---------------------------------------------------------------------------
// The walk
// ---------------------------------------------------------------------------

/// How a player's hands get to a node.
#[derive(Clone)]
struct Arrival {
    /// Quarter bits rarer than at the start (`Costs`), `GONE` when blocked.
    lost: Vec<u16>,
    /// The same as a share, with the range's own weight in it.
    part: Vec<f32>,
}

/// A street to pack or unpack: from the start of the tree, or behind a deal.
struct Job {
    node: u32,
    dealt: Vec<u8>,
    arrival: Vec<Arc<Arrival>>,
}

/// What a file says beside the shares.
#[derive(Clone, Copy)]
pub(crate) struct Holds {
    /// How rare the rarest actions are (`trace`).
    pub traces: bool,
    /// How large each hand's regrets are. Files of the fork that had small
    /// saves first have one size for all hands that play alike (`group`). They
    /// are read and not written.
    pub sizes: bool,
    /// Leave out the last street (the river, when the root is a flop or turn).
    pub skip_last: bool,
}

/// What both directions share.
struct Shared<'a, S> {
    solve: &'a S,
    classes: Vec<Vec<u16>>,
    costs: Costs,
    /// The weight of all rounds so far in a strategy sum.
    rounds: f32,
    holds: Holds,
}

/// The walk through one block.
struct Street<'a, S, C> {
    of: &'a Shared<'a, S>,
    coder: C,
    model: Model,
    /// The deals the street ends in.
    next: Vec<Job>,
    /// Whether the coder reads, so that the solve is filled in.
    fill: bool,
}

impl<S: PackedSolve, C: Coder> Street<'_, S, C> {
    fn walk(&mut self, node: u32, dealt: &[u8], arrival: &[Arc<Arrival>]) {
        match self.of.solve.step(node) {
            Step::Decision { player, actions } if !self.of.solve.packs(player) => {
                for a in 0..actions {
                    self.walk(self.of.solve.after(node, a), dealt, arrival);
                }
            }
            Step::Decision { player, actions } => {
                let (shares, kind) = self.decision(node, player, actions, &arrival[player]);
                let nh = arrival[player].lost.len();
                let lock = self.of.solve.lock(node);
                for a in 0..actions {
                    let mut arrival = arrival.to_vec();
                    let mine = Arc::make_mut(&mut arrival[player]);
                    for h in 0..nh {
                        if mine.lost[h] == GONE {
                            continue;
                        }
                        let (v, k) = (shares[a * nh + h], kind[h] as usize);
                        mine.lost[h] += self.of.costs.0[k][v as usize];
                        let part = match lock {
                            Some(l) => l[a * nh + h],
                            None => v as f32 / STEPS[k] as f32,
                        };
                        mine.part[h] *= part.max(LEAST_SHARE);
                    }
                    self.walk(self.of.solve.after(node, a), dealt, &arrival);
                }
            }
            Step::Deal => self.next.push(Job {
                node,
                dealt: dealt.to_vec(),
                arrival: arrival.to_vec(),
            }),
            Step::End => {}
        }
    }

    /// Pack or unpack one decision; returns its shares (actions x hands) and
    /// which steps each hand's are counted in.
    fn decision(
        &mut self,
        node: u32,
        player: usize,
        na: usize,
        arrival: &Arrival,
    ) -> (Vec<u16>, Vec<u8>) {
        let nh = arrival.lost.len();
        let most = arrival.lost.iter().copied().min().unwrap_or(GONE);
        let kind: Vec<u8> = (arrival.lost.iter())
            .map(|&l| {
                COARSER
                    .iter()
                    .filter(|&&c| l.saturating_sub(most) > c)
                    .count() as u8
            })
            .collect();
        let live = |h: usize| arrival.lost[h] != GONE;
        // what each hand counts for in the decision's sums
        let often = arrival.part.iter().copied().fold(0f32, f32::max);
        let part = |h: usize| arrival.part[h].max(often * LEAST_ARRIVAL[kind[h] as usize]);
        // only the finest steps have traces: the other hands hardly get here
        let levels: Vec<u8> = (0..nh)
            .map(|h| match self.of.holds.traces && kind[h] == 0 && live(h) {
                true => trace_levels(part(h), often),
                false => 0,
            })
            .collect();
        let (mut shares, mut traces) = (vec![0u16; na * nh], vec![0u8; na * nh]);
        let (mut freq, mut regrets) = (vec![0f32; na * nh], vec![0f32; na * nh]);
        if !self.fill {
            self.of.solve.read(node, &mut freq, &mut regrets);
            let (mut own, mut rest) = (vec![0u16; na], vec![0f32; na]);
            for h in (0..nh).filter(|&h| live(h)) {
                let steps = STEPS[kind[h] as usize];
                let share = |a: usize| freq[a * nh + h];
                if levels[h] == 0 {
                    round(share, steps, &mut own, &mut rest);
                } else {
                    // less than half a step has no part in the rounding: on
                    // top of the whole steps of a loaded solve it would take
                    // one of them
                    let whole = |a: usize| match share(a) * steps as f32 >= 0.5 {
                        true => share(a),
                        false => 0.0,
                    };
                    let all: f32 = (0..na).map(whole).sum();
                    round(|a| whole(a) / all, steps, &mut own, &mut rest);
                }
                for (a, v) in own.iter().enumerate() {
                    shares[a * nh + h] = *v;
                    if *v == 0 && levels[h] > 0 {
                        traces[a * nh + h] = trace(share(a) * steps as f32, levels[h]);
                    }
                }
            }
        }
        if na > 1 {
            self.hands(player, na, &kind, arrival, &mut shares);
            self.traces(player, &levels, &shares, &mut traces);
        } else {
            for h in (0..nh).filter(|&h| live(h)) {
                shares[h] = STEPS[kind[h] as usize];
            }
        }
        let groups: Vec<u8> = (0..nh)
            .map(|h| match live(h) {
                true => group(&shares, h, nh, STEPS[kind[h] as usize]) as u8,
                false => 0,
            })
            .collect();
        let sizes = if self.of.holds.sizes {
            let mut codes = vec![0u8; nh];
            if !self.fill {
                for h in (0..nh).filter(|&h| live(h)) {
                    let all = (h..na * nh).step_by(nh);
                    codes[h] = regret_code(all.map(|i| regrets[i].max(0.0) as f64).sum());
                }
            }
            self.sizes(player, arrival, &groups, &mut codes);
            codes
        } else {
            let usual: Vec<u8> = (0..=na).map(|_| self.coder.plain(0, 8) as u8).collect();
            groups.iter().map(|&g| usual[g as usize]).collect()
        };
        if self.fill {
            for h in (0..nh).filter(|&h| live(h)) {
                let steps = STEPS[kind[h] as usize] as f32;
                let sum = part(h) * self.of.rounds;
                let regret = regret_size(sizes[h]);
                for i in (h..na * nh).step_by(nh) {
                    let v = shares[i] as f32;
                    freq[i] = (v + trace_steps(traces[i])) / steps * sum;
                    regrets[i] = v / steps * regret;
                }
            }
            self.of.solve.write(node, &freq, &regrets);
        }
        (shares, kind)
    }

    fn hands(&mut self, player: usize, na: usize, kind: &[u8], at: &Arrival, shares: &mut [u16]) {
        let nh = kind.len();
        let classes = &self.of.classes[player];
        let mut near = Near::new();
        let model = &mut self.model;
        let c = &mut self.coder;
        for h in 0..nh {
            if at.lost[h] == GONE {
                continue;
            }
            let k = kind[h] as usize;
            let steps = STEPS[k];
            let near = near.next(classes[h], h);
            let mut left = steps;
            for a in 0..na - 1 {
                if left == 0 {
                    shares[a * nh + h] = 0;
                    continue;
                }
                let mut ctx = 0;
                for n in near {
                    ctx = ctx * DID
                        + match n {
                            Near::NONE => DID - 1,
                            n => did(
                                shares[a * nh + n as usize],
                                STEPS[kind[n as usize] as usize],
                            ),
                        };
                }
                let v = &mut shares[a * nh + h];
                ctx = ctx * PLACE + a.min(PLACE - 1);
                let flag = (ctx * 2 + (left == steps) as usize) * STEPS.len() + k;
                *v = if c.bit(&mut model.none[flag], *v == 0) {
                    0
                } else if left == 1 || c.bit(&mut model.all[flag], *v == left) {
                    left
                } else {
                    between(
                        c,
                        &mut model.between[ctx << LEVELS..][..1 << LEVELS],
                        *v,
                        left,
                    )
                };
                left -= *v;
            }
            shares[(na - 1) * nh + h] = left;
        }
    }

    /// Pack or unpack how large each hand's regrets are (`regret_code`): how far
    /// below the largest of the decision, guessed from the hands like it. `at`
    /// says who is there and `groups` who plays alike.
    fn sizes(&mut self, player: usize, at: &Arrival, groups: &[u8], codes: &mut [u8]) {
        let top = codes.iter().copied().max().unwrap_or(0);
        let top = self.coder.plain(top as u32, 8) as u8;
        if top == 0 {
            // no round was played: nobody has any
            codes.fill(0);
            return;
        }
        let classes = &self.of.classes[player];
        let mut near = Near::new();
        // no code goes down to 0, which stands for none at all
        let lowest = REGRET_SPAN.min(top - 1) as i32;
        let mut below = vec![0i32; codes.len()];
        for h in (0..codes.len()).filter(|&h| at.lost[h] != GONE) {
            let near = near.next(classes[h], h);
            let known = |n: u16| below[n as usize];
            let (guess, agree) = match near {
                [Near::NONE, _] => (0, AGREE - 1),
                [a, Near::NONE] => (known(a), AGREE - 2),
                [a, b] => {
                    let apart = known(a).abs_diff(known(b)) as usize;
                    ((known(a) + known(b) + 1) / 2, apart.min(AGREE - 3))
                }
            };
            let alike = near[0] != Near::NONE && groups[near[0] as usize] == groups[h];
            let odds = &mut self.model.sizes[(agree * 2 + alike as usize) * SIZE_ODDS..];
            let c = &mut self.coder;
            let v = ((top - codes[h]) as i32).min(lowest) - guess;
            let mut off = 0;
            if !c.bit(&mut odds[0], v == 0) {
                // one way only where the other has no room
                let up = guess < lowest && (guess == 0 || c.bit(&mut odds[1], v > 0));
                let most = if up { lowest - guess } else { guess };
                off = 1;
                while off < most {
                    let odds = &mut odds[1 + (off as usize).min(SIZE_LEVELS)];
                    if !c.bit(odds, v.abs() > off) {
                        break;
                    }
                    off += 1;
                }
                if !up {
                    off = -off;
                }
            }
            below[h] = guess + off;
            codes[h] = top - below[h] as u8;
        }
    }

    /// Pack or unpack the traces of what comes to no step. `levels` is how many
    /// each hand has, 0 for one without.
    fn traces(&mut self, player: usize, levels: &[u8], shares: &[u16], traces: &mut [u8]) {
        let nh = levels.len();
        let classes = &self.of.classes[player];
        let mut near = Near::new();
        for h in (0..nh).filter(|&h| levels[h] > 0) {
            let near = near.next(classes[h], h);
            for at in (0..shares.len()).step_by(nh) {
                if shares[at + h] > 0 {
                    continue;
                }
                let mut ctx = 0;
                for n in near {
                    ctx = ctx * LEFT
                        + match n {
                            Near::NONE => LEFT - 1,
                            n if shares[at + n as usize] > 0 => LEFT - 2,
                            n => traces[at + n as usize] as usize,
                        };
                }
                let odds = TRACES as usize + 1;
                let odds = &mut self.model.traces[ctx * odds..][..odds];
                let v = &mut traces[at + h];
                // never, or else from the rarest on
                *v = if self.coder.bit(&mut odds[0], *v == 0) {
                    0
                } else {
                    let mut level = levels[h];
                    while level > 1 && !self.coder.bit(&mut odds[level as usize], *v == level) {
                        level -= 1;
                    }
                    level
                };
            }
        }
    }
}

/// Which hands play alike, so that their regrets are likely to be of a size:
/// those that (nearly) always take the same action, by that action, and those
/// that mix.
fn group(shares: &[u16], h: usize, nh: usize, steps: u16) -> usize {
    let na = shares.len() / nh;
    (0..na)
        .find(|&a| shares[a * nh + h] as u32 * 16 >= steps as u32 * 15)
        .unwrap_or(na)
}

/// How large regrets are in one byte, in half octaves.
fn regret_code(sum: f64) -> u8 {
    if !(sum > 0.0 && sum.is_finite()) {
        return 0;
    }
    ((sum.log2() * 2.0).round() + 128.0).clamp(1.0, 255.0) as u8
}

fn regret_size(code: u8) -> f32 {
    match code {
        0 => 0.0,
        c => 2f32.powf((c as f32 - 128.0) / 2.0),
    }
}

impl<S: PackedSolve> Shared<'_, S> {
    fn new(solve: &S, algo: Algorithm, iteration: u32, holds: Holds) -> Shared<'_, S> {
        let cards = 5 - solve.to_come();
        let rounds = match iteration {
            // a solve that begins again against a player model still plays its
            // old averages: they weigh what the restart left them
            0 => MODEL_KEEP as f64,
            n => (1..=n).fold(0f64, |w, t| {
                w * Discounts::for_solve(algo, cards, t).strat as f64 + 1.0
            }),
        };
        Shared {
            solve,
            classes: solve.hands().iter().map(|h| classes(h)).collect(),
            costs: Costs::new(),
            rounds: rounds as f32,
            holds,
        }
    }

    fn start(&self) -> Job {
        Job {
            node: 0,
            dealt: Vec::new(),
            arrival: (self.solve.weights().iter())
                .map(|w| {
                    Arc::new(Arrival {
                        lost: vec![0; w.len()],
                        part: w.clone(),
                    })
                })
                .collect(),
        }
    }

    /// Whether the street behind this job is the last one.
    fn is_last(&self, job: &Job) -> bool {
        job.dealt.len() + 1 >= self.solve.to_come()
    }

    fn block<C: Coder>(&self, job: &Job, coder: C, fill: bool) -> (C, Vec<Job>) {
        let mut street = Street {
            of: self,
            coder,
            model: Model::new(),
            next: Vec::new(),
            fill,
        };
        if let Step::Deal = self.solve.step(job.node) {
            for (card, node) in self.solve.deals(job.node, &job.dealt) {
                let mut arrival = job.arrival.clone();
                for (hands, at) in self.solve.hands().iter().zip(&mut arrival) {
                    let at = Arc::make_mut(at);
                    for (h, hand) in hands.iter().enumerate() {
                        if hand.mask >> card & 1 == 1 {
                            at.lost[h] = GONE;
                            at.part[h] = 0.0;
                        }
                    }
                }
                let mut dealt = job.dealt.clone();
                dealt.push(card);
                street.walk(node, &dealt, &arrival);
            }
        } else {
            street.walk(job.node, &job.dealt, &job.arrival);
        }
        (street.coder, street.next)
    }

    fn pack(&self, job: &Job) -> (Vec<u8>, Vec<Job>) {
        let (coder, next) = self.block(job, Writer::new(), false);
        (coder.finish(), next)
    }

    fn unpack(&self, job: &Job, data: &[u8]) -> Result<Vec<Job>, String> {
        let (coder, next) = self.block(job, Reader::new(data), true);
        if coder.at != data.len() {
            return Err("the save does not fit its tree".into());
        }
        Ok(next)
    }

    fn write(&self, job: &Job, w: &mut impl Write) -> Result<(), String> {
        let (data, next) = self.pack(job);
        put_block(w, &data)?;
        if next.first().is_some_and(|j| self.is_last(j)) {
            if !self.holds.skip_last {
                for batch in next.chunks(BATCH) {
                    let done: Vec<Vec<u8>> = batch.par_iter().map(|j| self.pack(j).0).collect();
                    for data in done {
                        put_block(w, &data)?;
                    }
                }
            }
        } else {
            for job in &next {
                self.write(job, w)?;
            }
        }
        Ok(())
    }

    fn read(&self, job: &Job, r: &mut impl Read) -> Result<(), String> {
        let next = self.unpack(job, &get_block(r)?.ok_or(SHORT)?)?;
        if next.first().is_some_and(|j| self.is_last(j)) {
            if !self.holds.skip_last {
                for batch in next.chunks(BATCH) {
                    let data = (batch.iter())
                        .map(|_| get_block(r)?.ok_or(SHORT.to_string()))
                        .collect::<Result<Vec<_>, String>>()?;
                    batch
                        .par_iter()
                        .zip(&data)
                        .try_for_each(|(j, d)| self.unpack(j, d).map(drop))?;
                }
            }
        } else {
            for job in &next {
                self.read(job, r)?;
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// The file
// ---------------------------------------------------------------------------

const SHORT: &str = "the save is cut short";

/// FNV-1a: a flipped bit would otherwise unpack into a wrong strategy.
fn checksum(data: &[u8]) -> u32 {
    data.iter().fold(0x811c_9dc5, |h, &b| {
        (h ^ b as u32).wrapping_mul(0x0100_0193)
    })
}

pub(crate) fn put_block(w: &mut impl Write, data: &[u8]) -> Result<(), String> {
    let len = u32::try_from(data.len()).map_err(|_| "a block of the save is too large")?;
    w.write_all(&len.to_le_bytes())
        .and_then(|()| w.write_all(&checksum(data).to_le_bytes()))
        .and_then(|()| w.write_all(data))
        .map_err(|e| e.to_string())
}

pub(crate) fn put_end(w: &mut impl Write) -> Result<(), String> {
    w.write_all(&END.to_le_bytes()).map_err(|e| e.to_string())
}

/// The next block, or `None` at the end of the list.
pub(crate) fn get_block(r: &mut impl Read) -> Result<Option<Vec<u8>>, String> {
    let mut word = || {
        let mut b = [0u8; 4];
        r.read_exact(&mut b).map_err(|_| SHORT)?;
        Ok::<u32, String>(u32::from_le_bytes(b))
    };
    let len = word()?;
    if len == END {
        return Ok(None);
    }
    let sum = word()?;
    // no trust in a length that is wrong: read what is there
    let mut data = Vec::new();
    r.take(len as u64)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() != len as usize {
        return Err(SHORT.into());
    }
    if checksum(&data) != sum {
        return Err("the save is damaged".into());
    }
    Ok(Some(data))
}

/// Pack `solve` after `iteration` rounds of `algo`, with `traces` or without.
pub(crate) fn write<S: PackedSolve>(
    solve: &S,
    algo: Algorithm,
    iteration: u32,
    traces: bool,
    w: &mut impl Write,
) -> Result<(), String> {
    write_with(
        solve,
        algo,
        iteration,
        Holds {
            traces,
            sizes: true,
            skip_last: false,
        },
        w,
    )
}

/// Pack `solve` with explicit [`Holds`] flags (e.g. `skip_last` for `no_rivers`).
pub(crate) fn write_with<S: PackedSolve>(
    solve: &S,
    algo: Algorithm,
    iteration: u32,
    holds: Holds,
    w: &mut impl Write,
) -> Result<(), String> {
    let of = Shared::new(solve, algo, iteration, holds);
    of.write(&of.start(), w)?;
    w.write_all(&END.to_le_bytes()).map_err(|e| e.to_string())
}

/// Fill the empty `solve` with what `write` packed. After the last list of a
/// file comes `at_end`.
pub(crate) fn read<S: PackedSolve>(
    solve: &S,
    algo: Algorithm,
    iteration: u32,
    holds: Holds,
    r: &mut impl Read,
) -> Result<(), String> {
    let of = Shared::new(solve, algo, iteration, holds);
    of.read(&of.start(), r)?;
    match get_block(r)? {
        None => Ok(()),
        Some(_) => Err("the save does not fit its tree".into()),
    }
}

/// Whether all blocks of `lists` lists are there and undamaged, without
/// unpacking them, and nothing else is.
pub(crate) fn check(r: &mut impl Read, lists: usize) -> Result<(), String> {
    for _ in 0..lists {
        while get_block(r)?.is_some() {}
    }
    at_end(r)
}

/// Nothing follows the last list.
pub(crate) fn at_end(r: &mut impl Read) -> Result<(), String> {
    match r.read(&mut [0u8; 1]).map_err(|e| e.to_string())? {
        0 => Ok(()),
        _ => Err("the save is damaged".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same numbers on every run.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, n: u32) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 33) as u32) % n
        }
    }

    /// Runs `with` on a writer and on a reader of what was written.
    fn both(mut with: impl FnMut(&mut dyn FnMut(&mut Odds, bool) -> bool)) -> usize {
        let mut w = Writer::new();
        with(&mut |o, b| w.bit(o, b));
        let data = w.finish();
        let mut r = Reader::new(&data);
        with(&mut |o, b| {
            assert_eq!(r.bit(o, false), b);
            b
        });
        assert_eq!(r.at, data.len());
        data.len()
    }

    #[test]
    fn bits_come_back_and_likely_ones_cost_little() {
        for one_in in [2u32, 10, 1000, 100_000] {
            let len = both(|bit| {
                let mut dice = Dice(one_in as u64);
                let mut odds = Odds::EVEN;
                for _ in 0..100_000 {
                    bit(&mut odds, dice.roll(one_in) == 0);
                }
            });
            let p = 1.0 / one_in as f64;
            let least = -(p * p.log2() + (1.0 - p) * (1.0 - p).log2()) * 100_000.0 / 8.0;
            assert!(
                (len as f64) < least * 1.08 + 60.0,
                "1 in {one_in}: {len} bytes, {least:.0} at best"
            );
        }
    }

    #[test]
    fn a_carry_reaches_back_over_full_bytes() {
        // the upper end of the range, again and again, makes long runs of 0xff
        for n in 1..400 {
            let mut w = Writer::new();
            for _ in 0..n {
                w.plain(255, 8);
            }
            w.plain(1, 1);
            for i in 0..50 {
                w.plain(i, 16);
            }
            let data = w.finish();
            let mut r = Reader::new(&data);
            for _ in 0..n {
                assert_eq!(r.plain(0, 8), 255);
            }
            assert_eq!(r.plain(0, 1), 1);
            for i in 0..50 {
                assert_eq!(r.plain(0, 16), i);
            }
            assert_eq!(r.at, data.len());
        }
    }

    #[test]
    fn every_share_in_between_comes_back() {
        let all = || (2..=960u16).flat_map(|left| (1..left).step_by(7).map(move |v| (v, left)));
        let mut odds = vec![Odds::EVEN; 1 << LEVELS];
        let mut w = Writer::new();
        for (v, left) in all() {
            assert_eq!(between(&mut w, &mut odds, v, left), v);
        }
        let data = w.finish();
        let mut odds = vec![Odds::EVEN; 1 << LEVELS];
        let mut r = Reader::new(&data);
        for (v, left) in all() {
            assert_eq!(between(&mut r, &mut odds, 0, left), v, "of {left}");
        }
        assert_eq!(r.at, data.len());
    }

    #[test]
    fn rounded_shares_add_up_and_stay_close() {
        let mut dice = Dice(7);
        for _ in 0..20_000 {
            let na = 1 + dice.roll(7) as usize;
            let raw: Vec<f32> = (0..na).map(|_| dice.roll(1000).pow(3) as f32).collect();
            let sum: f32 = raw.iter().sum::<f32>().max(1.0);
            let freq: Vec<f32> = match raw.iter().sum::<f32>() {
                0.0 => vec![1.0 / na as f32; na],
                _ => raw.iter().map(|x| x / sum).collect(),
            };
            for steps in STEPS {
                let mut out = vec![0u16; na];
                round(|a| freq[a], steps, &mut out, &mut vec![0.0; na]);
                assert_eq!(out.iter().sum::<u16>(), steps);
                for (f, v) in freq.iter().zip(&out) {
                    let off = (f * steps as f32 - *v as f32).abs();
                    assert!(off < 1.01, "{f} of {steps} became {v}");
                }
            }
        }
        // an even split is exact, whatever a third is in a float
        for na in 2..=6 {
            let mut out = vec![0u16; na];
            round(|_| 1.0 / na as f32, 960, &mut out, &mut vec![0.0; na]);
            assert!(out.iter().all(|&v| v as usize * na == 960), "{out:?}");
        }
    }

    #[test]
    fn a_trace_is_the_octave_below_half_a_step() {
        // from the one that gets there most down to an eighth of it
        assert_eq!(trace_levels(3.0, 3.0), TRACES);
        assert_eq!(trace_levels(1.4, 3.0), TRACES - 2);
        assert_eq!(trace_levels(3.0 * LEAST_ARRIVAL[0], 3.0), 2);
        for (x, level) in [(0.6, 1), (0.25, 1), (0.249, 2), (0.125, 2), (0.0157, 5)] {
            assert_eq!(trace(x, TRACES), level, "{x}");
            assert_eq!(trace(x, 2), level.min(2), "{x} of two levels");
        }
        assert_eq!((trace(1e-30, TRACES), trace(1e-30, 2)), (TRACES, 2));
        assert_eq!((trace(0.0, TRACES), trace_steps(0)), (0, 0.0));
    }

    /// 16-bit storage keeps a decision's sums as whole numbers up to 65,535 for
    /// the largest. Every trace comes out of that as the level it went in.
    #[test]
    fn a_trace_comes_back_from_16_bits() {
        for i in 0..=7000 {
            let part = LEAST_ARRIVAL[0] + i as f32 / 8000.0;
            // the largest sum is what the most frequent hand does most
            for largest in [1.0, 0.9, 0.7, 0.55, 0.5, 0.35, 0.2] {
                let step = 65535.0 / STEPS[0] as f32 * part / largest;
                let levels = trace_levels(part, 1.0);
                assert!(levels >= 2);
                for level in 1..=levels {
                    let kept = (trace_steps(level) * step).round() / step;
                    // the whole steps are rounded too, and the shares add up to 1
                    for off in [0.998, 1.0, 1.002] {
                        let back = trace(kept * off, levels);
                        assert_eq!(back, level, "{part} of {largest}: {kept} steps");
                    }
                }
            }
        }
    }

    #[test]
    fn a_rarer_action_costs_more_quarter_bits() {
        let costs = Costs::new();
        for (steps, cost) in STEPS.iter().zip(&costs.0) {
            assert_eq!(cost.len(), *steps as usize + 1);
            assert!(cost.windows(2).all(|w| w[0] >= w[1]));
            assert_eq!((cost[0], cost[*steps as usize]), (48, 0));
            // half the time is one bit, a quarter two
            assert_eq!(cost[*steps as usize / 2], 4);
            assert_eq!(cost[*steps as usize / 4], 8);
        }
    }

    #[test]
    fn the_size_of_regrets_fits_in_a_byte() {
        for x in [1e-12, 3e-4, 0.7, 1.0, 55.0, 1e9] {
            let back = regret_size(regret_code(x)) as f64;
            assert!((back / x).log2().abs() <= 0.2501, "{x} became {back}");
        }
        for x in [0.0, -1.0, f64::NAN] {
            assert_eq!(regret_size(regret_code(x)), 0.0);
        }
    }

    #[test]
    fn blocks_are_checked() {
        let mut file = Vec::new();
        put_block(&mut file, b"one").unwrap();
        put_block(&mut file, b"").unwrap();
        let open = file.clone();
        file.extend(END.to_le_bytes());
        let lists = |file: &[u8], n| check(&mut &file[..], n);
        let check = |file: &[u8]| lists(file, 1);
        check(&file).unwrap();
        assert_eq!(check(&open).unwrap_err(), SHORT);
        for cut in 0..file.len() {
            assert!(check(&file[..cut]).is_err(), "cut at {cut}");
        }
        let mut bad = file.clone();
        bad[9] ^= 4; // inside "one"
        assert_eq!(check(&bad).unwrap_err(), "the save is damaged");
        let more = [&file[..], b"!"].concat();
        assert_eq!(check(&more).unwrap_err(), "the save is damaged");
        // a second list, where the header says so and only there
        let two = [&file[..], &file].concat();
        lists(&two, 2).unwrap();
        assert_eq!(lists(&two, 1).unwrap_err(), "the save is damaged");
        assert_eq!(lists(&file, 2).unwrap_err(), SHORT);
        // a length far past the end is not believed
        bad = file;
        bad[3] = 0x7f;
        assert_eq!(check(&bad).unwrap_err(), SHORT);
    }
}
