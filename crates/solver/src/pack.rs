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
//!   is written to half an octave (`Desk::sizes`). What an action was behind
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
//! street are packed and unpacked in parallel, and on a flop the turn cards of
//! the next deal beside them. A solve with a free villain (`rnr.rs`) has a
//! second list, of his play alone.
//!
//! A flop has hundreds of thousands of decisions, with hundreds of hands each,
//! so what is done for one hand counts. Whatever can be is worked out for many
//! hands at once, in plain loops over lists of numbers that the compiler makes
//! vector code of (`Desk`). The coder has to take one bit after the other: it
//! branches where a processor can guess the bit, and does not where it cannot.

use std::{
    hint::select_unpredictable as pick,
    io::{Read, Write},
    mem::take,
    ops::Range,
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
/// Blocks of the last street that are packed or unpacked at once.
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
    /// its regrets, both actions x hands. Before that both are zeros, for a
    /// solve that has no regrets to say.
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
/// bits and a slow one that comes closer in the long run, in the lower and the
/// upper half of one number.
#[derive(Clone, Copy, Debug)]
struct Odds(u32);

impl Odds {
    const EVEN: Odds = Odds(0x8000_8000);

    /// The chance of a 0 in 1/32768. Never none and never all: an average stops
    /// 15 or 127 short of its end, where the next step rounds to nothing.
    #[inline(always)]
    fn of_zero(self) -> u32 {
        ((self.0 & 0xffff) + (self.0 >> 16)) >> 2
    }

    /// The quick one goes a 16th of the way and the slow one a 128th.
    #[inline(always)]
    fn learn(&mut self, bit: bool) {
        // the way up is the way down of what is missing to the top
        let turn = (bit as u32).wrapping_sub(1);
        let x = self.0 ^ turn;
        self.0 = (x - (x >> 4 & 0x0fff) - (x >> 7 & 0x01ff_0000)) ^ turn;
    }
}

/// Writes bits, or reads them: `bit` is what to write and is ignored by a
/// reader; what comes back is the bit either way.
trait Coder: Default {
    const READS: bool;
    /// A bit that mostly goes one way.
    fn bit(&mut self, odds: &mut Odds, bit: bool) -> bool;
    /// `n` bits (at most 16) nothing is known about.
    fn plain(&mut self, v: u32, n: u32) -> u32;
    /// A share strictly between nothing and all `STEPS[k]`: what `between`
    /// does, by tables.
    fn share(&mut self, odds: &mut Line, v: u16, k: usize) -> u16;
    /// Make room for so many bytes more: two for a `bit` at the most, and one
    /// for up to 8 `plain` ones.
    fn room(&mut self, _bytes: usize) {}
}

const TOP: u32 = 1 << 24;

#[derive(Default)]
struct Writer {
    low: u64,
    range: u32,
    /// The last `len` bytes, each with what it still carries over to the one
    /// before it on top.
    out: Vec<u16>,
    len: usize,
    /// All bytes before those.
    done: Vec<u8>,
}

impl Writer {
    fn new() -> Writer {
        Writer {
            range: u32::MAX,
            // one byte ahead, which no carry gets over
            done: vec![0],
            ..Writer::default()
        }
    }

    /// The top byte is settled but for a carry.
    #[inline(always)]
    fn shift(&mut self) {
        self.out[self.len] = (self.low >> 24) as u16;
        self.len += 1;
        self.low = (self.low & 0x00ff_ffff) << 8;
    }

    #[inline(always)]
    fn settle(&mut self) {
        while self.range < TOP {
            self.range <<= 8;
            self.shift();
        }
    }

    /// Carry over what there is to carry, and make `out` empty.
    fn flush(&mut self) {
        let from = self.done.len();
        let all = from + self.len;
        self.done.reserve_exact(few_sizes(all) - from);
        self.done.resize(all, 0);
        let out = &self.out[..self.len];
        let mut carry = 0;
        for (b, x) in self.done[from..].iter_mut().zip(out).rev() {
            let x = x + carry;
            *b = x as u8;
            carry = x >> 8;
        }
        let mut before = self.done[..from].iter_mut();
        while carry > 0 {
            let b = before.next_back().unwrap();
            *b = b.wrapping_add(1);
            carry = (*b == 0) as u16;
        }
        self.len = 0;
    }

    fn finish(mut self) -> Vec<u8> {
        self.room(4);
        for _ in 0..4 {
            self.shift();
        }
        self.flush();
        self.done
    }
}

/// Room for a list of `n` bytes or a bit more. Every thread keeps some memory
/// for each size of lists it had: with lists of all sizes that is a lot.
fn few_sizes(n: usize) -> usize {
    n.next_power_of_two()
}

impl Coder for Writer {
    const READS: bool = false;

    #[inline(always)]
    fn bit(&mut self, odds: &mut Odds, bit: bool) -> bool {
        let bound = (self.range >> 15) * odds.of_zero();
        // each side on its own to the end: the compiler would make one way of
        // both, which waits for the bit where a processor can guess it
        if bit {
            self.low += bound as u64;
            self.range -= bound;
            odds.learn(true);
            self.settle();
        } else {
            self.range = bound;
            odds.learn(false);
            self.settle();
        }
        bit
    }

    #[inline(always)]
    fn plain(&mut self, v: u32, n: u32) -> u32 {
        self.range >>= n;
        self.low += v as u64 * self.range as u64;
        // `settle` without a branch, as it cannot be guessed when a byte is
        let settled = self.range < TOP;
        self.out[self.len] = (self.low >> 24) as u16;
        self.len += settled as usize;
        self.low = pick(settled, (self.low & 0x00ff_ffff) << 8, self.low);
        self.range = pick(settled, self.range << 8, self.range);
        self.settle();
        v
    }

    #[inline(always)]
    fn share(&mut self, odds: &mut Line, v: u16, k: usize) -> u16 {
        let mut code = SHARES[k][v as usize % 1024] & !(7 << 28);
        let path = code as usize % 16;
        for left in (0..LEVELS).rev() {
            let to = (16 | path) >> left;
            let bound = (self.range >> 15) * odds.0[to / 2 % 16].of_zero();
            if to % 2 == 1 {
                self.low += bound as u64;
                self.range -= bound;
            } else {
                self.range = bound;
            }
            self.settle();
        }
        odds.learn(path);
        code >>= 4;
        while code > 0 {
            let n = (code % 16).ilog2();
            self.plain(code % 16 - (1 << n), n);
            code >>= 4;
        }
        v
    }

    fn room(&mut self, bytes: usize) {
        // `plain` writes one ahead
        if self.out.len() <= self.len + bytes {
            self.flush();
            let most = few_sizes(bytes + 1).max(1 << 12);
            if self.out.len() < most {
                self.out.resize(most, 0);
            }
        }
    }
}

#[derive(Default)]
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
            r.code = r.code << 8 | r.next();
            r.at += 1;
        }
        r
    }

    /// Past the end come zeros: `at` tells the caller.
    #[inline(always)]
    fn next(&self) -> u32 {
        self.data.get(self.at).copied().unwrap_or(0) as u32
    }

    #[inline(always)]
    fn settle(&mut self) {
        while self.range < TOP {
            self.range <<= 8;
            self.code = self.code << 8 | self.next();
            self.at += 1;
        }
    }
}

