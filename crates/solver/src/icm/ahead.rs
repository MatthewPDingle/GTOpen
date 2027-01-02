//! What stacks are worth when the next hands are played before the prizes are
//! shared out.
//!
//! Malmuth–Harville looks at the stacks alone: it gives a player who is about
//! to post the big blind the same as one who has just posted it. Here the next
//! hands are played first. In each of them the button moves on, the antes and
//! blinds are posted and everyone shoves or folds, with one caller at most;
//! the stacks after the last one are priced by Malmuth–Harville. What that
//! adds to the plain price is the *correction* of a set of stacks.
//!
//! A game can end in millions of different stacks, far too many to play hands
//! from each. So hands are played from a few hundred sets of stacks, and every
//! correction is added up from theirs ([`Hand::read`]): that of the stacks when
//! one player has won just the antes and blinds, plus what it changes that this
//! player won more from others, each of those losses by itself. The hands that
//! follow are priced with the same sums for the hands after them, so a further
//! hand costs no more than the one before it.
//!
//! With three players a hand has nine endings and a game a few hundred, so there
//! every hand to come is played from the stacks it really starts with
//! ([`played_out`]). The sums are at their roughest there, where a big loss
//! leaves two players.
use rayon::prelude::*;

/// Hand classes.
const H: usize = 169;
type Row = [f32; H];
const NONE: Row = [0.0; H];

/// Rounds of the first game of a kind, and of one that starts from its answer.
const FIRST_ROUNDS: usize = 200;
const ROUNDS: usize = 48;
/// Up to this many hands are all played out with three players, and the rounds
/// each of them gets: within 0.01 bb of 1,500 rounds.
const PLAYED_OUT: usize = 3;
const PLAYED_OUT_ROUNDS: usize = 60;
/// How firmly a game holds on to the answer it starts from.
const HOLD: f32 = 0.2;
/// What a player who lost chips has left in the stacks that are played out, in
/// big blinds. Short stacks count most. One more has lost what the big blind
/// posts, and one everything.
const LEFT: [f64; 12] = [0.4, 1.0, 1.5, 2.0, 2.5, 3.2, 4.0, 5.0, 6.5, 9.0, 13.0, 20.0];
/// Nobody has fewer chips than this.
const CHIP: f64 = 1e-9;

/// Prices stacks: given those before a hand and after it, for every ending the
/// prize of every player, one ending after another.
pub(crate) type Price<'a> = dyn Fn(&[f64], &[Vec<f64>]) -> Vec<f64> + Sync + 'a;

/// The corrections of stacks at the start of a hand, given its big blind.
type Later<'a> = dyn Fn(usize, &[f64]) -> Vec<f64> + 'a;

/// The rules of the hands to come.
pub(crate) struct Coming<'a> {
    pub hands: usize,
    pub small: f64,
    pub big: f64,
    /// What everyone pays, and the big blind on top of it.
    pub ante: f64,
    pub big_ante: f64,
    /// Chance that class h beats class j, `[j * 169 + h]`, ties half.
    pub equity: &'a [f32],
    /// A class's share of all hands.
    pub dealt: &'a [f32],
    /// Big blinds per unit of prize.
    pub scale: f64,
    pub price: &'a Price<'a>,
}

/// The correction of any stacks at the start of a hand.
struct Hand {
    /// Hands to play, this one included.
    left: usize,
    /// The big blind, or the next player who is still in.
    big: usize,
    /// Every seat's stack when it has lost what it posted up to here.
    posted: Vec<f64>,
    /// What those posts were won by: seat b took all of them, and then seat
    /// `a` lost more to it, `[a * n + b]`.
    won: Vec<Vec<f64>>,
    moves: Vec<Move>,
    /// What it changes on top of both moves when seats `a` and `c` lose
    /// everything to seat b, `[(a * n + c) * n + b]` for a < c.
    both: Vec<Vec<f64>>,
    /// With three or more out and only two left, by the next big blind's
    /// stack, in big blind, small blind order.
    heads_up: Vec<(f64, [f64; 2])>,
}

/// What losing chips changes for every seat.
#[derive(Default)]
struct Move {
    /// By the chips lost, rising.
    some: Vec<(f64, Vec<f64>)>,
    all: Vec<f64>,
}

/// What the hands to come make of each of `stacks`, for every seat in big
/// blinds, beyond the plain price and what they made of the stacks before this
/// hand: `start`, the small and the big blind last.
pub(crate) fn corrections(start: &[f64], stacks: &[Vec<f64>], coming: &Coming) -> Vec<f64> {
    if start.len() == 3 && coming.hands <= PLAYED_OUT {
        let value = |x: &[f64]| played_out(coming.hands, 0, x, coming, PLAYED_OUT_ROUNDS);
        let before = value(start);
        let change = |x: &Vec<f64>| -> Vec<f64> {
            let now = value(x);
            now.iter().zip(&before).map(|(x, y)| x - y).collect()
        };
        return stacks.par_iter().flat_map_iter(change).collect();
    }
    let ahead = Ahead::new(start, coming);
    let change = |x: &Vec<f64>| ahead.change(x);
    stacks.par_iter().flat_map_iter(change).collect()
}

/// The corrections of the stacks a hand can end in.
struct Ahead {
    hands: Vec<Hand>,
    /// The correction of the stacks before the hand, had it not been dealt.
    before: Vec<f64>,
}

impl Ahead {
    /// `start` is every seat's chips before the hand, the small and the big
    /// blind last.
    fn new(start: &[f64], coming: &Coming) -> Self {
        let n = start.len();
        let mut all = Self {
            hands: Vec::new(),
            before: Vec::new(),
        };
        for left in 1..=coming.hands {
            // Seat 0 posts the next big blind, seat 1 the one after it, or seat
            // 2 when seat 0 went out and seat 1 had to post early.
            let first = coming.hands - left;
            let mut posted = start.to_vec();
            for hand in 0..=first {
                let big = (n - 1 + hand) % n;
                posted[big] -= coming.big + coming.big_ante;
                posted[(big + n - 1) % n] -= coming.small;
                posted.iter_mut().for_each(|x| *x -= coming.ante);
            }
            for (x, stack) in posted.iter_mut().zip(start) {
                *x = x.max(stack.min(LEFT[0] * coming.big));
            }
            let heads_up = all.heads_up(left, start, &posted, coming);
            for big in first..=first + usize::from(first > 0) {
                let hand = all.hand(left, big % n, start, posted.clone(), coming, &heads_up);
                all.hands.push(hand);
            }
        }
        all.before = all.play(coming.hands, 0, start, coming, None).0;
        all
    }

    /// What the hands to come make of every seat's stack after this hand, in big
    /// blinds, beyond its plain price and what they made of it before the hand.
    fn change(&self, stacks: &[f64]) -> Vec<f64> {
        let now = self.hands.last().expect("a hand to come").read(0, stacks);
        now.iter()
            .zip(&self.before)
            .map(|(now, before)| now - before)
            .collect()
    }

    /// Adding up losses in pairs misses what happens when three or more
    /// players go out together. With two left, the chips on the table are
    /// fixed, so one curve serves every pair of seats. Sample both orders,
    /// including the stacks of players who folded and the short stacks a
    /// blind can move by half a big blind in a hand.
    fn heads_up(
        &self,
        left: usize,
        start: &[f64],
        posted: &[f64],
        coming: &Coming,
    ) -> Vec<(f64, [f64; 2])> {
        if start.len() < 5 {
            return Vec::new();
        }
        let total = start.iter().sum::<f64>();
        let live = (1e-6 * coming.big).max(2.0 * CHIP);
        let mut points: Vec<_> = (0..=12)
            .map(|k| k as f64 * 0.5 * coming.big)
            .chain(LEFT.map(|x| x * coming.big))
            .chain(start.iter().chain(posted).copied())
            // Posting the whole stack as ante and having a live blind are
            // different games. Do not smooth that jump over a whole interval.
            .chain([coming.ante, coming.ante + live, total / 2.0])
            .filter(|&x| x <= total)
            .flat_map(|x| [x, total - x])
            .collect();
        points.sort_by(f64::total_cmp);
        points.dedup_by(|a, b| (*a - *b).abs() <= CHIP);
        points
            .into_par_iter()
            .map(|x| {
                let mut stacks = vec![0.0; start.len()];
                stacks[0] = x;
                stacks[1] = total - x;
                let value = self.play(left, 0, &stacks, coming, None).0;
                (x, [value[0], value[1]])
            })
            .collect()
    }