impl Coder for Reader<'_> {
    const READS: bool = true;

    #[inline(always)]
    fn bit(&mut self, odds: &mut Odds, _: bool) -> bool {
        let bound = (self.range >> 15) * odds.of_zero();
        if self.code >= bound {
            self.code -= bound;
            self.range -= bound;
            odds.learn(true);
            self.settle();
            true
        } else {
            self.range = bound;
            odds.learn(false);
            self.settle();
            false
        }
    }

    #[inline(always)]
    fn plain(&mut self, _: u32, n: u32) -> u32 {
        self.range >>= n;
        // `code / range`, but at most what n bits hold. There are so few of them
        // that one by one is quicker than to divide
        let mut v = 0;
        for i in (0..n).rev() {
            let bit = self.code >= self.range << i;
            self.code -= pick(bit, self.range << i, 0);
            v = v * 2 + bit as u32;
        }
        let settled = self.range < TOP;
        self.code = pick(settled, self.code << 8 | self.next(), self.code);
        self.range = pick(settled, self.range << 8, self.range);
        self.at += settled as usize;
        self.settle();
        v
    }

    #[inline(always)]
    fn share(&mut self, odds: &mut Line, _: u16, k: usize) -> u16 {
        let mut to = 1;
        for _ in 0..LEVELS {
            let bound = (self.range >> 15) * odds.0[to % 16].of_zero();
            if self.code >= bound {
                self.code -= bound;
                self.range -= bound;
                to = to * 2 + 1;
            } else {
                self.range = bound;
                to *= 2;
            }
            self.settle();
        }
        let path = to % 16;
        odds.learn(path);
        let (lo, n) = PARTS[k][path];
        evenly(self, 0, lo as u32, n as u32)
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
/// `DID` of two hands in every `PLACE`, up to a power of 2.
const LIKE: usize = (DID * DID * PLACE).next_power_of_two();
/// Levels of halving with odds of their own when a share is in between.
const LEVELS: u32 = 4;
/// What a neighbouring hand did with an action this one takes no step of: its
/// trace (0 is never), a step or more, or no such hand.
const LEFT: usize = TRACES as usize + 3;
/// How well the hands a regret size is guessed from agree: 0 to 3 half octaves
/// apart, one such hand, or none.
const AGREE: usize = 6;
/// Room for a number of each hand and one of no hand, up to a power of 2: there
/// are 1,326.
const HANDS: usize = 2048;

/// Odds that are used together, on one line of the processor's memory.
#[derive(Clone, Copy)]
#[repr(align(64))]
struct Line([Odds; 16]);

impl Line {
    /// `Odds::learn` for the four on a path of `between`, all at once.
    #[inline(always)]
    fn learn(&mut self, path: usize) {
        let way = &WAYS[path];
        for i in 0..16 {
            let x = self.0[i].0 ^ way.turn[i];
            let step = (x >> 4 & 0x0fff) + (x >> 7 & 0x01ff_0000);
            self.0[i].0 = (x - (step & way.on[i])) ^ way.turn[i];
        }
    }
}

/// Which odds of a line a path goes by, and which of those learn a 0, as masks.
struct Way {
    on: [u32; 16],
    turn: [u32; 16],
}

static WAYS: [Way; 16] = {
    let mut ways = [const {
        Way {
            on: [0; 16],
            turn: [0; 16],
        }
    }; 16];
    let mut path = 0;
    while path < 16 {
        let mut left = LEVELS;
        while left > 0 {
            left -= 1;
            let to = (16 | path) >> left;
            ways[path].on[to / 2] = u32::MAX;
            ways[path].turn[to / 2] = if to & 1 == 0 { u32::MAX } else { 0 };
        }
        path += 1;
    }
    ways
};

/// The odds of one block. They start even and follow the block.
struct Model {
    /// Whether a hand takes none of an action, and whether it takes all that is
    /// left: for each of `STEPS`, with some of them gone and with all there.
    whole: [Line; LIKE],
    between: [Line; LIKE],
    traces: [Line; LEFT * LEFT],
    /// Whether a regret size is as guessed, above it, and further off than
    /// that, up to `SIZE_LEVELS`.
    sizes: [Line; 16],
}

impl Model {
    const EVEN: Line = Line([Odds::EVEN; 16]);

    fn new() -> Box<Model> {
        Box::new(Model {
            whole: [Model::EVEN; LIKE],
            between: [Model::EVEN; LIKE],
            traces: [Model::EVEN; LEFT * LEFT],
            sizes: [Model::EVEN; 16],
        })
    }
}

/// The upper or the lower half of the `n` values from `lo` on.
#[inline(always)]
const fn halve((lo, n): (u32, u32), upper: bool) -> (u32, u32) {
    let half = n.div_ceil(2);
    if upper {
        (lo + half, n - half)
    } else {
        (lo, half)
    }
}

/// A share strictly between nothing and `left`, by halving what it can be: up
/// to `LEVELS` times with odds of its own, and then `evenly`.
fn between<C: Coder>(c: &mut C, odds: &mut Line, v: u16, left: u16) -> u16 {
    let mut is = (1, left as u32 - 1);
    let mut at = 1;
    while is.1 > 1 && at < 1 << LEVELS {
        let upper = c.bit(&mut odds.0[at], v as u32 >= halve(is, true).0);
        is = halve(is, upper);
        at = at * 2 + upper as usize;
    }
    evenly(c, v as u32, is.0, is.1)
}

/// One of the `n` values from `lo` on, each about as likely as the others.
#[inline(always)]
fn evenly<C: Coder>(c: &mut C, v: u32, lo: u32, n: u32) -> u16 {
    let mut is = (lo, n);
    while is.1 > 1 {
        if is.1.is_power_of_two() {
            let within = v.wrapping_sub(is.0) & (is.1 - 1);
            return (is.0 + c.plain(within, is.1.ilog2())) as u16;
        }
        let upper = c.plain((v >= halve(is, true).0) as u32, 1);
        is = halve(is, upper == 1);
    }
    is.0 as u16
}

/// Where `between` is after its halvings of all `STEPS[k]`: by the path it took,
/// a bit each, the first value left and how many there are.
static PARTS: [[(u16, u16); 16]; 3] = {
    let mut parts = [[(0, 0); 16]; 3];
    let mut i = 0;
    while i < 3 * 16 {
        let (k, path) = (i / 16, i % 16);
        let mut is = (1, STEPS[k] as u32 - 1);
        let mut left = LEVELS;
        while left > 0 {
            left -= 1;
            is = halve(is, path >> left & 1 == 1);
        }
        parts[k][path] = (is.0 as u16, is.1 as u16);
        i += 1;
    }
    parts
};

/// Every share out of all `STEPS[k]` in the code of `between`. In the lowest four
/// bits is its path (`PARTS`), in the next ones, four each, what `evenly` writes:
/// a 1 and behind it some plain bits. On top is what neighbours make of the
/// share (`DID`).
static SHARES: [[u32; 1024]; 3] = {
    let mut shares = [[0; 1024]; 3];
    let mut k = 0;
    while k < 3 {
        let steps = STEPS[k] as u32;
        let mut path = 0;
        while path < 16 {
            let (lo, n) = PARTS[k][path];
            let mut v = lo as u32;
            while v < lo as u32 + n as u32 {
                let mut code = path as u32 | (1 + v * 3 / steps) << 28;
                let (mut is, mut at) = ((lo as u32, n as u32), 4);
                while is.1 > 1 {
                    if is.1.is_power_of_two() {
                        code |= (is.1 | (v - is.0)) << at;
                        is.1 = 1;
                    } else {
                        let upper = v >= halve(is, true).0;
                        code |= (2 | upper as u32) << at;
                        is = halve(is, upper);
                    }
                    at += 4;
                }
                shares[k][v as usize] = code;
                v += 1;
            }
            path += 1;
        }
        shares[k][steps as usize] = 4 << 28;
        k += 1;
    }
    shares
};

/// Shares of `steps` out of the frequencies of a hand's `na` actions, adding up
/// to `steps`.
fn round(freq: impl Fn(usize) -> f32, steps: u16, na: usize) -> Vec<u16> {
    let mut left = steps as i32;
    let (mut out, mut rest) = (vec![0u16; na], vec![0f32; na]);
    for (a, (v, r)) in out.iter_mut().zip(rest.iter_mut()).enumerate() {
        let x = (freq(a) * steps as f32).clamp(0.0, steps as f32);
        *v = x as u16;
        *r = x - *v as f32;
        left -= *v as i32;
    }
    while left != 0 {
        let by = |a: &usize, b: &usize| rest[*a].total_cmp(&rest[*b]);
        if left > 0 {
            let a = (0..na).max_by(by).unwrap();
            out[a] += 1;
            rest[a] -= 1.0;
            left -= 1;
        } else {
            let a = (0..na).filter(|&a| out[a] > 0).min_by(by).unwrap();
            out[a] -= 1;
            rest[a] += 1.0;
            left += 1;
        }
    }
    out
}

/// How many levels the traces of a hand have that counts for `part` in a
/// decision's sums, next to the hand that gets there most. Of the 65,535 steps
/// of 16-bit storage a step of the latter is 68. The middle of every level is
/// 1.6 of them or more: from there on it rounds to a number of the same level,
/// so that saving a loaded solve again gives the same file.
#[inline(always)]
fn trace_levels(part: f32, most: f32) -> u8 {
    let deep = |t: u8| (part * 32.0 >= most * (1u32 << t) as f32) as u8;
    (1..=TRACES).map(deep).sum()
}

/// The level of a share of `x` steps that comes to no step: 1 from a quarter of
/// one up, 2 from an eighth, and so on. The last of the hand's `levels` is for
/// all that is rarer, and 0 for what the hand never does.
#[inline(always)]
fn trace(x: f32, levels: u8) -> u8 {
    let within = |t: u8| (x * (2u32 << t) as f32 >= 1.0) as u8;
    let level = TRACES - (1..TRACES).map(within).sum::<u8>();
    if x <= 0.0 {
        0
    } else {
        level.min(levels)
    }
}

/// The steps a trace stands for: the middle of its octave, 0.75 of a step
/// halved as often as its level.
#[inline(always)]
fn trace_steps(level: u8) -> f32 {
    match level {
        0 => 0.0,
        t => f32::from_bits(0x3f40_0000 - ((t as u32) << 23)),
    }
}

/// How many quarter bits rarer a hand gets behind an action with this share:
/// `COSTS[k][v]` for `STEPS[k]`. Whole numbers, so that every computer
/// chooses the same steps.
static COSTS: [[u16; 1024]; 3] = {
    let mut costs = [[0; 1024]; 3];
    let mut k = 0;
    while k < 3 {
        let whole = (STEPS[k] as u64).pow(4);
        costs[k][0] = 48;
        let mut v = 1;
        while v <= STEPS[k] as u64 {
            costs[k][v as usize] = (whole / v.pow(4)).ilog2() as u16;
            v += 1;
        }
        k += 1;
    }
    costs
};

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
#[derive(Default)]
struct Near {
    seen: Vec<[u16; 2]>,
    last: u16,
    /// No such hand: the number behind that of the last one.
    none: u16,
}

impl Near {
    /// Begin with the first of `hands` hands.
    fn begin(&mut self, hands: usize) {
        self.none = hands as u16;
        self.last = self.none;
        self.seen.clear();
        self.seen.resize(13 * 13 * 2, [self.none; 2]);
    }

    /// The two for hand `h`, which the ones after it will go by if it `counts`.
    #[inline(always)]
    fn next(&mut self, class: u16, h: u16, counts: bool) -> [u16; 2] {
        let seen = &mut self.seen[class as usize];
        let old = *seen;
        *seen = pick(counts, [h, old[0]], old);
        let last = self.last;
        self.last = pick(counts, h, last);
        pick(old[0] == self.none, [last, self.none], old)
    }
}

/// A hand that can be there on the cards that were dealt.
#[derive(Clone, Copy, Default)]
struct Seat {
    hand: u16,
    class: u16,
    near: [u16; 2],
}

/// How large regrets are in one byte, in half octaves.
fn regret_code(sum: f64) -> u8 {
    if !(sum > 0.0 && sum.is_finite()) {
        return 0;
    }
    ((sum.log2() * 2.0).round() + 128.0).clamp(1.0, 255.0) as u8
}

/// `regret_code` from the bits of a sum that may be off in the last few, and
/// whether that is sure to be it.
#[inline(always)]
fn quick_code(sum: f32) -> (u8, bool) {
    // 2 to the power of a quarter and of three quarters
    const HALVES: [u32; 2] = [0x18_37f0, 0x57_44fc];
    const NEAR: u32 = 256;
    let bits = sum.to_bits();
    let (octave, rest) = (bits >> 23, bits & 0x7f_ffff);
    let [a, b] = HALVES.map(|half| (rest >= half) as i32);
    let code = octave as i32 * 2 - 126 + a + b;
    let [c, d] = HALVES.map(|half| rest.wrapping_sub(half - NEAR) >= 2 * NEAR);
    let sure = octave.wrapping_sub(1) < 254 && c && d;
    match bits {
        0 => (0, true),
        _ => (code.clamp(1, 255) as u8, sure),
    }
}

fn regret_size(code: u8) -> f32 {
    match code {
        0 => 0.0,
        c => 2f32.powf((c as f32 - 128.0) / 2.0),
    }
}

// ---------------------------------------------------------------------------
// The walk
// ---------------------------------------------------------------------------

/// How a player's hands get to a node.
#[derive(Clone, Default)]
struct Arrival {
    /// Quarter bits rarer than at the start (`COSTS`), `GONE` when blocked.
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
    /// saves first have one size for all hands that play alike
    /// (`Desk::group`). They are read and not written.
    pub sizes: bool,
}

/// What both directions share.
struct Shared<'a, S> {
    solve: &'a S,
    classes: Vec<Vec<u16>>,
    /// `regret_size` of every code.
    regret_sizes: [f32; 256],
    /// The weight of all rounds so far in a strategy sum.
    rounds: f32,
    holds: Holds,
}