    /// The table of one hand.
    fn hand(
        &self,
        left: usize,
        big: usize,
        start: &[f64],
        posted: Vec<f64>,
        coming: &Coming,
        heads_up: &[(f64, [f64; 2])],
    ) -> Hand {
        let n = posted.len();
        let (_, first) = self.play(left, big, start, coming, None);
        let pot = start.iter().sum::<f64>() - posted.iter().sum::<f64>();
        // the correction when each of `lost` loses so much to seat `to`
        let correct = |lost: &[(usize, f64)], to: usize| -> Vec<f64> {
            let mut stacks = posted.clone();
            stacks[to] += pot;
            for &(from, chips) in lost {
                stacks[to] += chips;
                stacks[from] = (stacks[from] - chips).max(0.0);
            }
            self.play(left, big, &stacks, coming, Some(&first)).0
        };
        let less = |x: Vec<f64>, y: &[f64]| x.iter().zip(y).map(|(x, y)| x - y).collect();
        let won: Vec<Vec<f64>> = (0..n).into_par_iter().map(|to| correct(&[], to)).collect();
        let moves: Vec<Move> = (0..n * n)
            .into_par_iter()
            .map(|at| {
                let (from, to) = (at / n, at % n);
                if from == to {
                    return Move::default();
                }
                let stack = posted[from];
                let change = |lost: f64| less(correct(&[(from, lost)], to), &won[to]);
                let lost: Vec<f64> = LEFT
                    .iter()
                    .rev()
                    .map(|left| stack - left * coming.big)
                    .filter(|&lost| lost > 0.5 * coming.big)
                    .collect();
                Move {
                    some: lost
                        .into_par_iter()
                        .map(|lost| (lost, change(lost)))
                        .collect(),
                    all: change(stack),
                }
            })
            .collect();
        let both = (0..n * n * n)
            .into_par_iter()
            .map(|at| {
                let (a, c, to) = (at / n / n, at / n % n, at % n);
                if a >= c || to == a || to == c {
                    return Vec::new();
                }
                let more = less(correct(&[(a, posted[a]), (c, posted[c])], to), &won[to]);
                less(less(more, &moves[a * n + to].all), &moves[c * n + to].all)
            })
            .collect();
        Hand {
            left,
            big,
            posted,
            won,
            moves,
            both,
            heads_up: heads_up.to_vec(),
        }
    }

    /// Play the hand from `stacks`, with what follows it looked up: every
    /// seat's correction, and how it is played.
    fn play(
        &self,
        left: usize,
        big: usize,
        stacks: &[f64],
        coming: &Coming,
        from: Option<&Plan>,
    ) -> (Vec<f64>, Plan) {
        let later = |big: usize, after: &[f64]| self.table(left - 1, big).read(big, after);
        let rounds = if from.is_some() { ROUNDS } else { FIRST_ROUNDS };
        play(
            big,
            stacks,
            coming,
            rounds,
            from,
            (left > 1).then_some(&later),
        )
    }

    fn table(&self, left: usize, big: usize) -> &Hand {
        let same = |h: &&Hand| h.left == left;
        self.hands
            .iter()
            .filter(same)
            .find(|h| h.big == big)
            .or_else(|| self.hands.iter().rfind(same))
            .expect("the hand after it is worked out first")
    }
}

/// Play one hand from `stacks`: every seat's correction, and how it is played.
/// `later` prices the stacks it ends in when more hands follow.
fn play(
    big: usize,
    stacks: &[f64],
    coming: &Coming,
    rounds: usize,
    from: Option<&Plan>,
    later: Option<&Later>,
) -> (Vec<f64>, Plan) {
    let n = stacks.len();
    let seats: Vec<usize> = {
        let mut round: Vec<usize> = (0..n).map(|k| (big + k) % n).collect();
        round.retain(|&q| stacks[q] > CHIP);
        round.rotate_left(1); // the big blind acts last
        round
    };
    let m = seats.len();
    if m < 2 {
        return (vec![0.0; n], Plan::new(n));
    }
    let chips: Vec<f64> = seats.iter().map(|&q| stacks[q]).collect();
    let posted = Posted::new(&chips, coming);
    let ends = posted.endings(&chips);
    let mut worth = (coming.price)(&chips, &ends);
    worth.iter_mut().for_each(|x| *x *= coming.scale);
    if let Some(later) = later {
        let next = (seats[m - 1] + 1) % n;
        let mut after = vec![0.0; n];
        for (end, worth) in ends.iter().zip(worth.chunks_mut(m)) {
            after.fill(0.0);
            for (&q, x) in seats.iter().zip(end) {
                after[q] = *x;
            }
            let more = later(next, &after);
            for (&q, x) in seats.iter().zip(worth) {
                *x += more[q];
            }
        }
    }
    let now = (coming.price)(&chips, std::slice::from_ref(&chips));
    let (values, plan) = posted.solve(&seats, n, &worth, coming, rounds, from);
    let mut out = vec![0.0; n];
    for (k, &q) in seats.iter().enumerate() {
        out[q] = values[k] - now[k] * coming.scale;
    }
    (out, plan)
}

/// The correction of `stacks` with every hand to come played from the very
/// stacks it starts with.
fn played_out(left: usize, big: usize, stacks: &[f64], coming: &Coming, rounds: usize) -> Vec<f64> {
    let later = |big: usize, after: &[f64]| played_out(left - 1, big, after, coming, rounds);
    play(
        big,
        stacks,
        coming,
        rounds,
        None,
        (left > 1).then_some(&later),
    )
    .0
}

impl Hand {
    /// The correction of `stacks`.
    fn read(&self, big: usize, stacks: &[f64]) -> Vec<f64> {
        let n = stacks.len();
        let mut out = vec![0.0; n];
        let mut live = (0..n).filter(|&q| stacks[q] > CHIP);
        // As in play, there is no next hand at a table with one player left.
        let (Some(a), Some(b)) = (live.next(), live.next()) else {
            return out;
        };
        if self.heads_up.len() >= 2 && live.next().is_none() {
            // Use the actual next blind, even when table() had to fall back
            // to a different seat because several blinds have been skipped.
            let (bb, sb) = if a < big && big <= b { (b, a) } else { (a, b) };
            let x = stacks[bb];
            let above = self.heads_up.partition_point(|(s, _)| *s < x);
            let i = above.clamp(1, self.heads_up.len() - 1);
            let (lo, from) = self.heads_up[i - 1];
            let (hi, to) = self.heads_up[i];
            let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
            out[bb] = from[0] + t * (to[0] - from[0]);
            out[sb] = from[1] + t * (to[1] - from[1]);
            return out;
        }
        let gain = |b: usize| (stacks[b] - self.posted[b]).max(0.0);
        let gains: f64 = (0..n).map(gain).sum();
        let out_of_chips = |q: usize| stacks[q] <= CHIP;
        for b in (0..n).filter(|&b| gain(b) > CHIP) {
            let share = gain(b) / gains;
            mix(&mut out, &self.won[b], share);
            for a in 0..n {
                let lost = self.posted[a] - stacks[a];
                if out_of_chips(a) {
                    mix(&mut out, &self.moves[a * n + b].all, share);
                    for c in (a + 1..n).filter(|&c| out_of_chips(c)) {
                        mix(&mut out, &self.both[(a * n + c) * n + b], share);
                    }
                } else if lost > CHIP {
                    self.moves[a * n + b].add(lost, share, &mut out);
                }
            }
        }
        for (x, _) in out
            .iter_mut()
            .zip(stacks)
            .filter(|(_, stack)| **stack <= CHIP)
        {
            *x = 0.0;
        }
        out
    }
}

impl Move {
    /// Add `share` of what a loss of `lost` chips changes.
    fn add(&self, lost: f64, share: f64, out: &mut [f64]) {
        let Some(above) = self.some.iter().position(|(x, _)| *x >= lost) else {
            if let Some((_, last)) = self.some.last() {
                mix(out, last, share);
            }
            return;
        };
        let (high, change) = &self.some[above];
        if above == 0 {
            return mix(out, change, share * lost / high);
        }
        let (low, before) = &self.some[above - 1];
        let t = (lost - low) / (high - low);
        mix(out, before, share * (1.0 - t));
        mix(out, change, share * t);
    }
}

/// Add `share` of what changes.
fn mix(out: &mut [f64], change: &[f64], share: f64) {
    for (x, c) in out.iter_mut().zip(change) {
        *x += share * c;
    }
}

/// How often each seat shoves when it is folded to, and calls the shove of
/// another (`[shover * n + caller]`), by class.
#[derive(Clone)]
struct Plan {
    shove: Vec<Row>,
    call: Vec<Row>,
}

impl Plan {
    fn new(n: usize) -> Self {
        Self {
            shove: vec![[0.5; H]; n],
            call: vec![[0.3; H]; n * n],
        }
    }
}

/// A hand after the antes and blinds are in, players in the order they act.
struct Posted {
    /// Antes and blinds, and what is left to play for with the blind counted in.
    dead: Vec<f64>,
    blind: Vec<f64>,
    live: Vec<f64>,
}