/// Room for what is worked out of a decision, used again for the next one. A
/// list for each number, so that the loops over the hands are vector code.
#[derive(Default)]
struct Desk {
    // of each hand
    /// Which of `STEPS` its shares are counted in, and those.
    kind: Vec<u8>,
    steps: Vec<u16>,
    levels: Vec<u8>,
    /// What it counts for in the decision's sums.
    part: Vec<f32>,
    groups: Each<u8>,
    codes: Vec<u8>,
    /// How far its regret size is below the largest: 0 for no hand.
    /// On unpack (`C::READS`), `shares`, `codes`, and `below` are only populated
    /// at live `seats` indices; `GONE` entries may hold stale values from a
    /// previous decision and are ignored by consumers.
    below: Each<i32>,
    sums: Vec<f32>,
    sizes: Vec<f32>,
    /// Whether it has any traces.
    has: Vec<u8>,
    // actions x hands
    freq: Vec<f32>,
    regrets: Vec<f32>,
    shares: Vec<u16>,
    traces: Vec<u8>,
    /// `LEFT`, with one more in every row for no hand.
    left: Vec<u8>,
    // of each action
    side: Vec<Side>,
    // of each eight actions
    /// `DID` in a byte each.
    did: Vec<Each<u64>>,
    // seats x actions
    own: Vec<u16>,
    /// The seats that have traces.
    traced: Vec<Seat>,
    near: Near,
}

/// A number of each hand, and one more for no hand.
struct Each<T>(Box<[T; HANDS]>);

impl<T: Copy + Default> Default for Each<T> {
    fn default() -> Each<T> {
        Each(Box::new([T::default(); HANDS]))
    }
}

/// How many hands are worked out side by side, for the processor to do several
/// at once.
const SIDE: usize = 64;
/// With this on top a number is rounded, and its last bits are the whole of it.
const WHOLE: f32 = (1 << 23) as f32;

/// An action of theirs.
#[derive(Clone, Copy)]
struct Side {
    freq: [f32; SIDE],
    /// Its whole steps, and what is over.
    own: [i32; SIDE],
    rest: [f32; SIDE],
    /// How many other actions have more over.
    ahead: [i32; SIDE],
}

impl Default for Side {
    fn default() -> Side {
        Side {
            freq: [0.0; SIDE],
            own: [0; SIDE],
            rest: [0.0; SIDE],
            ahead: [0; SIDE],
        }
    }
}

/// `n` numbers of `list`, whatever was in them.
fn some<T: Copy + Default>(list: &mut Vec<T>, n: usize) -> &mut [T] {
    if list.len() < n {
        list.resize(n, T::default());
    }
    &mut list[..n]
}

/// The walk through one block.
struct Street<'a, S, C> {
    of: &'a Shared<'a, S>,
    coder: C,
    model: Box<Model>,
    /// Each player's hands on the cards dealt so far.
    seats: Vec<Vec<Seat>>,
    /// The deals the street ends in.
    next: Vec<Job>,
    desk: Desk,
    /// Arrivals to use again.
    spare: Vec<Arrival>,
}