impl Posted {
    fn new(chips: &[f64], coming: &Coming) -> Self {
        let m = chips.len();
        let mut dead: Vec<f64> = chips.iter().map(|x| x.min(coming.ante)).collect();
        let mut blind = vec![0.0; m];
        blind[m - 2] = coming.small.min(chips[m - 2] - dead[m - 2]);
        blind[m - 1] = coming.big.min(chips[m - 1] - dead[m - 1]);
        // the big blind's own ante comes after the blind
        dead[m - 1] += coming
            .big_ante
            .min(chips[m - 1] - dead[m - 1] - blind[m - 1]);
        let live = chips.iter().zip(&dead).map(|(x, d)| x - d).collect();
        Self { dead, blind, live }
    }

    /// All-in from the antes and blinds alone.
    fn forced(&self, i: usize) -> bool {
        self.live[i] - self.blind[i] <= CHIP
    }

    /// Where the endings of a shove of `i` and a call of `k` begin.
    fn duel(&self, i: usize, k: usize) -> usize {
        let m = self.live.len();
        m + 2 * (i * m - i * (i + 1) / 2 + k - i - 1)
    }

    /// The stacks after the hand: everyone folds to seat 0, to seat 1, ... (the
    /// last is the big blind), then for every shover and caller the shover wins,
    /// the caller wins.
    fn endings(&self, chips: &[f64]) -> Vec<Vec<f64>> {
        let m = chips.len();
        let dead: f64 = self.dead.iter().sum();
        let pot = dead + self.blind.iter().sum::<f64>();
        let folded: Vec<f64> = (0..m).map(|i| self.live[i] - self.blind[i]).collect();
        let mut out = Vec::with_capacity(m * m);
        for i in 0..m {
            let mut end = folded.clone();
            end[i] += pot;
            out.push(end);
        }
        for i in 0..m {
            for k in i + 1..m {
                let (a, b) = (self.live[i], self.live[k]);
                let level = a.min(b);
                let others = (0..m).filter(|&q| q != i && q != k);
                let blinds: f64 = others.clone().map(|q| self.blind[q]).sum();
                // a blind above what the shorter one has goes to the other
                let fits: f64 = others.map(|q| self.blind[q].min(level)).sum();
                let main = 2.0 * level + dead + fits;
                let mut end = folded.clone();
                (end[i], end[k]) = (a - level, b - level);
                end[if a > b { i } else { k }] += blinds - fits;
                let mut lost = end.clone();
                end[i] += main;
                lost[k] += main;
                out.push(end);
                out.push(lost);
            }
        }
        out
    }

    /// Solve it for the players' worth after each ending (bb). Gives every
    /// player's value, and the plan by seat.
    fn solve(
        &self,
        seats: &[usize],
        n: usize,
        worth: &[f64],
        coming: &Coming,
        rounds: usize,
        from: Option<&Plan>,
    ) -> (Vec<f64>, Plan) {
        let m = seats.len();
        let at = |end: usize| &worth[end * m..][..m];
        let start = from.cloned().unwrap_or_else(|| Plan::new(n));
        let weight = if from.is_some() { HOLD } else { 0.0 };
        let mut shove: Vec<Choice> = seats
            .iter()
            .map(|&q| Choice::new(&start.shove[q], weight))
            .collect();
        let mut call: Vec<Choice> = (0..m * m)
            .map(|x| Choice::new(&start.call[seats[x / m] * n + seats[x % m]], weight))
            .collect();
        for i in 0..m {
            if self.forced(i) {
                // a blind that is all-in plays any hand, other players none
                let plays = if self.blind[i] > 0.0 { 1.0 } else { 0.0 };
                shove[i].fix(plays);
                (0..i).for_each(|k| call[k * m + i].fix(plays));
            }
        }
        let mut values = Vec::new();
        for round in 0..=rounds {
            let last = round == rounds;
            if last {
                shove.iter_mut().chain(&mut call).for_each(Choice::settle);
            }
            // folded to the big blind
            let mut rest = at(m - 1).to_vec();
            for i in (0..m - 1).rev() {
                let (range, shoves) = weigh(&shove[i].now, coming.dealt);
                let beats_shover = against(&range, coming.equity);
                let mut folded = at(i).to_vec();
                let mut wins = [at(i)[i]; H];
                for k in (i + 1..m).rev() {
                    let c = &mut call[i * m + k];
                    let (callers, calls) = weigh(&c.now, coming.dealt);
                    let beats_caller = against(&callers, coming.equity);
                    let end = self.duel(i, k);
                    let (won, lost) = (at(end), at(end + 1));
                    let mut caller_wins = 0.0;
                    let mut gain = [0f32; H];
                    for h in 0..H {
                        let win = beats_shover[h] as f64 / shoves.max(1e-9);
                        gain[h] = (won[k] + win * (lost[k] - won[k]) - folded[k]) as f32;
                        caller_wins += callers[h] as f64 * win;
                        let win = beats_caller[h] as f64;
                        wins[h] =
                            (1.0 - calls) * wins[h] + calls * lost[i] + win * (won[i] - lost[i]);
                    }
                    for x in 0..m {
                        folded[x] = (1.0 - calls) * folded[x]
                            + calls * won[x]
                            + caller_wins * (lost[x] - won[x]);
                    }
                    if !last {
                        c.learn(&gain, round);
                    }
                }
                let gain: Row = std::array::from_fn(|h| (wins[h] - rest[i]) as f32);
                for x in 0..m {
                    rest[x] = (1.0 - shoves) * rest[x] + shoves * folded[x];
                }
                if !last {
                    shove[i].learn(&gain, round);
                }
            }
            values = rest;
        }
        let mut plan = start;
        for (i, &q) in seats.iter().enumerate() {
            plan.shove[q] = shove[i].now;
            for (k, &r) in seats.iter().enumerate().skip(i + 1) {
                plan.call[q * n + r] = call[i * m + k].now;
            }
        }
        (values, plan)
    }
}

/// One decision with two choices, learned by regret matching (CFR+).
struct Choice {
    now: Row,
    regret: [Row; 2],
    sum: Row,
    weight: f32,
    fixed: bool,
}

impl Choice {
    fn new(from: &Row, weight: f32) -> Self {
        let regret = [from.map(|x| x * weight), from.map(|x| (1.0 - x) * weight)];
        Self {
            now: *from,
            regret,
            sum: NONE,
            weight: 0.0,
            fixed: false,
        }
    }

    fn fix(&mut self, to: f32) {
        self.now = [to; H];
        self.fixed = true;
    }

    /// `gain` is what playing the hand is worth beyond folding it.
    fn learn(&mut self, gain: &Row, round: usize) {
        if self.fixed {
            return;
        }
        let w = ((round + 1) * (round + 1)) as f32;
        self.weight += w;
        let [play, fold] = &mut self.regret;
        for h in 0..H {
            self.sum[h] += w * self.now[h];
            let mean = gain[h] * self.now[h];
            play[h] = (play[h] + gain[h] - mean).max(0.0);
            fold[h] = (fold[h] - mean).max(0.0);
            let both = play[h] + fold[h];
            let next = play[h] / both.max(f32::MIN_POSITIVE);
            self.now[h] = if both > 0.0 { next } else { self.now[h] };
        }
    }

    /// From here on play the average of all rounds.
    fn settle(&mut self) {
        if !self.fixed && self.weight > 0.0 {
            self.now = self.sum.map(|x| x / self.weight);
        }
    }
}

/// The hands played, by how often they are dealt, and their sum.
fn weigh(play: &Row, dealt: &[f32]) -> (Row, f64) {
    let range: Row = std::array::from_fn(|h| play[h] * dealt[h]);
    (range, range.iter().map(|&x| x as f64).sum())
}

/// For every class the chance that a hand of `range` is dealt and it beats it.
fn against(range: &Row, equity: &[f32]) -> Row {
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
        // SAFETY: the processor has both
        return unsafe { against_avx2(range, equity) };
    }
    against_portable(range, equity)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn against_avx2(range: &Row, equity: &[f32]) -> Row {
    against_portable(range, equity)
}