impl<S: PackedSolve, C: Coder> Street<'_, S, C> {
    /// See who is there.
    fn sit(&mut self, arrival: &[Arc<Arrival>]) {
        let near = &mut self.desk.near;
        for ((seats, at), classes) in (self.seats.iter_mut().zip(arrival)).zip(&self.of.classes) {
            let nh = at.lost.len();
            near.begin(nh);
            seats.clear();
            for (h, (&lost, &class)) in at.lost.iter().zip(classes).enumerate() {
                if lost != GONE {
                    let hand = h as u16;
                    let near = near.next(class, hand, true);
                    seats.push(Seat { hand, class, near });
                }
            }
        }
    }

    fn walk(&mut self, node: u32, dealt: &[u8], arrival: &[Arc<Arrival>]) {
        let solve = self.of.solve;
        match solve.step(node) {
            Step::Decision { player, actions } if !solve.packs(player) => {
                for a in 0..actions {
                    self.walk(solve.after(node, a), dealt, arrival);
                }
            }
            Step::Decision { player, actions } => {
                self.decision(node, player, actions, &arrival[player]);
                let lock = solve.lock(node);
                let goes_on = |&(_, next): &(usize, u32)| !matches!(solve.step(next), Step::End);
                let next: Vec<(u32, Arrival)> = (0..actions)
                    .map(|a| (a, solve.after(node, a)))
                    .filter(goes_on)
                    .map(|(a, next)| {
                        let mut to = self.spare.pop().unwrap_or_default();
                        self.desk.follow(&arrival[player], a, lock, &mut to);
                        (next, to)
                    })
                    .collect();
                for (next, to) in next {
                    let mut arrival = arrival.to_vec();
                    arrival[player] = Arc::new(to);
                    self.walk(next, dealt, &arrival);
                    self.spare
                        .extend(Arc::into_inner(arrival.swap_remove(player)));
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

    /// Pack or unpack one decision. Its shares stay on the desk.
    fn decision(&mut self, node: u32, player: usize, na: usize, at: &Arrival) {
        let nh = at.lost.len();
        let (of, desk, seats) = (self.of, &mut self.desk, &self.seats[player][..]);
        let (coder, model) = (&mut self.coder, &mut *self.model);
        desk.arrive(at, of.holds.traces);
        let freq = some(&mut desk.freq, na * nh);
        let regrets = some(&mut desk.regrets, na * nh);
        some(&mut desk.shares, na * nh);
        some(&mut desk.traces, na * nh);
        if !C::READS {
            freq.fill(0.0);
            regrets.fill(0.0);
            of.solve.read(node, freq, regrets);
        }
        if na > 1 {
            if !C::READS {
                desk.count_steps(nh, na);
            }
            desk.shares(coder, model, seats, nh, na);
            desk.traces(coder, model, seats, nh, na);
        } else {
            desk.shares[..nh].copy_from_slice(&desk.steps[..nh]);
            desk.traces[..nh].fill(0);
        }
        desk.group(nh, na);
        if of.holds.sizes {
            if !C::READS {
                desk.code_regrets(nh, na, seats);
            }
            desk.sizes(coder, model, seats, nh);
        } else {
            coder.room(na + 1);
            let usual: Vec<u8> = (0..=na).map(|_| coder.plain(0, 8) as u8).collect();
            let codes = some(&mut desk.codes, nh).iter_mut();
            codes
                .zip(&*desk.groups.0)
                .for_each(|(code, &g)| *code = usual[g as usize]);
        }
        if C::READS {
            desk.fill(at, na, &of.regret_sizes, of.rounds);
            let (freq, regrets) = (&desk.freq[..na * nh], &desk.regrets[..na * nh]);
            of.solve.write(node, freq, regrets);
        }
    }
}

impl Desk {
    /// Which steps each hand's shares are counted in and what it counts for.
    fn arrive(&mut self, at: &Arrival, traces: bool) {
        let nh = at.lost.len();
        let most = at.lost.iter().copied().min().unwrap_or(GONE);
        let often = largest(&at.part);
        let least = LEAST_ARRIVAL.map(|x| often * x);
        let (kind, steps) = (some(&mut self.kind, nh), some(&mut self.steps, nh));
        let (part, levels) = (some(&mut self.part, nh), some(&mut self.levels, nh));
        for h in 0..nh {
            let behind = at.lost[h] - most;
            let k = COARSER.map(|c| (behind > c) as u8);
            kind[h] = k[0] + k[1];
            steps[h] = STEPS[0] >> (2 * kind[h]);
        }
        for h in 0..nh {
            let least = match kind[h] {
                0 => least[0],
                1 => least[1],
                _ => least[2],
            };
            part[h] = if at.part[h] > least {
                at.part[h]
            } else {
                least
            };
        }
        // only the finest steps have traces: the other hands hardly get here
        for h in 0..nh {
            let levels_of = trace_levels(part[h], often);
            levels[h] = if traces && kind[h] == 0 && at.lost[h] != GONE {
                levels_of
            } else {
                0
            };
        }
    }

    /// The shares and traces of what `freq` says.
    fn count_steps(&mut self, nh: usize, na: usize) {
        for from in (0..nh).step_by(SIDE) {
            let hands = from..nh.min(from + SIDE);
            if !self.count_side(hands.clone(), nh, na) {
                hands.for_each(|h| self.count_one(h, nh, na));
            }
        }
    }

    /// Those of one hand.
    fn count_one(&mut self, h: usize, nh: usize, na: usize) {
        let (steps, levels) = (self.steps[h], self.levels[h]);
        let share = |a: usize| self.freq[a * nh + h];
        // less than half a step has no part in the rounding where it leaves a
        // trace: on top of the whole steps of a loaded solve it would take one
        // of them
        let counts = |a: usize| match levels == 0 || share(a) * steps as f32 >= 0.5 {
            true => share(a),
            false => 0.0,
        };
        let all = match levels {
            0 => 1.0,
            _ => (0..na).map(counts).sum(),
        };
        let own = round(|a| counts(a) / all, steps, na);
        for (a, v) in own.into_iter().enumerate() {
            let trace = trace(share(a) * steps as f32, levels);
            self.shares[a * nh + h] = v;
            self.traces[a * nh + h] = if v == 0 { trace } else { 0 };
        }
    }

    /// `count_one` for up to `SIDE` hands, side by side. Whether it could: not
    /// where one of them is out of the ordinary.
    fn count_side(&mut self, hands: Range<usize>, nh: usize, na: usize) -> bool {
        let (mut left, mut levels) = ([0i32; SIDE], [0i32; SIDE]);
        for (to, n) in left.iter_mut().zip(&self.steps[hands.clone()]) {
            *to = *n as i32;
        }
        for (to, n) in levels.iter_mut().zip(&self.levels[hands.clone()]) {
            *to = *n as i32;
        }
        let steps = left.map(|n| n as f32);
        let row = |a: usize| a * nh + hands.start..a * nh + hands.end;
        let all = some(&mut self.side, na);
        let (mut whole, mut odd) = ([0f32; SIDE], [0i32; SIDE]);
        let least = levels.map(|n| if n == 0 { f32::NEG_INFINITY } else { 0.5 });
        for (a, side) in all.iter_mut().enumerate() {
            let freq = &self.freq[row(a)];
            side.freq[..freq.len()].copy_from_slice(freq);
            side.freq[freq.len()..].fill(0.0);
            for i in 0..SIDE {
                let x = side.freq[i];
                let counts = if x * steps[i] >= least[i] { x } else { 0.0 };
                side.rest[i] = counts;
                whole[i] += counts;
                odd[i] |= (x.is_nan() | (x < 0.0)) as i32;
            }
        }
        for i in 0..SIDE {
            whole[i] = if levels[i] == 0 { 1.0 } else { whole[i] };
        }
        for side in all.iter_mut() {
            for i in 0..SIDE {
                let x = side.rest[i] / whole[i] * steps[i];
                let x = if x > 0.0 { x } else { 0.0 };
                let x = if x < steps[i] { x } else { steps[i] };
                // rounded down: a cast would do the hands one by one
                let near = x + WHOLE;
                let own = near.to_bits() as i32 - WHOLE.to_bits() as i32;
                let own = own - (near - WHOLE > x) as i32;
                side.own[i] = own;
                side.rest[i] = x - own as f32;
                side.ahead[i] = 0;
                left[i] -= own;
            }
        }
        // the steps that are left go to the largest rests, one each, and of
        // equal ones to the last
        for b in 1..na {
            let (before, side) = all.split_at_mut(b);
            for a in before {
                for i in 0..SIDE {
                    let more = (side[0].rest[i] >= a.rest[i]) as i32;
                    a.ahead[i] += more;
                    side[0].ahead[i] += 1 - more;
                }
            }
        }
        for i in 0..SIDE {
            odd[i] |= (left[i] < 0) as i32 | (left[i] > na as i32) as i32;
        }
        for (a, side) in all.iter_mut().enumerate() {
            for i in 0..SIDE {
                let one = (side.ahead[i] < left[i]) as i32;
                side.own[i] += one;
                odd[i] |= one & (side.rest[i] <= 0.0) as i32;
                // a trace by the octave its share is in (`trace`)
                let x = side.freq[i] * steps[i];
                let level = (126 - (x.to_bits() >> 23) as i32).clamp(1, TRACES as i32);
                let has = (x > 0.0) & (side.own[i] == 0);
                side.ahead[i] = if has { level.min(levels[i]) } else { 0 };
            }
            for (to, v) in self.shares[row(a)].iter_mut().zip(&side.own) {
                *to = *v as u16;
            }
            for (to, v) in self.traces[row(a)].iter_mut().zip(&side.ahead) {
                *to = *v as u8;
            }
        }
        odd.iter().fold(0, |all, odd| all | odd) == 0
    }

    /// Pack or unpack the shares.
    fn shares<C: Coder>(
        &mut self,
        c: &mut C,
        model: &mut Model,
        seats: &[Seat],
        nh: usize,
        na: usize,
    ) {
        // hand by hand, as the coder takes them
        let own = some(&mut self.own, seats.len() * na);
        let shares = &mut self.shares[..na * nh];
        if !C::READS {
            for (a, shares) in shares.chunks_exact(nh).enumerate() {
                for (own, seat) in own.chunks_exact_mut(na).zip(seats) {
                    own[a] = shares[seat.hand as usize];
                }
            }
        }
        let eights = (na - 1).div_ceil(8);
        if self.did.len() < eights {
            self.did.resize_with(eights, Each::default);
        }
        for did in &mut self.did[..eights] {
            did.0[nh] = EIGHT * (DID as u64 - 1);
        }
        let (kind, did) = (&self.kind[..nh], &mut self.did[..eights]);
        match na {
            2 => code_shares::<C, true>(c, model, seats, kind, did, own, na),
            _ => code_shares::<C, false>(c, model, seats, kind, did, own, na),
        }
        if C::READS {
            for (a, shares) in shares.chunks_exact_mut(nh).enumerate() {
                for (own, seat) in own.chunks_exact(na).zip(seats) {
                    shares[seat.hand as usize] = own[a];
                }
            }
        }
    }

    /// Pack or unpack the traces of what comes to no step.
    fn traces<C: Coder>(
        &mut self,
        c: &mut C,
        model: &mut Model,
        seats: &[Seat],
        nh: usize,
        na: usize,
    ) {
        let levels = &self.levels[..nh];
        let (shares, traces) = (&self.shares[..na * nh], &mut self.traces[..na * nh]);
        let row = nh + 1;
        let left = some(&mut self.left, na * row);
        let has = some(&mut self.has, nh);
        has.fill(0);
        let rows = shares.chunks_exact(nh).zip(traces.chunks_exact_mut(nh));
        for ((shares, traces), left) in rows.zip(left.chunks_exact_mut(row)) {
            left[nh] = LEFT as u8 - 1;
            no_steps(shares, levels, &mut left[..nh], traces, has);
        }
        if has.iter().fold(0, |any, has| any | has) == 0 {
            return;
        }
        // few hands have any. They go by hands that could have
        let traced = some(&mut self.traced, seats.len());
        let mut n = 0;
        self.near.begin(nh);
        for seat in seats {
            let h = seat.hand as usize;
            let near = self.near.next(seat.class, seat.hand, levels[h] > 0);
            traced[n] = Seat { near, ..*seat };
            n += has[h] as usize;
        }
        for seats in traced[..n].chunks(SIDE) {
            c.room(seats.len() * na * 2 * TRACES as usize);
            let mut coder = take(c);
            for seat in seats {
                let h = seat.hand as usize;
                for a in (0..na).filter(|a| shares[a * nh + h] == 0) {
                    let left = &mut left[a * row..][..row];
                    let [one, two] = seat.near.map(|n| left[n as usize] as usize);
                    let odds = &mut model.traces[one * LEFT + two].0;
                    let v = &mut traces[a * nh + h];
                    // never, or else from the rarest on
                    *v = if coder.bit(&mut odds[0], *v == 0) {
                        0
                    } else {
                        let mut level = levels[h];
                        while level > 1 && !coder.bit(&mut odds[level as usize], *v == level) {
                            level -= 1;
                        }
                        level
                    };
                    left[h] = *v;
                }
            }
            *c = coder;
        }
    }

    /// Which hands play alike, so that their regrets are likely to be of a size:
    /// those that (nearly) always take the same action, by that action, and
    /// those that mix.
    fn group(&mut self, nh: usize, na: usize) {
        let (steps, groups) = (&self.steps[..nh], &mut self.groups.0[..nh]);
        groups.fill(na as u8);
        for (a, shares) in self.shares[..na * nh].chunks_exact(nh).enumerate().rev() {
            for ((g, v), steps) in groups.iter_mut().zip(shares).zip(steps) {
                *g = if v * 16 >= steps * 15 { a as u8 } else { *g };
            }
        }
    }

    /// How large each hand's regrets are (`regret_code`).
    fn code_regrets(&mut self, nh: usize, na: usize, seats: &[Seat]) {
        let regrets = &self.regrets[..na * nh];
        let (sums, codes) = (some(&mut self.sums, nh), some(&mut self.codes, nh));
        sums.fill(0.0);
        for regrets in regrets.chunks_exact(nh) {
            for h in 0..nh {
                sums[h] += if regrets[h] > 0.0 { regrets[h] } else { 0.0 };
            }
        }
        let mut sure = na <= 256;
        for h in 0..nh {
            let (code, is_it) = quick_code(sums[h]);
            codes[h] = code;
            sure &= is_it;
        }
        if !sure {
            for h in seats.iter().map(|s| s.hand as usize) {
                if na > 256 || !quick_code(sums[h]).1 {
                    let all = (h..na * nh).step_by(nh);
                    codes[h] = regret_code(all.map(|i| regrets[i].max(0.0) as f64).sum());
                }
            }
        }
    }

    /// Pack or unpack those codes: how far below the largest of the decision,
    /// guessed from the hands like it.
    fn sizes<C: Coder>(&mut self, c: &mut C, model: &mut Model, seats: &[Seat], nh: usize) {
        let codes = some(&mut self.codes, nh);
        let top = seats.iter().map(|s| codes[s.hand as usize]).max();
        c.room(1);
        let top = c.plain(top.unwrap_or(0) as u32, 8) as i32;
        if top == 0 {
            // no round was played: nobody has any
            codes.fill(0);
            return;
        }
        // no code goes down to 0, which stands for none at all
        let lowest = (REGRET_SPAN as i32).min(top - 1);
        let (below, groups) = (&mut *self.below.0, &mut *self.groups.0);
        if !C::READS {
            for (below, code) in below.iter_mut().zip(&*codes) {
                *below = (top - *code as i32).min(lowest);
            }
        }
        (below[nh], groups[nh]) = (0, u8::MAX);
        for seats in seats.chunks(SIDE) {
            // whether, which way, and how far
            c.room(seats.len() * 2 * (2 + REGRET_SPAN as usize));
            let mut coder = take(c);
            for seat in seats {
                let h = seat.hand as usize % HANDS;
                let [one, two] = seat.near.map(|n| n as usize % HANDS);
                let alone = two == nh;
                let (x, y) = (below[one], below[two]);
                // (no shift: in a file that no solve wrote they can be below 0)
                let guess = pick(alone, x, (x + y + 1) / 2);
                let agree = (x - y).abs().min(AGREE as i32 - 3);
                let agree = pick(alone, (AGREE - 2 + (one == nh) as usize) as i32, agree);
                let alike = (one != nh && groups[one] == groups[h]) as i32;
                let odds = &mut model.sizes[(agree * 2 + alike) as usize % 16].0;
                let v = below[h] - guess;
                let mut off = 0;
                if !coder.bit(&mut odds[0], v == 0) {
                    // one way only where the other has no room
                    let up = guess < lowest && (guess == 0 || coder.bit(&mut odds[1], v > 0));
                    let (most, v) = if up { (lowest - guess, v) } else { (guess, -v) };
                    off = 1;
                    while off < most {
                        let odds = &mut odds[(1 + (off as usize).min(SIZE_LEVELS)) % 16];
                        if !coder.bit(odds, v > off) {
                            break;
                        }
                        off += 1;
                    }
                    if !up {
                        off = -off;
                    }
                }
                if C::READS {
                    below[h] = guess + off;
                }
            }
            *c = coder;
        }
        if C::READS {
            for (code, below) in codes.iter_mut().zip(&*below) {
                *code = (top - *below) as u8;
            }
        }
    }

    /// Strategy sums and regrets of what was read.
    fn fill(&mut self, at: &Arrival, na: usize, sizes: &[f32; 256], rounds: f32) {
        let nh = at.lost.len();
        let (steps, part, codes) = (&self.steps[..nh], &self.part[..nh], &self.codes[..nh]);
        let (sums, regret) = (some(&mut self.sums, nh), some(&mut self.sizes, nh));
        for h in 0..nh {
            let there = at.lost[h] != GONE;
            sums[h] = if there { part[h] * rounds } else { 0.0 };
            regret[h] = if there { sizes[codes[h] as usize] } else { 0.0 };
        }
        for a in 0..na {
            let shares = &self.shares[a * nh..][..nh];
            let traces = &self.traces[a * nh..][..nh];
            let freq = &mut self.freq[a * nh..][..nh];
            let regrets = &mut self.regrets[a * nh..][..nh];
            for h in 0..nh {
                let (v, steps) = (shares[h] as f32, steps[h] as f32);
                freq[h] = (v + trace_steps(traces[h])) / steps * sums[h];
                regrets[h] = v / steps * regret[h];
            }
        }
    }

    /// How the hands that were at the decision get behind action `a` of it.
    fn follow(&self, at: &Arrival, a: usize, lock: Option<&[f32]>, to: &mut Arrival) {
        let nh = at.lost.len();
        let shares = &self.shares[a * nh..][..nh];
        let (kind, steps) = (&self.kind[..nh], &self.steps[..nh]);
        to.lost.resize(nh, 0);
        to.part.resize(nh, 0.0);
        let (lost, part) = (&mut to.lost[..nh], &mut to.part[..nh]);
        for h in 0..nh {
            let cost = COSTS[(kind[h] as usize).min(2)][shares[h] as usize & 1023];
            lost[h] = if at.lost[h] == GONE {
                GONE
            } else {
                at.lost[h] + cost
            };
        }
        for h in 0..nh {
            let share = match lock {
                Some(lock) => lock[a * nh + h],
                None => shares[h] as f32 / steps[h] as f32,
            };
            part[h] = at.part[h] * share.max(LEAST_SHARE);
        }
    }
}

/// A 1 in each of eight bytes.
const EIGHT: u64 = 0x0101_0101_0101_0101;

/// Pack or unpack the shares of all seats: a hand's `na` in a row. `TWO` is for
/// two actions, which most decisions have.
fn code_shares<C: Coder, const TWO: bool>(
    c: &mut C,
    model: &mut Model,
    seats: &[Seat],
    kind: &[u8],
    did: &mut [Each<u64>],
    shares: &mut [u16],
    na: usize,
) {
    // a few hands at a time, for which there is room
    for (seats, shares) in seats.chunks(SIDE).zip(shares.chunks_mut(SIDE * na)) {
        // whether it is none, or all, four halvings, and no more than six plain
        // ones for the rest
        c.room(seats.len() * na * (2 * 6 + 6));
        // (in registers, not in memory)
        let mut coder = take(c);
        for (seat, shares) in seats.iter().zip(shares.chunks_exact_mut(na)) {
            let k = (kind[seat.hand as usize] as usize).min(2);
            let mut left = STEPS[k];
            // the odds for a hand with all its steps, until some are gone
            let mut flag = (STEPS.len() + k) * 2;
            let (last, shares) = shares.split_last_mut().unwrap();
            let shares = if TWO { &mut shares[..1] } else { shares };
            for (i, shares) in shares.chunks_mut(8).enumerate() {
                // the line (`LIKE`) for each of eight actions, in a byte each
                let did = &mut did[i].0;
                let [one, two] = seat.near.map(|n| did[n as usize % HANDS]);
                let place = EIGHT * (PLACE as u64 - 1) - if i == 0 { 0x0102 } else { 0 };
                let mut like = (one * DID as u64 + two) * PLACE as u64 + place;
                let mut own = 0;
                for (a, share) in shares.iter_mut().enumerate() {
                    let line = like as usize % LIKE;
                    like >>= 8;
                    if left == 0 {
                        *share = 0;
                        continue;
                    }
                    let odds = &mut model.whole[line].0;
                    if coder.bit(&mut odds[flag % 16], *share == 0) {
                        *share = 0;
                        continue;
                    }
                    let odds = &mut odds[(flag + 1) % 16];
                    *share = if left == 1 || coder.bit(odds, *share == left) {
                        left
                    } else if TWO || left == STEPS[k] {
                        coder.share(&mut model.between[line], *share, k)
                    } else {
                        between(&mut coder, &mut model.between[line], *share, left)
                    };
                    own |= (SHARES[k][*share as usize % 1024] as u64 >> 28) << (8 * a);
                    left -= *share;
                    flag = k * 2;
                }
                did[seat.hand as usize % HANDS] = own;
            }
            *last = left;
        }
        *c = coder;
    }
}

/// Where the `shares` of an action are none at all: `LEFT` of each hand,
/// before anything is known of its trace, and whether it `has` one. The others
/// get none.
fn no_steps(shares: &[u16], levels: &[u8], left: &mut [u8], traces: &mut [u8], has: &mut [u8]) {
    let nh = shares.len();
    let (levels, left) = (&levels[..nh], &mut left[..nh]);
    let (traces, has) = (&mut traces[..nh], &mut has[..nh]);
    for h in 0..nh {
        let some = (shares[h] > 0) as u8;
        let traced = (levels[h] > 0) as u8 & (some ^ 1);
        left[h] = some * (LEFT as u8 - 2);
        traces[h] *= traced;
        has[h] |= traced;
    }
}

/// The largest of some numbers, and 0 at least.
fn largest(list: &[f32]) -> f32 {
    let more = |a: f32, b: f32| if b > a { b } else { a };
    let mut most = [0f32; 16];
    let (lines, rest) = list.as_chunks::<16>();
    for line in lines {
        most = std::array::from_fn(|i| more(most[i], line[i]));
    }
    most.iter().chain(rest).copied().fold(0.0, more)
}

impl Arrival {
    /// The same once `card` is dealt.
    fn without(&self, card: u8, hands: &[HandInfo]) -> Arrival {
        let mut at = self.clone();
        for (h, _) in (hands.iter().enumerate()).filter(|(_, hand)| hand.mask >> card & 1 == 1) {
            at.lost[h] = GONE;
            at.part[h] = 0.0;
        }
        at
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
            regret_sizes: std::array::from_fn(|code| regret_size(code as u8)),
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

    fn block<C: Coder>(&self, job: &Job, coder: C) -> (C, Vec<Job>) {
        let mut street = Street {
            of: self,
            coder,
            model: Model::new(),
            seats: vec![Vec::new(); job.arrival.len()],
            next: Vec::new(),
            desk: Desk::default(),
            spare: Vec::new(),
        };
        if let Step::Deal = self.solve.step(job.node) {
            for (card, node) in self.solve.deals(job.node, &job.dealt) {
                let hands = self.solve.hands().iter();
                let arrival: Vec<Arc<Arrival>> = (job.arrival.iter().zip(hands))
                    .map(|(at, hands)| Arc::new(at.without(card, hands)))
                    .collect();
                let mut dealt = job.dealt.clone();
                dealt.push(card);
                street.sit(&arrival);
                street.walk(node, &dealt, &arrival);
            }
        } else {
            street.sit(&job.arrival);
            street.walk(job.node, &job.dealt, &job.arrival);
        }
        (street.coder, street.next)
    }

    fn pack(&self, job: &Job) -> (Block, Vec<Job>) {
        let (coder, next) = self.block(job, Writer::new());
        (Block::new(coder.finish()), next)
    }

    fn unpack(&self, job: &Job, block: &Block) -> Result<Vec<Job>, String> {
        let (coder, next) = self.block(job, Reader::new(&block.data));
        if coder.at != block.data.len() {
            return Err("the save does not fit its tree".into());
        }
        Ok(next)
    }

    /// Pack `jobs`, the deals a street ends in, each with all behind it.
    fn write(&self, jobs: &[Job], w: &mut impl Write) -> Result<(), String> {
        let last =
            |jobs: &[Job]| -> Vec<Block> { jobs.par_iter().map(|j| self.pack(j).0).collect() };
        let Some(first) = jobs.first() else {
            return Ok(());
        };
        if self.is_last(first) {
            return jobs
                .chunks(BATCH)
                .try_for_each(|some| last(some).iter().try_for_each(|b| put_block(w, b)));
        }
        if first.dealt.len() + 2 < self.solve.to_come() {
            for job in jobs {
                let (block, next) = self.pack(job);
                put_block(w, &block)?;
                self.write(&next, w)?;
            }
            return Ok(());
        }
        // a deal of the turn is work for one thread: overlap the next turn deal
        // with only the last <= BATCH chunk of rivers so peak RAM stays bounded
        let mut turn = self.pack(first);
        for i in 1..=jobs.len() {
            put_block(w, &turn.0)?;
            let split = turn.1.len().saturating_sub(1) / BATCH * BATCH;
            let (most, rest) = turn.1.split_at(split);
            most.chunks(BATCH)
                .try_for_each(|some| last(some).iter().try_for_each(|b| put_block(w, b)))?;
            let (rivers, next) = rayon::join(|| last(rest), || jobs.get(i).map(|j| self.pack(j)));
            rivers.iter().try_for_each(|b| put_block(w, b))?;
            match next {
                Some(next) => turn = next,
                None => break,
            }
        }
        Ok(())
    }

    /// Unpack what `write` packed of `jobs`.
    fn read<R: Read>(&self, jobs: &[Job], r: &mut R) -> Result<(), String> {
        let last = |jobs: &[Job], blocks: &[Block]| {
            check_all(blocks)?;
            let all = jobs.par_iter().zip(blocks);
            all.try_for_each(|(j, b)| self.unpack(j, b).map(drop))
        };
        let batches = |jobs: &[Job], r: &mut R| {
            let mut batches = jobs.chunks(BATCH);
            batches.try_for_each(|some| last(some, &get_blocks(r, some.len())?))
        };
        let Some(first) = jobs.first() else {
            return Ok(());
        };
        if self.is_last(first) {
            return batches(jobs, r);
        }
        if first.dealt.len() + 2 < self.solve.to_come() {
            for job in jobs {
                let block = one_block(r)?;
                block.check()?;
                let next = self.unpack(job, &block)?;
                self.read(&next, r)?;
            }
            return Ok(());
        }
        let turn = |job: &Job, block: Result<Block, String>| {
            let block = block?;
            block.check()?;
            self.unpack(job, &block)
        };
        let mut now = turn(first, one_block(r))?;
        for i in 1..=jobs.len() {
            // the next deal beside the last batch of the one before it
            let (most, rest) = now.split_at(now.len().saturating_sub(1) / BATCH * BATCH);
            batches(most, r)?;
            let blocks = get_blocks(r, rest.len())?;
            let next = jobs.get(i).map(|j| (j, one_block(r)));
            let (rivers, next) = rayon::join(
                || last(rest, &blocks),
                || next.map(|(job, block)| turn(job, block)),
            );
            // what is wrong in front is told first
            rivers?;
            match next {
                Some(next) => now = next?,
                None => break,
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

/// A block as it is in the file: behind its length and its checksum.
struct Block {
    sum: u32,
    data: Vec<u8>,
}

impl Block {
    fn new(data: Vec<u8>) -> Block {
        Block {
            sum: checksum(&data),
            data,
        }
    }

    fn check(&self) -> Result<(), String> {
        match checksum(&self.data) == self.sum {
            true => Ok(()),
            false => Err("the save is damaged".into()),
        }
    }
}

fn put_block(w: &mut impl Write, block: &Block) -> Result<(), String> {
    let len = u32::try_from(block.data.len()).map_err(|_| "a block of the save is too large")?;
    w.write_all(&len.to_le_bytes())
        .and_then(|()| w.write_all(&block.sum.to_le_bytes()))
        .and_then(|()| w.write_all(&block.data))
        .map_err(|e| e.to_string())
}

/// The next block, not checked yet, or `None` at the end of the list.
fn get_block(r: &mut impl Read) -> Result<Option<Block>, String> {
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
    let mut data = Vec::with_capacity(few_sizes(len.min(1 << 20) as usize));
    r.take(len as u64)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() != len as usize {
        return Err(SHORT.into());
    }
    Ok(Some(Block { sum, data }))
}

/// Whether `blocks` are as they were written.
fn check_all(blocks: &[Block]) -> Result<(), String> {
    match blocks.len() {
        // not worth a second thread
        0 | 1 => blocks.iter().try_for_each(Block::check),
        _ => blocks.par_iter().try_for_each(Block::check),
    }
}

/// Up to `n` blocks, fewer where the list ends. They are not checked yet, but
/// what is wrong with one of them is told before what is wrong behind it.
fn up_to(r: &mut impl Read, n: usize) -> Result<Vec<Block>, String> {
    let mut blocks = Vec::new();
    while blocks.len() < n {
        match get_block(r) {
            Ok(Some(block)) => blocks.push(block),
            Ok(None) => break,
            Err(e) => {
                check_all(&blocks)?;
                return Err(e);
            }
        }
    }
    Ok(blocks)
}

/// The next `n` blocks of a list that has them.
fn get_blocks(r: &mut impl Read, n: usize) -> Result<Vec<Block>, String> {
    let blocks = up_to(r, n)?;
    if blocks.len() < n {
        check_all(&blocks)?;
        return Err(SHORT.into());
    }
    Ok(blocks)
}

/// The next block of a list that has more.
fn one_block(r: &mut impl Read) -> Result<Block, String> {
    get_block(r)?.ok_or(SHORT.into())
}

/// Pack `solve` after `iteration` rounds of `algo`, with `traces` or without.
pub(crate) fn write<S: PackedSolve>(
    solve: &S,
    algo: Algorithm,
    iteration: u32,
    traces: bool,
    w: &mut impl Write,
) -> Result<(), String> {
    let holds = Holds {
        traces,
        sizes: true,
    };
    let of = Shared::new(solve, algo, iteration, holds);
    let (first, next) = of.pack(&of.start());
    put_block(w, &first)?;
    of.write(&next, w)?;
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
    let first = one_block(r)?;
    first.check()?;
    of.read(&of.unpack(&of.start(), &first)?, r)?;
    match get_block(r)? {
        None => Ok(()),
        Some(more) => {
            more.check()?;
            Err("the save does not fit its tree".into())
        }
    }
}

/// Whether all blocks of `lists` lists are there and undamaged, without
/// unpacking them, and nothing else is.
pub(crate) fn check(r: &mut impl Read, lists: usize) -> Result<(), String> {
    const SOME: usize = 64;
    for _ in 0..lists {
        loop {
            let blocks = up_to(r, SOME)?;
            check_all(&blocks)?;
            if blocks.len() < SOME {
                break;
            }
        }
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
    use std::sync::Mutex;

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

    /// A writer with room for `bits` bits or shares.
    fn writer(bits: usize) -> Writer {
        let mut w = Writer::new();
        w.room(bits * 18);
        w
    }

    /// The coder as it was up to 1.121.1, bit after bit. The files it wrote are
    /// the format: to the last byte the coder above has to write the same.
    mod before {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Odds(pub [u16; 2]);

        impl Odds {
            pub fn of_zero(self) -> u32 {
                ((self.0[0] as u32 + self.0[1] as u32) >> 2).clamp(24, 32768 - 24)
            }

            pub fn learn(&mut self, bit: bool) {
                for (p, rate) in self.0.iter_mut().zip([4, 7]) {
                    if bit {
                        *p -= *p >> rate;
                    } else {
                        *p += (u16::MAX - *p) >> rate;
                    }
                }
            }
        }

        pub struct Writer {
            pub low: u64,
            pub range: u32,
            pub held: u8,
            pub run: u64,
            pub out: Vec<u8>,
        }

        impl Writer {
            pub fn new() -> Writer {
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

            fn settle(&mut self) {
                while self.range < 1 << 24 {
                    self.range <<= 8;
                    self.shift();
                }
            }

            pub fn bit(&mut self, odds: &mut Odds, bit: bool) {
                let bound = (self.range >> 15) * odds.of_zero();
                if bit {
                    self.low += bound as u64;
                    self.range -= bound;
                } else {
                    self.range = bound;
                }
                odds.learn(bit);
                self.settle();
            }

            pub fn plain(&mut self, v: u32, n: u32) {
                self.range >>= n;
                self.low += v as u64 * self.range as u64;
                self.settle();
            }

            /// A share strictly between nothing and `left`.
            pub fn between(&mut self, odds: &mut [Odds; 16], v: u16, left: u16) {
                let (mut lo, mut n) = (1, left as u32 - 1);
                let mut at = 1;
                while n > 1 {
                    let half = n.div_ceil(2);
                    let upper = v as u32 >= lo + half;
                    if at < 16 {
                        self.bit(&mut odds[at], upper);
                        at = at * 2 + upper as usize;
                    } else if n.is_power_of_two() {
                        return self.plain(v as u32 - lo, n.ilog2());
                    } else {
                        self.plain(upper as u32, 1);
                    }
                    (lo, n) = if upper {
                        (lo + half, n - half)
                    } else {
                        (lo, half)
                    };
                }
            }

            pub fn finish(mut self) -> Vec<u8> {
                for _ in 0..5 {
                    self.shift();
                }
                self.out
            }
        }
    }

    fn as_before(odds: Odds) -> before::Odds {
        before::Odds([odds.0 as u16, (odds.0 >> 16) as u16])
    }

    /// From even odds an average gets no nearer to its ends than this, and
    /// from anywhere in between it learns what it always did.
    #[test]
    fn odds_learn_as_before_and_never_get_to_the_end() {
        const ENDS: [[u32; 2]; 2] = [[15, 65520], [127, 65408]];
        for (half, [least, most]) in ENDS.into_iter().enumerate() {
            for x in least..=most {
                let other = ENDS[1 - half][x as usize % 2];
                let odds = match half {
                    0 => Odds(x | other << 16),
                    _ => Odds(other | x << 16),
                };
                assert_eq!(odds.of_zero(), as_before(odds).of_zero(), "{odds:?}");
                for bit in [false, true] {
                    let (mut new, mut old) = (odds, as_before(odds));
                    new.learn(bit);
                    old.learn(bit);
                    assert_eq!(as_before(new), old, "{odds:?} learns {bit}");
                    let [quick, slow] = old.0.map(|x| x as u32);
                    assert!((ENDS[0][0]..=ENDS[0][1]).contains(&quick), "{old:?}");
                    assert!((ENDS[1][0]..=ENDS[1][1]).contains(&slow), "{old:?}");
                }
            }
        }
    }

    /// Bits of all kinds, by the tables and by the steps, in an order that makes
    /// likely and unlikely ones and long carries.
    #[test]
    fn the_same_bytes_as_before() {
        for seed in 0..60 {
            let mut dice = Dice(seed);
            let skew = 1 + dice.roll(400);
            let bits = 6000;
            let (mut w, mut old) = (Writer::new(), before::Writer::new());
            let mut odds = [Line([Odds::EVEN; 16]); 4];
            let mut odds_before = [[before::Odds([1 << 15; 2]); 16]; 4];
            let mut asked = Vec::new();
            for _ in 0..bits {
                w.room(18);
                if dice.roll(30) == 0 {
                    w.flush();
                }
                let line = dice.roll(4) as usize;
                let (new, before) = (&mut odds[line], &mut odds_before[line]);
                match dice.roll(6) {
                    0 | 1 => {
                        let (i, bit) = (dice.roll(16) as usize, dice.roll(skew) == 0);
                        w.bit(&mut new.0[i], bit);
                        old.bit(&mut before[i], bit);
                        asked.push((line, i, 0, bit as u16));
                    }
                    2 => {
                        let n = 1 + dice.roll(16);
                        // ones make a carry likely
                        let v = [dice.roll(1 << n), (1 << n) - 1][dice.roll(2) as usize];
                        w.plain(v, n);
                        old.plain(v, n);
                        asked.push((line, n as usize, 1, v as u16));
                    }
                    3 => {
                        let left = 2 + dice.roll(959);
                        let v = 1 + dice.roll(left - 1) as u16;
                        between(&mut w, new, v, left as u16);
                        old.between(before, v, left as u16);
                        asked.push((line, left as usize, 2, v));
                    }
                    _ => {
                        let k = dice.roll(3) as usize;
                        // often the same one, as neighbours do
                        let v = [STEPS[k] / 2, 1 + dice.roll(STEPS[k] as u32 - 1) as u16];
                        let v = v[(dice.roll(4) == 0) as usize];
                        w.share(new, v, k);
                        old.between(before, v, STEPS[k]);
                        asked.push((line, k, 3, v));
                    }
                }
            }
            for (new, before) in odds.iter().zip(&odds_before) {
                assert_eq!(new.0.map(as_before), *before);
            }
            let data = w.finish();
            assert!(data == old.finish(), "seed {seed}");
            let mut r = Reader::new(&data);
            let mut odds = [Line([Odds::EVEN; 16]); 4];
            for (i, (line, x, what, v)) in asked.into_iter().enumerate() {
                let odds = &mut odds[line];
                let back = match what {
                    0 => r.bit(&mut odds.0[x], false) as u16,
                    1 => r.plain(0, x as u32) as u16,
                    2 => between(&mut r, odds, 0, x as u16),
                    _ => r.share(odds, 0, x),
                };
                assert_eq!(back, v, "seed {seed}, {i}");
            }
            assert_eq!(r.at, data.len());
        }
    }

    /// Runs `with` on a writer and on a reader of what was written.
    fn both(mut with: impl FnMut(&mut dyn FnMut(&mut Odds, bool) -> bool)) -> usize {
        let mut w = writer(100_000);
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
            let mut w = writer(500);
            for _ in 0..n {
                w.plain(255, 8);
            }
            // over those that are done, too
            if n % 2 == 0 {
                w.flush();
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
        let mut odds = Line([Odds::EVEN; 16]);
        let mut w = writer(all().count());
        for (v, left) in all() {
            assert_eq!(between(&mut w, &mut odds, v, left), v);
        }
        let data = w.finish();
        let mut odds = Line([Odds::EVEN; 16]);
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
                let out = round(|a| freq[a], steps, na);
                assert_eq!(out.iter().sum::<u16>(), steps);
                for (f, v) in freq.iter().zip(&out) {
                    let off = (f * steps as f32 - *v as f32).abs();
                    assert!(off < 1.01, "{f} of {steps} became {v}");
                }
            }
        }
        // an even split is exact, whatever a third is in a float
        for na in 2..=6 {
            let out = round(|_| 1.0 / na as f32, 960, na);
            assert!(out.iter().all(|&v| v as usize * na == 960), "{out:?}");
        }
    }

    /// Many hands at once come to the shares and traces that `count_one` gives
    /// each of them.
    #[test]
    fn hands_side_by_side_are_counted_as_alone() {
        let mut dice = Dice(11);
        let mut at_once = 0;
        for round in 0..600 {
            let na = 2 + dice.roll(8) as usize;
            let nh = 1 + dice.roll(3 * SIDE as u32) as usize;
            let mut desk = Desk::default();
            some(&mut desk.shares, na * nh);
            some(&mut desk.traces, na * nh);
            for h in 0..nh {
                let kind = dice.roll(3) as usize;
                some(&mut desk.steps, h + 1)[h] = STEPS[kind];
                let levels = [dice.roll(TRACES as u32 + 1) as u8, 0, 0][kind];
                some(&mut desk.levels, h + 1)[h] = levels;
            }
            let freq = some(&mut desk.freq, na * nh);
            for h in 0..nh {
                // even, on whole steps, never, hardly ever, or anything
                let how = dice.roll(5);
                let mut own: Vec<f32> = (0..na)
                    .map(|_| match how {
                        0 => 1.0,
                        1 => dice.roll(961) as f32,
                        2 => dice.roll(2) as f32,
                        3 => 0.5f32.powi(dice.roll(16) as i32),
                        _ => dice.roll(1 << 24) as f32,
                    })
                    .collect();
                let sum: f32 = own.iter().sum();
                own.iter_mut()
                    .for_each(|x| *x /= sum.max(f32::MIN_POSITIVE));
                // and what no solve should have
                if round % 3 == 0 && dice.roll(100) == 0 {
                    let odd = [f32::NAN, f32::INFINITY, -0.0, -0.25, 1e-40, 1.5, 0.0, 700.0];
                    own[dice.roll(na as u32) as usize] = odd[dice.roll(8) as usize];
                }
                (0..na).for_each(|a| freq[a * nh + h] = own[a]);
            }
            for from in (0..nh).step_by(SIDE) {
                at_once += desk.count_side(from..nh.min(from + SIDE), nh, na) as usize;
            }
            desk.count_steps(nh, na);
            let (shares, traces) = (desk.shares.clone(), desk.traces.clone());
            (0..nh).for_each(|h| desk.count_one(h, nh, na));
            assert_eq!(
                (shares, traces),
                (desk.shares, desk.traces),
                "round {round}"
            );
        }
        // hands without any freq at all go alone, and theirs are few
        assert!(at_once > 500, "only {at_once} times at once");
    }

    /// A river of two decisions. All regrets of the second are none, whether it
    /// `says` so or leaves them out.
    struct River {
        hands: [Vec<HandInfo>; 2],
        weights: [Vec<f32>; 2],
        says: bool,
        /// A hash (FNV-1a) of the numbers that were read into it.
        got: Mutex<u64>,
    }

    impl PackedSolve for River {
        fn hands(&self) -> &[Vec<HandInfo>] {
            &self.hands
        }

        fn weights(&self) -> &[Vec<f32>] {
            &self.weights
        }

        fn step(&self, node: u32) -> Step {
            match node {
                0 | 1 => Step::Decision {
                    player: node as usize,
                    actions: 2,
                },
                _ => Step::End,
            }
        }

        fn after(&self, node: u32, a: usize) -> u32 {
            node * 2 + 1 + a as u32
        }

        fn deals(&self, _: u32, _: &[u8]) -> Vec<(u8, u32)> {
            Vec::new()
        }

        fn to_come(&self) -> usize {
            0
        }

        fn read(&self, node: u32, shares: &mut [f32], regrets: &mut [f32]) {
            shares.fill(0.5);
            if node == 0 {
                regrets.fill(7.0);
            } else if self.says {
                regrets.fill(0.0);
            }
        }

        fn write(&self, _: u32, sums: &[f32], regrets: &[f32]) {
            let mut got = self.got.lock().unwrap();
            for x in sums.iter().chain(regrets) {
                *got = (*got ^ x.to_bits() as u64).wrapping_mul(0x0100_0000_01b3);
            }
        }

        fn lock(&self, _: u32) -> Option<&[f32]> {
            None
        }
    }

    impl River {
        fn new(says: bool) -> River {
            // a pair in all its suits, three hands alike and one like no other
            const PAIR: [(u8, u8); 6] = [(1, 0), (2, 0), (2, 1), (3, 0), (3, 1), (3, 2)];
            const MORE: [(u8, u8); 4] = [(49, 5), (50, 6), (51, 7), (47, 20)];
            let hand = |(c1, c2)| HandInfo {
                c1,
                c2,
                weight: 1.0,
                mask: 1 << c1 | 1 << c2,
            };
            let hands: Vec<HandInfo> = PAIR.into_iter().chain(MORE).map(hand).collect();
            River {
                weights: [(); 2].map(|()| vec![1.0; hands.len()]),
                hands: [hands.clone(), hands],
                says,
                got: Mutex::new(0xcbf2_9ce4_8422_2325),
            }
        }

        fn pack(&self) -> Vec<u8> {
            let mut file = Vec::new();
            write(self, Algorithm::Dcfr, 5, true, &mut file).unwrap();
            file
        }
    }

    /// Noise under a right checksum: no solve writes it, but what it is read as
    /// stays what it was up to 1.121.1, too.
    #[test]
    fn noise_is_read_as_before() {
        let solve = River::new(true);
        let holds = Holds {
            traces: true,
            sizes: true,
        };
        let of = Shared::new(&solve, Algorithm::Dcfr, 0, holds);
        let mut dice = Dice(19);
        let mut read = 0;
        for _ in 0..20_000 {
            let noise: Vec<u8> = (0..64).map(|_| dice.roll(256) as u8).collect();
            read += of.block(&of.start(), Reader::new(&noise)).0.at;
        }
        let is = (read, solve.got.into_inner().unwrap());
        assert_eq!(is, (508_063, 0xde02_8478_803c_9841));
    }

    /// The player models of a solve for three are such a one.
    #[test]
    fn regrets_a_solve_leaves_out_are_none() {
        assert_eq!(River::new(false).pack(), River::new(true).pack());
    }

    #[test]
    fn a_list_has_to_fit_its_tree() {
        let solve = River::new(true);
        let holds = Holds {
            traces: true,
            sizes: true,
        };
        let open = |blocks: &[&[u8]]| {
            let mut file = Vec::new();
            for block in blocks {
                put_block(&mut file, &Block::new(block.to_vec())).unwrap();
            }
            file.extend(END.to_le_bytes());
            let whole = read(&solve, Algorithm::Dcfr, 5, holds, &mut &file[..]);
            // the last block with a bit that flipped
            let last = file.len() - 5;
            file[last] ^= 1;
            let damaged = read(&solve, Algorithm::Dcfr, 5, holds, &mut &file[..]);
            (whole, damaged.unwrap_err())
        };
        let file = solve.pack();
        let data = &file[8..file.len() - 4];
        let (damaged, no) = (
            "the save is damaged".to_string(),
            "the save does not fit its tree",
        );
        assert_eq!(open(&[data]), (Ok(()), damaged.clone()));
        let longer = [data, b"!"].concat();
        for wrong in [&[&longer[..]][..], &[data, b"one"]] {
            assert_eq!(open(wrong), (Err(no.into()), damaged.clone()));
        }
        let none = read(
            &solve,
            Algorithm::Dcfr,
            5,
            holds,
            &mut &END.to_le_bytes()[..],
        );
        assert_eq!(none.unwrap_err(), SHORT);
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
        for (steps, cost) in STEPS.iter().zip(&COSTS) {
            let cost = &cost[..=*steps as usize];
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

    /// Where the quick way is sure it is right, even for a sum that is a few of
    /// the last bits off, and it is nearly always sure.
    #[test]
    fn the_quick_size_of_regrets_is_the_size() {
        let mut dice = Dice(5);
        let mut near = Vec::new();
        for octave in 1..255u32 {
            for rest in [0, 0x18_37f0, 0x57_44fc, 0x7f_ffff] {
                for off in (0..=600).step_by(7) {
                    near.push((octave << 23 | rest) + off);
                    near.push((octave << 23 | rest) - off);
                }
            }
        }
        let any: Vec<u32> = (0..200_000).map(|_| dice.roll(255 << 23)).collect();
        let sure = |bits: &[u32]| {
            let sums = bits.iter().map(|&b| f32::from_bits(b));
            let sure = sums.filter(|&sum| {
                let (code, sure) = quick_code(sum);
                for off in [-32.0, 0.0, 32.0] {
                    let exact = sum as f64 * (1.0 + off / (1 << 24) as f64);
                    assert!(!sure || code == regret_code(exact), "{sum:e}");
                }
                sure
            });
            sure.count()
        };
        assert!(sure(&near) > near.len() / 2);
        assert!(sure(&any) > any.len() / 100 * 98);
        assert_eq!(quick_code(0.0), (0, true));
        for odd in [f32::NAN, f32::INFINITY, -1.0, 1e-40] {
            assert!(!quick_code(odd).1, "{odd}");
        }
    }

    #[test]
    fn blocks_are_checked() {
        let mut file = Vec::new();
        put_block(&mut file, &Block::new(b"one".to_vec())).unwrap();
        put_block(&mut file, &Block::new(Vec::new())).unwrap();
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
        // what is wrong first is told, however many are looked at together
        let mut many = Vec::new();
        for i in 0..200u32 {
            put_block(&mut many, &Block::new(i.to_le_bytes().to_vec())).unwrap();
        }
        assert_eq!(check(&many).unwrap_err(), SHORT);
        let read = |file: &[u8], n| get_blocks(&mut &file[..], n).map(|b| b.len());
        assert_eq!((read(&many, 200), read(&many, 7)), (Ok(200), Ok(7)));
        assert_eq!(read(&many, 201).unwrap_err(), SHORT);
        many[100 * 12 + 9] ^= 1;
        assert_eq!(check(&many).unwrap_err(), "the save is damaged");
        assert_eq!(read(&many, 201).unwrap_err(), "the save is damaged");
        many.extend(END.to_le_bytes());
        assert_eq!(check(&many).unwrap_err(), "the save is damaged");
        assert_eq!(read(&many, 201).unwrap_err(), "the save is damaged");
        many[100 * 12 + 9] ^= 1;
        check(&many).unwrap();
        assert_eq!(read(&many, 201).unwrap_err(), SHORT);
    }

    /// Multi-street synthetic solve testing both the pipelined 2-street path
    /// (with > BATCH river jobs per turn block and simultaneous fault precedence)
    /// and the recursive fallback for `to_come() >= 3`.
    struct MultiStreet {
        depth: usize,
        /// Number of turn deals per turn block (only used on street 1 when depth == 2).
        turn_deals: usize,
        /// Actions on street `depth - 1` that each lead to a final-street Deal.
        branch_to_river: usize,
        hands: [Vec<HandInfo>; 2],
        weights: [Vec<f32>; 2],
        seen: Mutex<usize>,
    }

    impl MultiStreet {
        fn new(depth: usize, turn_deals: usize, branch_to_river: usize) -> Self {
            let hand = |(c1, c2)| HandInfo {
                c1,
                c2,
                weight: 1.0,
                mask: 1 << c1 | 1 << c2,
            };
            let hands: Vec<HandInfo> = [(1, 0), (2, 0), (3, 0)].into_iter().map(hand).collect();
            Self {
                depth,
                turn_deals,
                branch_to_river,
                weights: [vec![1.0; hands.len()], vec![1.0; hands.len()]],
                hands: [hands.clone(), hands],
                seen: Mutex::new(0),
            }
        }
    }

    // Node encoding:
    //   0xFFFF_FFFF = Step::End
    //   (street << 16) | 1 = Step::Deal for `street` (1..=depth)
    //   (street << 16) | 0 = Step::Decision on `street` (0..=depth)
    impl PackedSolve for MultiStreet {
        fn hands(&self) -> &[Vec<HandInfo>] {
            &self.hands
        }
        fn weights(&self) -> &[Vec<f32>] {
            &self.weights
        }
        fn step(&self, node: u32) -> Step {
            if node == u32::MAX {
                return Step::End;
            }
            let street = (node >> 16) as usize;
            if (node & 1) == 1 {
                Step::Deal
            } else {
                let actions = if street + 1 == self.depth {
                    self.branch_to_river.max(2)
                } else {
                    2
                };
                Step::Decision {
                    player: street % 2,
                    actions,
                }
            }
        }
        fn after(&self, node: u32, a: usize) -> u32 {
            let street = (node >> 16) as usize;
            if street == self.depth {
                return u32::MAX;
            }
            if street + 1 == self.depth {
                if a < self.branch_to_river {
                    (((street + 1) as u32) << 16) | 1
                } else {
                    u32::MAX
                }
            } else if a == 0 || (self.depth == 2 && street == 0) {
                // On depth == 2 root, both actions lead to turn Deal jobs so
                // Shared::write/read gets 2 turn jobs to pipeline across.
                (((street + 1) as u32) << 16) | 1
            } else {
                u32::MAX
            }
        }
        fn deals(&self, node: u32, dealt: &[u8]) -> Vec<(u8, u32)> {
            let street = (node >> 16) as usize;
            let count = if self.depth == 2 && street == 1 {
                self.turn_deals
            } else {
                2
            };
            let base = 4 + (street as u8 - 1) * 20;
            (0..count)
                .map(|k| (base + k as u8, (street as u32) << 16))
                .filter(|(c, _)| !dealt.contains(c))
                .collect()
        }
        fn to_come(&self) -> usize {
            self.depth
        }
        fn read(&self, _: u32, shares: &mut [f32], regrets: &mut [f32]) {
            let na = shares.len() / self.hands[0].len();
            shares.fill(1.0 / na as f32);
            regrets.fill(3.0);
        }
        fn write(&self, _: u32, _: &[f32], _: &[f32]) {
            *self.seen.lock().unwrap() += 1;
        }
        fn lock(&self, _: u32) -> Option<&[f32]> {
            None
        }
    }

    #[test]
    fn multi_street_depth_three_and_batched_flop_fault_precedence() {
        let holds = Holds {
            traces: true,
            sizes: true,
        };
        // Depth 3 (to_come == 3): must recurse and preserve every leaf decision
        // 1 root + 2 s1 + 4 s2 + 8 s3 = 15 decisions
        let d3 = MultiStreet::new(3, 2, 1);
        let mut buf3 = Vec::new();
        write(&d3, Algorithm::Dcfr, 5, true, &mut buf3).unwrap();
        read(&d3, Algorithm::Dcfr, 5, holds, &mut &buf3[..]).unwrap();
        assert_eq!(*d3.seen.lock().unwrap(), 15);

        // Depth 2 with 2 turn jobs, each spawning 18 * 15 = 270 (> BATCH=256)
        // river jobs: tests batched write streaming and pipelined read faults.
        // Decisions: 1 root + 2*(18 turn + 270*2 river) = 1 + 2*(18 + 540) = 1117.
        let d2 = MultiStreet::new(2, 18, 15);
        let mut buf2 = Vec::new();
        write(&d2, Algorithm::Dcfr, 5, true, &mut buf2).unwrap();
        read(&d2, Algorithm::Dcfr, 5, holds, &mut &buf2[..]).unwrap();
        assert_eq!(*d2.seen.lock().unwrap(), 1117);

        // Parse block byte offsets so we can inject precise faults in `most`,
        // `rest`, and the second turn job simultaneously with tail truncation.
        let mut offsets = Vec::new();
        let mut pos = 0;
        while pos + 4 <= buf2.len() {
            let len = u32::from_le_bytes(buf2[pos..pos + 4].try_into().unwrap());
            if len == END {
                break;
            }
            offsets.push((pos, len as usize));
            pos += 8 + len as usize;
        }
        // 1 root + 2*(1 turn + 270 rivers) = 543 blocks
        assert_eq!(offsets.len(), 543);

        // 1) Corrupt block in `most` (river #10 of turn 0) + truncate tail:
        // must report "the save is damaged" (not SHORT).
        let (p_most, l_most) = offsets[12];
        assert!(l_most > 0);
        let mut bad_most = buf2[..buf2.len() - 6].to_vec();
        bad_most[p_most + 8] ^= 0x80;
        assert_eq!(
            read(&d2, Algorithm::Dcfr, 5, holds, &mut &bad_most[..]).unwrap_err(),
            "the save is damaged"
        );

        // 2) Corrupt block in `rest` (river #260 of turn 0) + truncate tail:
        // must report "the save is damaged" before next turn / truncation.
        let (p_rest, l_rest) = offsets[262];
        assert!(l_rest > 0);
        let mut bad_rest = buf2[..buf2.len() - 6].to_vec();
        bad_rest[p_rest + 8] ^= 0x40;
        assert_eq!(
            read(&d2, Algorithm::Dcfr, 5, holds, &mut &bad_rest[..]).unwrap_err(),
            "the save is damaged"
        );

        // 3) Truncate inside second turn without any earlier corruption: SHORT.
        let trunc = &buf2[..offsets[280].0 + 2];
        assert_eq!(
            read(&d2, Algorithm::Dcfr, 5, holds, &mut &trunc[..]).unwrap_err(),
            SHORT
        );
    }
}