#[inline(always)]
fn against_portable(range: &Row, equity: &[f32]) -> Row {
    let mut out = NONE;
    // four of the hands it holds at a time
    let mut held = [(0.0, &NONE); 4];
    let mut count = 0;
    let rows = equity.as_chunks::<H>().0;
    let mut add = |held: &[(f32, &Row); 4]| {
        let [(a, ra), (b, rb), (c, rc), (d, rd)] = *held;
        for h in 0..H {
            out[h] += a * ra[h] + b * rb[h] + c * rc[h] + d * rd[h];
        }
    };
    for (&x, row) in range.iter().zip(rows) {
        if x > 0.0 {
            held[count] = (x, row);
            count += 1;
            if count == 4 {
                add(&held);
                held = [(0.0, &NONE); 4];
                count = 0;
            }
        }
    }
    if count > 0 {
        add(&held);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icm::icm_after_hand;

    /// A made-up deck: the lower the class, the better.
    fn deck() -> (Vec<f32>, Vec<f32>) {
        let beats = |h: usize, j: usize| 0.5 + 0.35 * (j as f32 - h as f32) / H as f32;
        let equity = (0..H * H).map(|at| beats(at % H, at / H)).collect();
        (equity, vec![1.0 / H as f32; H])
    }

    fn rules<'a>(
        hands: usize,
        deck: &'a (Vec<f32>, Vec<f32>),
        scale: f64,
        price: &'a Price<'a>,
    ) -> Coming<'a> {
        let (equity, dealt) = (&deck.0[..], &deck.1[..]);
        Coming {
            hands,
            small: 0.5,
            big: 1.0,
            ante: 0.1,
            big_ante: 0.5,
            equity,
            dealt,
            scale,
            price,
        }
    }

    fn prizes(payouts: &[f64]) -> impl Fn(&[f64], &[Vec<f64>]) -> Vec<f64> + Sync + '_ {
        move |before, after| {
            after
                .iter()
                .flat_map(|x| icm_after_hand(before, x, &[], payouts).0)
                .collect()
        }
    }

    /// No chips appear or vanish, however short the stacks that have to post,
    /// and a blind the others cannot match goes back.
    #[test]
    fn a_hand_keeps_its_chips() {
        let deck = deck();
        let rules = rules(1, &deck, 1.0, &|_, _| Vec::new());
        for chips in [
            vec![8.0, 3.0, 6.0, 9.0],
            vec![5.0, 0.05, 0.3, 0.4],
            vec![0.2, 7.0, 0.55, 1.2],
            vec![4.0, 0.7],
            vec![0.3, 9.0],
        ] {
            let all: f64 = chips.iter().sum();
            let m = chips.len();
            let posted = Posted::new(&chips, &rules);
            let ends = posted.endings(&chips);
            assert_eq!(ends.len(), m + m * (m - 1));
            for end in &ends {
                assert!(
                    (end.iter().sum::<f64>() - all).abs() < 1e-9,
                    "{chips:?}: {end:?}"
                );
                assert!(end.iter().all(|&x| x > -1e-9), "{chips:?}: {end:?}");
            }
        }
        // 0.9 all in against the big blind of 1: the small blind is in for 0.5
        let chips = [1.0, 5.0, 5.0];
        let posted = Posted::new(&chips, &rules);
        let end = &posted.endings(&chips)[posted.duel(0, 2) + 1];
        let pot = 0.3 + 0.5 + 0.5 + 2.0 * 0.9;
        assert!(
            (end[2] - (5.0 - 0.1 - 0.5 - 0.9 + pot)).abs() < 1e-9,
            "{end:?}"
        );
    }

    /// The sums come close to hands really played out: after a fold-out, and
    /// with two all in, for a short stack about to post and after it busted.
    #[test]
    fn the_sums_are_close_to_hands_played_out() {
        let deck = deck();
        let payouts = [50.0, 30.0, 20.0];
        let price = prizes(&payouts);
        let start = [5.0, 9.0, 7.0, 12.0];
        let rules = rules(2, &deck, 33.0 / 100.0, &price);
        let ahead = Ahead::new(&start, &rules);
        let before = played_out(2, 0, &start, &rules, FIRST_ROUNDS);
        let (mut moved, mut off) = (0.0f64, 0.0f64);
        for end in Posted::new(&start, &rules).endings(&start) {
            let want = played_out(2, 0, &end, &rules, FIRST_ROUNDS);
            let got = ahead.change(&end);
            assert!(
                got.iter().sum::<f64>().abs() < 0.05,
                "prizes are only shared out anew: {got:?}"
            );
            for q in 0..4 {
                let want = want[q] - before[q];
                moved = moved.max(want.abs());
                off = off.max((got[q] - want).abs());
            }
        }
        assert!(
            moved > 0.3 && off < 0.2 * moved,
            "{off} off, where it changes up to {moved}"
        );
    }

    #[test]
    fn no_next_hand_after_one_player_busts_the_other_three() {
        let deck = deck();
        let price = prizes(&[50.0, 30.0, 20.0]);
        let rules = rules(3, &deck, 0.16, &price);
        let start = [4.0; 4];
        let ahead = Ahead::new(&start, &rules);
        // The last hand has no continuation, but the price before it still counts.
        let before = &ahead.before;
        for winner in 0..4 {
            let mut end = [0.0; 4];
            end[winner] = 16.0;
            let got = ahead.change(&end);
            for q in 0..4 {
                assert!(
                    (got[q] + before[q]).abs() < 1e-9,
                    "winner {winner}, seat {q}: {} left after the last hand",
                    got[q] + before[q]
                );
            }
        }
    }

    #[test]
    fn three_busts_leave_a_heads_up_game() {
        let deck = deck();
        let price = prizes(&[50.0, 30.0, 20.0]);
        for hands in [1, 3] {
            let mut rules = rules(hands, &deck, 0.2, &price);
            rules.ante = 0.0;
            rules.big_ante = 0.0;
            let ahead = Ahead::new(&[4.0; 5], &rules);
            // The first player still in posts the next big blind. Try both
            // orders, including a player who folded the current big blind.
            for end in [
                [17.0, 0.0, 0.0, 0.0, 3.0],
                [0.0, 3.0, 0.0, 17.0, 0.0],
                [0.0, 10.0, 10.0, 0.0, 0.0],
            ] {
                let want = played_out(hands, 0, &end, &rules, FIRST_ROUNDS);
                let got = ahead.change(&end);
                for q in 0..5 {
                    let error = got[q] + ahead.before[q] - want[q];
                    let limit = if hands == 1 { 1e-9 } else { 0.01 };
                    assert!(
                        error.abs() < limit,
                        "{hands} hands, {end:?}, seat {q}: {error} off"
                    );
                }
            }
        }
    }

    #[test]
    fn last_two_with_a_short_blind_and_antes() {
        let deck = deck();
        let price = prizes(&[50.0, 30.0, 20.0]);
        for (ante, big_ante) in [(0.125, 0.0), (0.0, 1.0)] {
            let mut rules = rules(1, &deck, 0.2, &price);
            rules.ante = ante;
            rules.big_ante = big_ante;
            let ahead = Ahead::new(&[4.0; 5], &rules);
            let end = [0.0, 19.9, 0.0, 0.1, 0.0];
            for big in [0, 2, 4] {
                let want = played_out(1, big, &end, &rules, FIRST_ROUNDS);
                let got = ahead.table(1, big).read(big, &end);
                for q in 0..5 {
                    assert!(
                        (got[q] - want[q]).abs() < 1e-5,
                        "{big}: {got:?} vs {want:?}"
                    );
                }
            }
        }
    }

    /// With three players every hand to come is played out, close to what many
    /// more rounds give, and the prizes still add up. More hands than that are
    /// added up as at other tables.
    #[test]
    fn three_players_have_their_hands_played_out() {
        let deck = deck();
        let price = prizes(&[100.0, 70.0, 10.0]);
        let start = [6.0, 9.0, 4.0];
        let rules = |hands| rules(hands, &deck, 19.0 / 180.0, &price);
        let coming = rules(2);
        let ends = Posted::new(&start, &coming).endings(&start);
        let got = corrections(&start, &ends, &coming);
        let value = |x: &[f64]| played_out(2, 0, x, &coming, 1000);
        let before = value(&start);
        for (end, got) in ends.iter().zip(got.chunks(3)) {
            assert!(got.iter().sum::<f64>().abs() < 1e-6, "{end:?}: {got:?}");
            for ((got, now), before) in got.iter().zip(value(end)).zip(&before) {
                let off = got - (now - before);
                assert!(off.abs() < 0.02, "{end:?}: {off} off");
            }
        }
        let coming = rules(PLAYED_OUT + 1);
        let sums = Ahead::new(&start, &coming).change(&ends[0]);
        assert_eq!(corrections(&start, &ends[..1], &coming), sums);
    }

    /// Who posts next has the least of an equal stack, and who has just posted
    /// the most.
    #[test]
    fn the_next_big_blind_is_worth_less() {
        let deck = deck();
        let payouts = [50.0, 30.0, 20.0];
        let price = prizes(&payouts);
        let ahead = Ahead::new(&[6.0; 5], &rules(1, &deck, 0.3, &price));
        let least = ahead.before.iter().copied().fold(f64::INFINITY, f64::min);
        assert!(
            ahead.before[0] == least && least < -0.2,
            "{:?}",
            ahead.before
        );
    }
}
