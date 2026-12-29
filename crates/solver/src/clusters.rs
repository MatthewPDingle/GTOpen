//! Turn and river cards that play nearly alike, solved as one card.
//!
//! The quick first pass of a solve on the graphics card (`first_pass.rs`)
//! plays a smaller game than the real one: of every group of similar turn
//! cards, and of every group of similar river cards after each of those, one
//! card is solved and counts for the whole group. Two steps live here, the
//! same for two and three players:
//!
//! * which cards go together (`CardGroups`). Two rivers are alike when each
//!   hand wins about as often on both and the ranges as a whole are about as
//!   strong; for two turns the equity over all rivers to come counts, and how
//!   much it swings;
//! * what the solved card learned, handed to the others of its group
//!   (`hand_over`). A hand takes the regrets it has itself on the solved card
//!   when it is about as strong there, otherwise those of the hands that are
//!   (a made flush is not the same two cards on every river).
//!
//! The result is only a place to start from: the real game, with every card,
//! is solved from there to the usual measured accuracy.
//!
//! The method (earth mover's distance between equity distributions, medoids,
//! the equity-aligned hand-over) is Thomas-MMJ's, from pull request #291.

use std::collections::HashMap;

use rayon::prelude::*;

use crate::{
    cards::suit,
    game::Dealt,
    store::Store,
    tree::{KIND_ACTION, KIND_CHANCE, SENTINEL},
};

/// Steps an equity distribution is measured in.
const BINS: usize = 32;

/// How many groups the cards of each street go into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clusters {
    /// Turn cards, on a solve that starts on the flop.
    pub turns: usize,
    /// River cards after each turn card.
    pub rivers: usize,
}

/// The ranges and boards of a spot, for two or three players.
pub(crate) trait Ranges: Sync {
    fn players(&self) -> usize;
    /// The cards of the board the solve starts from.
    fn board_mask(&self) -> u64;
    fn weights(&self, p: usize) -> &[f32];
    /// Player `p`'s hands (strength, hand index) on the river that `dealt`
    /// completes, weakest first.
    fn strengths(&self, dealt: &Dealt, p: usize) -> &[(u32, u16)];
}

/// A solve whose regrets can be handed from card to card.
pub(crate) trait Learner: Sync {
    type Spot: Ranges;
    fn spot(&self) -> &Self::Spot;
    fn node(&self, n: u32) -> NodeRef<'_>;
    fn regrets(&self, p: usize) -> &Store;
    /// The card this solve walks for `card` after `dealt` (its suit twin, or
    /// `card` itself) and, unless that is `card`, what the suit swap makes of
    /// player `p`'s hand `i` (`swapped(k, p)[i]`).
    fn walked(&self, dealt: &Dealt, card: u8) -> (u8, Option<usize>);
    fn swapped(&self, k: usize, p: usize) -> &[u16];
}

/// The parts of a tree node the walk needs.
#[derive(Clone, Copy)]
pub(crate) struct NodeRef<'a> {
    pub kind: u8,
    pub player: usize,
    pub offset: u64,
    /// Action nodes: one child per action. Chance nodes: 52 slots by card.
    pub children: &'a [u32],
}

/// A branch that a first pass left out and the solved one it learns from.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Branch {
    /// The nodes behind the two cards.
    pub from: u32,
    pub to: u32,
    pub from_dealt: Dealt,
    pub to_dealt: Dealt,
}

fn cards_left(board_mask: u64) -> Vec<u8> {
    (0..52u8).filter(|&c| board_mask >> c & 1 == 0).collect()
}

/// Share of the opponent's range each of `mine` beats (a tie counts half).
fn beats(mine: &[(u32, u16)], theirs: &[(u32, u16)], weights: &[f32]) -> Vec<f32> {
    let weight = |i: usize| weights[theirs[i].1 as usize];
    let total: f32 = (0..theirs.len()).map(weight).sum();
    let share = if total > 0.0 { 1.0 / total } else { 0.0 };
    let (mut weaker, mut as_strong) = (0, 0);
    let (mut below, mut up_to) = (0.0f32, 0.0f32);
    mine.iter()
        .map(|&(strength, _)| {
            while weaker < theirs.len() && theirs[weaker].0 < strength {
                below += weight(weaker);
                weaker += 1;
            }
            if as_strong < weaker {
                (as_strong, up_to) = (weaker, below);
            }
            while as_strong < theirs.len() && theirs[as_strong].0 <= strength {
                up_to += weight(as_strong);
                as_strong += 1;
            }
            (0.5 * (below + up_to) * share).clamp(0.0, 1.0)
        })
        .collect()
}

/// How big a round of a flop solve is: strategy entries (a hand and an
/// action), without the turns and rivers that are only suit twins of others.
/// `entries`: those of the whole tree, nearly all of them on the river.
pub(crate) fn walked_entries<L: Learner>(solve: &L, entries: u64) -> f64 {
    let flop = Dealt::default();
    let cards = cards_left(solve.spot().board_mask());
    let mut walked = 0;
    for &turn in cards.iter().filter(|&&t| solve.walked(&flop, t).0 == t) {
        let after = flop.push(turn);
        let own = |&&r: &&u8| r != turn && solve.walked(&after, r).0 == r;
        walked += cards.iter().filter(own).count();
    }
    entries as f64 * walked as f64 / (cards.len() * (cards.len() - 1)) as f64
}

/// Running sum of a distribution over `BINS` steps from 0 to 1.
fn cumulative(values: impl Iterator<Item = (f32, f32)>) -> [f32; BINS] {
    let mut sums = [0.0f32; BINS];
    let mut total = 0.0;
    for (value, weight) in values.filter(|v| v.1 > 0.0) {
        sums[((value * BINS as f32) as usize).min(BINS - 1)] += weight;
        total += weight;
    }
    if total > 0.0 {
        let mut run = 0.0;
        for s in &mut sums {
            run += *s / total;
            *s = run;
        }
    }
    sums
}

/// Earth mover's distance between two distributions given as running sums.
fn moved(a: &[f32; BINS], b: &[f32; BINS]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>() / BINS as f32
}

/// One river board as one player sees it.
struct River {
    /// Equity of the hands in order of strength (`Ranges::strengths`).
    equity: Vec<f32>,
    /// The same by hand index; below 0: the hand holds a board card.
    of_hand: Vec<f32>,
    /// How the range's equity is spread.
    spread: [f32; BINS],
}

impl River {
    fn new<S: Ranges>(spot: &S, dealt: &Dealt, p: usize) -> River {
        let mine = spot.strengths(dealt, p);
        let mut shares = (0..spot.players())
            .filter(|&o| o != p)
            .map(|o| beats(mine, spot.strengths(dealt, o), spot.weights(o)));
        let mut equity = shares.next().expect("an opponent");
        for more in shares {
            // three players: between beating both at once and beating either
            for (e, x) in equity.iter_mut().zip(more) {
                *e = (0.5 * (*e * x) + 0.25 * (*e + x)).clamp(0.0, 1.0);
            }
        }
        let weights = spot.weights(p);
        let mut of_hand = vec![-1.0; weights.len()];
        for (&(_, h), &e) in mine.iter().zip(&equity) {
            of_hand[h as usize] = e;
        }
        let spread =
            cumulative((mine.iter().zip(&equity)).map(|(m, &e)| (e, weights[m.1 as usize])));
        River {
            equity,
            of_hand,
            spread,
        }
    }
}

/// The river boards of a spot, one `River` per player.
pub(crate) struct Rivers(HashMap<(u8, u8), Vec<River>>);

impl Rivers {
    /// The same board whichever of its cards came first.
    fn key(dealt: &Dealt) -> (u8, u8) {
        match dealt.len {
            1 => (dealt.cards[0], u8::MAX),
            _ => (
                dealt.cards[0].min(dealt.cards[1]),
                dealt.cards[0].max(dealt.cards[1]),
            ),
        }
    }

    /// Every river of `spot`. `flop`: two cards are still to come, not one.
    fn new<S: Ranges>(spot: &S, flop: bool) -> Rivers {
        let cards = cards_left(spot.board_mask());
        let one = |&c: &u8| Dealt::default().push(c);
        let boards: Vec<Dealt> = if flop {
            (cards.iter().enumerate())
                .flat_map(|(i, a)| cards[i + 1..].iter().map(move |&b| one(a).push(b)))
                .collect()
        } else {
            cards.iter().map(one).collect()
        };
        let views = |d: &Dealt| {
            let seats = 0..spot.players();
            (
                Self::key(d),
                seats.map(|p| River::new(spot, d, p)).collect(),
            )
        };
        Rivers(boards.par_iter().map(views).collect())
    }

    fn get(&self, dealt: &Dealt) -> &[River] {
        &self.0[&Self::key(dealt)]
    }
}

/// One turn card of a flop as one player sees it.
struct Turn {
    /// (equity over all rivers, how much it swings, hand), weakest first.
    hands: Vec<(f32, f32, u16)>,
    /// Where each hand is in `hands` (`usize::MAX`: it holds the card).
    place: Vec<usize>,
    /// How the range's equity, and its swing, are spread.
    spread: [f32; BINS],
    swing: [f32; BINS],
}

impl Turn {
    fn new<S: Ranges>(spot: &S, rivers: &Rivers, turn: u8, p: usize) -> Turn {
        let weights = spot.weights(p);
        let mut sums = vec![(0.0f32, 0.0f32, 0u32); weights.len()];
        let mut spread = [0.0f32; BINS];
        let mut boards = 0.0f32;
        for river in cards_left(spot.board_mask() | 1 << turn) {
            let view = &rivers.get(&Dealt::default().push(turn).push(river))[p];
            boards += 1.0;
            for (s, x) in spread.iter_mut().zip(view.spread) {
                *s += x;
            }
            for (s, &e) in sums.iter_mut().zip(&view.of_hand) {
                if e >= 0.0 {
                    *s = (s.0 + e, s.1 + e * e, s.2 + 1);
                }
            }
        }
        spread.iter_mut().for_each(|s| *s /= boards);
        let mut hands: Vec<(f32, f32, u16)> = (sums.iter().enumerate())
            .filter(|(_, s)| s.2 > 0)
            .map(|(h, &(sum, squares, n))| {
                let mean = sum / n as f32;
                let swing = (squares / n as f32 - mean * mean).max(0.0).sqrt();
                (mean, swing, h as u16)
            })
            .collect();
        let swing = cumulative(
            hands
                .iter()
                .map(|&(_, s, h)| (2.0 * s, weights[h as usize])),
        );
        hands.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2)));
        let mut place = vec![usize::MAX; weights.len()];
        for (i, &(_, _, h)) in hands.iter().enumerate() {
            place[h as usize] = i;
        }
        Turn {
            hands,
            place,
            spread,
            swing,
        }
    }
}

/// `count` x `count` distances, from the distance of each pair.
fn distances(count: usize, far: impl Fn(usize, usize) -> f32) -> Vec<f32> {
    let mut all = vec![0.0; count * count];
    for a in 0..count {
        for b in a + 1..count {
            let d = far(a, b);
            all[a * count + b] = d;
            all[b * count + a] = d;
        }
    }
    all
}

/// How differently two rivers play: hand by hand, and range by range.
fn river_distance<S: Ranges>(spot: &S, a: &[River], b: &[River]) -> f32 {
    let mut far = 0.0;
    for p in 0..spot.players() {
        let (mut sum, mut total) = (0.0f32, 0.0f32);
        let equities = a[p].of_hand.iter().zip(&b[p].of_hand);
        for ((&x, &y), &w) in equities.zip(spot.weights(p)) {
            if x >= 0.0 && y >= 0.0 {
                sum += w * (x - y).abs();
                total += w;
            }
        }
        if total > 0.0 {
            far += 0.5 * sum / total;
        }
        far += 0.5 * moved(&a[p].spread, &b[p].spread);
    }
    far
}

/// The same for two turns, with the swing of the equity to come.
fn turn_distance<S: Ranges>(spot: &S, a: &[Turn], b: &[Turn]) -> f32 {
    let mut far = 0.0;
    for p in 0..spot.players() {
        let (mut equity, mut swing, mut total) = (0.0f32, 0.0f32, 0.0f32);
        for &(mean, sd, h) in &a[p].hands {
            let at = b[p].place[h as usize];
            if at != usize::MAX {
                let w = spot.weights(p)[h as usize];
                equity += w * (mean - b[p].hands[at].0).abs();
                swing += w * 2.0 * (sd - b[p].hands[at].1).abs();
                total += w;
            }
        }
        if total > 0.0 {
            far += (0.35 * equity + 0.25 * swing) / total;
        }
        far += 0.25 * moved(&a[p].spread, &b[p].spread) + 0.15 * moved(&a[p].swing, &b[p].swing);
    }
    far
}

/// Which card is solved for each card, by the cards dealt before.
pub(crate) struct CardGroups {
    map: HashMap<(u8, u8), [u8; 52]>,
    rivers: Rivers,
}

impl CardGroups {
    /// `cards(dealt)`: the cards that would be solved after `dealt` without
    /// groups, and how many cards each of them already stands for.
    pub fn new<S: Ranges>(
        spot: &S,
        flop: bool,
        size: Clusters,
        cards: impl Fn(&Dealt) -> Vec<(u8, u32)> + Sync,
    ) -> CardGroups {
        let rivers = Rivers::new(spot, flop);
        let before = Dealt::default();
        let river_groups = |dealt: Dealt| {
            let cards = cards(&dealt);
            let far = |a: usize, b: usize| {
                let view = |i: usize| rivers.get(&dealt.push(cards[i].0));
                river_distance(spot, view(a), view(b))
            };
            (Self::key(&dealt), groups(&cards, size.rivers, far))
        };
        if !flop {
            return CardGroups {
                map: [river_groups(before)].into(),
                rivers,
            };
        }
        let turns = cards(&before);
        let views: Vec<Vec<Turn>> = (turns.par_iter())
            .map(|&(t, _)| {
                (0..spot.players())
                    .map(|p| Turn::new(spot, &rivers, t, p))
                    .collect()
            })
            .collect();
        let of_turn = groups(&turns, size.turns, |a, b| {
            turn_distance(spot, &views[a], &views[b])
        });
        // rivers only behind the turns that are solved
        let mut all: HashMap<_, _> = (turns.par_iter())
            .filter(|(t, _)| of_turn[*t as usize] == *t)
            .map(|&(t, _)| river_groups(before.push(t)))
            .collect();
        all.insert(Self::key(&before), of_turn);
        CardGroups { map: all, rivers }
    }

    fn key(dealt: &Dealt) -> (u8, u8) {
        (dealt.len, dealt.cards[0])
    }

    /// Card -> the card solved for it, after `dealt`.
    pub fn after(&self, dealt: &Dealt) -> &[u8; 52] {
        &self.map[&Self::key(dealt)]
    }

    /// Reuse the precomputed river equity tables during `hand_over`.
    pub fn into_rivers(self) -> Rivers {
        self.rivers
    }
}

/// Put `cards` (with how many cards each stands for) into at most `most`
/// groups and pick the card that is solved for each: join the two groups that
/// lose least by it until few enough are left, then move cards to the nearest
/// middle card a few times. Among middle cards that are as good as each other
/// the suits are kept in balance. Returns card -> the card solved for it.
fn groups(cards: &[(u8, u32)], most: usize, far: impl Fn(usize, usize) -> f32) -> [u8; 52] {
    let mut solved: [u8; 52] = std::array::from_fn(|c| c as u8);
    let m = cards.len();
    if most == 0 || m <= most {
        return solved;
    }
    let dist = distances(m, far);
    let weight = |x: usize| cards[x].1 as f32;
    let cost = |middle: usize, group: &[usize]| -> f32 {
        let row = &dist[middle * m..(middle + 1) * m];
        group.iter().map(|&x| weight(x) * row[x]).sum()
    };
    let middle = |group: &[usize]| -> (usize, f32) {
        let costs = group.iter().map(|&x| (x, cost(x, group)));
        costs.min_by(|a, b| a.1.total_cmp(&b.1)).expect("a card")
    };

    let mut all: Vec<Vec<usize>> = (0..m).map(|i| vec![i]).collect();
    let mut costs = vec![0.0f32; m];
    let mut joined = Vec::with_capacity(m);
    while all.len() > most {
        let mut best = (0, 1, f32::INFINITY, 0.0);
        for i in 0..all.len() {
            for j in i + 1..all.len() {
                joined.clear();
                joined.extend_from_slice(&all[i]);
                joined.extend_from_slice(&all[j]);
                let together = middle(&joined).1;
                // the last part keeps groups of equal cards even in size
                let size: f32 = joined.iter().map(|&x| weight(x)).sum();
                let loss = together - costs[i] - costs[j] + 1e-4 * size;
                if loss < best.2 {
                    best = (i, j, loss, together);
                }
            }
        }
        let (i, j, _, together) = best;
        let other = all.remove(j);
        costs.remove(j);
        all[i].extend(other);
        costs[i] = together;
    }

    let mut middles: Vec<usize> = all.iter().map(|g| middle(g).0).collect();
    for _ in 0..4 {
        let mut next: Vec<Vec<usize>> = middles.iter().map(|&x| vec![x]).collect();
        let mut size: Vec<f32> = middles.iter().map(|&x| weight(x)).collect();
        for x in (0..m).filter(|x| !middles.contains(x)) {
            let (mut best, mut near) = (0, f32::INFINITY);
            for (g, &mid) in middles.iter().enumerate() {
                let d = dist[x * m + mid];
                if d + 1e-5 < near || ((d - near).abs() <= 1e-5 && size[g] < size[best]) {
                    (best, near) = (g, d);
                }
            }
            next[best].push(x);
            size[best] += weight(x);
        }
        let moved: Vec<usize> = next.iter().map(|g| middle(g).0).collect();
        all = next;
        if moved == middles {
            break;
        }
        middles = moved;
    }

    let size = |g: &[usize]| g.iter().map(|&x| cards[x].1).sum::<u32>();
    all.sort_by_key(|g| std::cmp::Reverse(size(g)));
    let mut per_suit = [0u32; 4];
    for group in &all {
        let least = middle(group).1;
        let card = (group.iter())
            .filter(|&&x| cost(x, group) <= least + 1e-4)
            .map(|&x| cards[x].0)
            .min_by_key(|&c| (per_suit[suit(c) as usize], suit(c)))
            .expect("the middle card itself");
        per_suit[suit(card) as usize] += size(group);
        for &x in group {
            solved[cards[x].0 as usize] = card;
        }
    }
    solved
}

/// Whose regrets each hand of one player starts from: the mean of these hands
/// on the other board (none: the hand holds a board card).
#[derive(Default)]
struct HandMap {
    /// Where each hand's list ends in `from`.
    ends: Vec<u32>,
    from: Vec<u16>,
}

impl HandMap {
    fn new(lists: Vec<Vec<u16>>) -> HandMap {
        let mut map = HandMap::default();
        for list in lists {
            map.from.extend(list);
            map.ends.push(map.from.len() as u32);
        }
        map
    }

    /// Fill `out` (actions x hands) from `held`, the other board's.
    fn apply(&self, held: &[f32], out: &mut [f32]) {
        let nh = self.ends.len();
        for (held, out) in held.chunks_exact(nh).zip(out.chunks_exact_mut(nh)) {
            let mut start = 0;
            for (o, &end) in out.iter_mut().zip(&self.ends) {
                let list = &self.from[start..end as usize];
                start = end as usize;
                *o = match list {
                    [] => 0.0,
                    [one] => held[*one as usize],
                    _ => list.iter().map(|&h| held[h as usize]).sum::<f32>() / list.len() as f32,
                };
            }
        }
    }
}

/// Position in `sorted` (within `span`) of the value nearest to `x`.
fn nearest(sorted: &[f32], span: std::ops::Range<usize>, x: f32) -> usize {
    let at = span.start + sorted[span.clone()].partition_point(|&e| e < x);
    if at == span.start {
        at
    } else if at == span.end || x - sorted[at - 1] <= sorted[at] - x {
        at - 1
    } else {
        at
    }
}

/// Hands of player `p` on the river `to`, from those on the river `from`.
fn river_map<S: Ranges>(spot: &S, rivers: &Rivers, from: &Dealt, to: &Dealt, p: usize) -> HandMap {
    /// The kind of hand (pair, flush, ...) is in the top bits of a strength.
    const KIND: u32 = 20;
    let (theirs, mine) = (spot.strengths(from, p), spot.strengths(to, p));
    let (equity, wanted) = (&rivers.get(from)[p].equity, &rivers.get(to)[p].equity);
    let mut lists = vec![Vec::new(); spot.weights(p).len()];
    if theirs.is_empty() {
        return HandMap::new(lists);
    }
    let kind = |i: usize| theirs[i].0 >> KIND;
    let mut place = vec![usize::MAX; lists.len()];
    for (i, &(_, h)) in theirs.iter().enumerate() {
        place[h as usize] = i;
    }
    for (&(strength, h), &e) in mine.iter().zip(wanted) {
        let same_kind = strength >> KIND;
        let own = place[h as usize];
        if own != usize::MAX && kind(own) == same_kind && (equity[own] - e).abs() <= 0.03 {
            lists[h as usize] = vec![h];
            continue;
        }
        // hands of the same kind if one is close, else any of that equity
        let lo = theirs.partition_point(|t| t.0 >> KIND < same_kind);
        let hi = theirs.partition_point(|t| t.0 >> KIND <= same_kind);
        let of_kind = (lo < hi).then(|| nearest(equity, lo..hi, e));
        let at = of_kind
            .filter(|&i| (equity[i] - e).abs() <= 0.10)
            .unwrap_or_else(|| nearest(equity, 0..theirs.len(), e));
        let close = |i: &usize| kind(*i) == kind(at) && (equity[*i] - e).abs() <= 0.04;
        let below = (at.saturating_sub(4)..at).rev().take_while(close).count();
        let above = (at + 1..theirs.len().min(at + 5)).take_while(close).count();
        let around = &theirs[at - below..=at + above];
        lists[h as usize] = around.iter().map(|t| t.1).collect();
    }
    HandMap::new(lists)
}

/// The same between two turns: the hand itself if its equity and its swing
/// are about the same there, else up to four hands that come closest.
fn turn_map(from: &Turn, to: &Turn) -> HandMap {
    let mut lists = vec![Vec::new(); to.place.len()];
    for &(mean, swing, h) in &to.hands {
        let own = from.place[h as usize];
        if own != usize::MAX {
            let (m, s, _) = from.hands[own];
            if (m - mean).abs() <= 0.03 && (s - swing).abs() <= 0.04 {
                lists[h as usize] = vec![h];
                continue;
            }
        }
        let mut near: [(f32, u16); 4] = [(f32::INFINITY, 0); 4];
        for &(m, s, other) in &from.hands {
            let far = (m - mean).abs() + 1.5 * (s - swing).abs();
            let at = near.partition_point(|n| n.0 <= far);
            if at < near.len() {
                near[at..].rotate_right(1);
                near[at] = (far, other);
            }
        }
        let reach = (near[0].0 + 0.03).min(0.08).max(near[0].0);
        let close = near.iter().take_while(|n| n.0 <= reach && n.0.is_finite());
        lists[h as usize] = close.map(|n| n.1).collect();
    }
    HandMap::new(lists)
}

/// Room for one decision, reused from node to node.
#[derive(Default)]
struct Room {
    held: Vec<f32>,
    out: Vec<f32>,
}

/// Hand the regrets of every decision of one street down from `from` to `to`
/// (branches of the same shape). `next` gets the chance nodes at their ends.
fn hand_street<L: Learner>(
    solve: &L,
    (from, to): (u32, u32),
    maps: &[HandMap],
    room: &mut Room,
    mut next: impl FnMut(&mut Room, NodeRef, NodeRef),
) {
    let mut todo = vec![(from, to)];
    while let Some((from, to)) = todo.pop() {
        let (a, b) = (solve.node(from), solve.node(to));
        debug_assert_eq!(a.kind, b.kind);
        match a.kind {
            KIND_ACTION => {
                if a.offset != crate::tree::NO_DATA && b.offset != crate::tree::NO_DATA {
                    let map = &maps[a.player];
                    let n = a.children.len() * map.ends.len();
                    room.held.resize(n, 0.0);
                    room.out.resize(n, 0.0);
                    let store = solve.regrets(a.player);
                    // SAFETY: a branch is written by the one task that has it as
                    // its `to`, and the branches read here are written by none
                    unsafe { store.read_f32(from, a.offset, n, &mut room.held) };
                    map.apply(&room.held, &mut room.out);
                    unsafe { store.write_f32(to, b.offset, n, &room.out) };
                }
                todo.extend(a.children.iter().copied().zip(b.children.iter().copied()));
            }
            KIND_CHANCE => next(room, a, b),
            _ => {}
        }
    }
}

/// Give the branches a first pass left out what it learned: `rivers` behind
/// the turn cards it solved (or on a turn board), then whole `turns`.
pub(crate) fn hand_over<L: Learner>(
    solve: &L,
    rivers: &[Branch],
    turns: &[Branch],
    cached_rivers: Option<&Rivers>,
) {
    let spot = solve.spot();
    let Some(any) = rivers.iter().chain(turns).next() else {
        return;
    };
    let flop = !turns.is_empty() || any.to_dealt.len == 2;
    let owned_boards;
    let boards = match cached_rivers {
        Some(r) => r,
        None => {
            owned_boards = Rivers::new(spot, flop);
            &owned_boards
        }
    };
    let seats = || 0..spot.players();
    type Pair = ((u8, [u8; 2]), (u8, [u8; 2]));
    let pair = |b: &Branch| -> Pair {
        (
            (b.from_dealt.len, b.from_dealt.cards),
            (b.to_dealt.len, b.to_dealt.cards),
        )
    };
    // many branches of the tree share two boards: one map for all of them
    let firsts = |branches: &[Branch]| -> Vec<Branch> {
        let mut seen = std::collections::HashSet::new();
        let new = branches.iter().filter(|b| seen.insert(pair(b)));
        new.copied().collect()
    };

    let maps: HashMap<Pair, Vec<HandMap>> = (firsts(rivers).par_iter())
        .map(|b| {
            let map = |p| river_map(spot, boards, &b.from_dealt, &b.to_dealt, p);
            (pair(b), seats().map(map).collect())
        })
        .collect();
    (rivers.par_iter()).for_each_init(Room::default, |room, b| {
        hand_street(solve, (b.from, b.to), &maps[&pair(b)], room, |_, _, _| {});
    });

    // whole turns: each river from the one it is most like behind the other
    struct TurnPair {
        hands: Vec<HandMap>,
        /// By river card: the card it learns from, and how its hands map.
        rivers: Vec<Option<(u8, Vec<HandMap>)>>,
    }
    let unique_turns = firsts(turns);
    let mut turn_cards: Vec<u8> = unique_turns
        .iter()
        .flat_map(|b| [b.from_dealt.cards[0], b.to_dealt.cards[0]])
        .collect();
    turn_cards.sort_unstable();
    turn_cards.dedup();
    let turn_views: HashMap<u8, Vec<Turn>> = turn_cards
        .par_iter()
        .map(|&c| (c, seats().map(|p| Turn::new(spot, boards, c, p)).collect()))
        .collect();
    let turn_pairs: HashMap<Pair, TurnPair> = (unique_turns.par_iter())
        .map(|b| {
            let (from, to) = (b.from_dealt.cards[0], b.to_dealt.cards[0]);
            let (from_v, to_v) = (&turn_views[&from], &turn_views[&to]);
            let hands = seats().map(|p| turn_map(&from_v[p], &to_v[p]));
            let river = |card: u8| {
                let dealt = b.to_dealt.push(card);
                let like = most_like(spot, boards, from, &dealt);
                let from_dealt = b.from_dealt.push(like);
                let mut maps: Vec<HandMap> = seats()
                    .map(|p| river_map(spot, boards, &from_dealt, &dealt, p))
                    .collect();
                // what a suit twin learned is in the branch that was walked
                let (walked, swap) = solve.walked(&b.from_dealt, like);
                if let Some(k) = swap {
                    for (p, map) in maps.iter_mut().enumerate() {
                        let table = solve.swapped(k, p);
                        map.from.iter_mut().for_each(|h| *h = table[*h as usize]);
                    }
                }
                (walked, maps)
            };
            let left = spot.board_mask() | 1 << to;
            let needed = |c: u8| left >> c & 1 == 0 && solve.walked(&b.to_dealt, c).0 == c;
            let pair_maps = TurnPair {
                hands: hands.collect(),
                rivers: (0..52u8).map(|c| needed(c).then(|| river(c))).collect(),
            };
            (pair(b), pair_maps)
        })
        .collect();
    (turns.par_iter()).for_each_init(Room::default, |room, b| {
        let maps = &turn_pairs[&pair(b)];
        hand_street(solve, (b.from, b.to), &maps.hands, room, |room, a, b| {
            for (card, river) in maps.rivers.iter().enumerate() {
                let Some((like, hands)) = river else { continue };
                let (from, to) = (a.children[*like as usize], b.children[card]);
                if from != SENTINEL && to != SENTINEL {
                    hand_street(solve, (from, to), hands, room, |_, _, _| {});
                }
            }
        });
    });
}

/// The river after the turn `turn` on which the ranges stand most like they
/// do on `dealt`; the same card wins when it is about as good.
fn most_like<S: Ranges>(spot: &S, rivers: &Rivers, turn: u8, dealt: &Dealt) -> u8 {
    let [to_turn, river] = dealt.cards;
    let same = if river == turn { to_turn } else { river };
    let wanted = rivers.get(dealt);
    let far = |card: u8| {
        let there = rivers.get(&Dealt::default().push(turn).push(card));
        let apart = wanted.iter().zip(there);
        let sum: f32 = apart.map(|(a, b)| moved(&a.spread, &b.spread)).sum();
        let bonus = if card == same { 0.015 } else { 0.0 };
        sum / spot.players() as f32 - bonus
    };
    let left = cards_left(spot.board_mask() | 1 << turn);
    let scored = left.into_iter().map(|c| (c, far(c)));
    let best = scored.min_by(|a, b| a.1.total_cmp(&b.1));
    best.expect("a river to come").0
}

impl Ranges for crate::game::Spot {
    fn players(&self) -> usize {
        2
    }
    fn board_mask(&self) -> u64 {
        self.board_mask
    }
    fn weights(&self, p: usize) -> &[f32] {
        &self.weights[p]
    }
    fn strengths(&self, dealt: &Dealt, p: usize) -> &[(u32, u16)] {
        &self.river.get(dealt).sorted[p]
    }
}

impl Learner for crate::cfr::Solver {
    type Spot = crate::game::Spot;
    fn spot(&self) -> &Self::Spot {
        &self.spot
    }
    fn node(&self, n: u32) -> NodeRef<'_> {
        let tree = &self.spot.tree;
        let node = &tree.nodes[n as usize];
        let count = if node.kind == KIND_CHANCE {
            52
        } else {
            node.num_children as usize
        };
        NodeRef {
            kind: node.kind,
            player: node.player as usize,
            offset: node.data_offset,
            children: &tree.children[node.children_start as usize..][..count],
        }
    }
    fn regrets(&self, p: usize) -> &Store {
        &self.regrets[p]
    }
    fn walked(&self, dealt: &Dealt, card: u8) -> (u8, Option<usize>) {
        if !self.use_isomorphism || self.spot.suit_perms.len() < 2 {
            return (card, None);
        }
        let valid = self.spot.perms_fixing(dealt);
        let twin = |&k: &usize| crate::cards::permute_card(card, &self.spot.suit_perms[k]);
        match valid.into_iter().min_by_key(twin) {
            Some(k) if twin(&k) < card => (twin(&k), Some(k)),
            _ => (card, None),
        }
    }
    fn swapped(&self, k: usize, p: usize) -> &[u16] {
        &self.spot.hand_perm[p][k]
    }
}

impl Ranges for crate::multiway::MwSpot {
    fn players(&self) -> usize {
        crate::multiway::NP
    }
    fn board_mask(&self) -> u64 {
        self.board_mask
    }
    fn weights(&self, p: usize) -> &[f32] {
        &self.weights[p]
    }
    fn strengths(&self, dealt: &Dealt, p: usize) -> &[(u32, u16)] {
        &self.river.get(&dealt.cards[..dealt.len as usize]).sorted[p]
    }
}

impl Learner for crate::multiway::MwSolver {
    type Spot = crate::multiway::MwSpot;
    fn spot(&self) -> &Self::Spot {
        &self.spot
    }
    fn node(&self, n: u32) -> NodeRef<'_> {
        let tree = &self.spot.tree;
        let node = &tree.nodes[n as usize];
        let count = if node.kind == KIND_CHANCE {
            52
        } else {
            node.num_children as usize
        };
        NodeRef {
            kind: node.kind,
            player: node.player as usize,
            offset: node.data_offset,
            children: &tree.children[node.children_start as usize..][..count],
        }
    }
    fn regrets(&self, p: usize) -> &Store {
        &self.regrets[p]
    }
    fn walked(&self, dealt: &Dealt, card: u8) -> (u8, Option<usize>) {
        if !self.use_isomorphism {
            return (card, None);
        }
        let valid = (self.spot).perms_fixing(&dealt.cards[..dealt.len as usize]);
        match self.spot.card_rep(card, &valid) {
            (rep, k) if rep != card => (rep, Some(k)),
            _ => (card, None),
        }
    }
    fn swapped(&self, k: usize, p: usize) -> &[u16] {
        &self.spot.hand_perm[p][k]
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    #[cfg(feature = "card")]
    use crate::gpu::plan::{GpuPlan, PlanOptions};
    #[cfg(not(feature = "card"))]
    use crate::metal::plan::{GpuPlan, PlanOptions};
    use crate::{
        cfr::Solver,
        game::{Spot, SpotConfig},
        tree::{parse_sizes, StreetSizing, TreeConfig},
        warm::WARM_CLOCK,
    };

    const SIZE: Clusters = Clusters {
        turns: 12,
        rivers: 12,
    };

    /// Cards on a line: the distance is that between their places.
    fn on_a_line(places: &[f32], counts: &[u32], most: usize) -> Vec<u8> {
        let cards: Vec<(u8, u32)> = (0..).zip(counts.iter().copied()).collect();
        let solved = groups(&cards, most, |a, b| (places[a] - places[b]).abs());
        solved[..places.len()].to_vec()
    }

    #[test]
    fn cards_that_play_alike_share_a_group() {
        let places = [0.0, 0.1, 0.2, 5.0, 5.1, 9.0];
        // the middle card of the first three stands for them
        assert_eq!(on_a_line(&places, &[1; 6], 3)[..3], [1, 1, 1]);
        assert_eq!(on_a_line(&places, &[1; 6], 3)[5], 5);
        // a card that already stands for many pulls the choice to itself
        assert_eq!(
            on_a_line(&places, &[9, 1, 1, 1, 9, 1], 3)[..5],
            [0, 0, 0, 4, 4]
        );
        // nothing to do
        assert_eq!(on_a_line(&places, &[1; 6], 6), [0, 1, 2, 3, 4, 5]);
        assert_eq!(on_a_line(&places, &[1; 6], 0), [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn equity_counts_ties_as_half() {
        let mine = [(1, 0), (3, 1), (3, 2), (9, 3)];
        let theirs = [(2, 0), (3, 1), (5, 2)];
        let share = beats(&mine, &theirs, &[1.0, 2.0, 1.0]);
        assert_eq!(share, [0.0, 0.5, 0.5, 1.0]);
    }

    fn spot(board: &str) -> Arc<Spot> {
        let street = || StreetSizing {
            bet: parse_sizes("60").unwrap(),
            raise: vec![],
            donk: vec![],
        };
        let streets = || [street(), street(), street()];
        let spot = Spot::new(SpotConfig {
            board: board.into(),
            range_oop: "AA,KK,TT,99,AKs,AQs,JTs,87s,76s".into(),
            range_ip: "AA,QQ,TT,77,AQs,KQs,QJs,98s,65s".into(),
            tree: TreeConfig {
                starting_pot: 10.0,
                effective_stack: 40.0,
                oop: streets(),
                ip: streets(),
                ..Default::default()
            },
        });
        Arc::new(spot.unwrap())
    }

    /// Every hand of every branch a first pass leaves out is accounted for:
    /// hands that can be there have regrets, the others none.
    #[test]
    fn hands_map_to_hands_that_play_alike() {
        let spot = spot("Ks8s3d");
        let rivers = Rivers::new(&*spot, true);
        let (from, to) = (
            Dealt::default().push(7).push(20),
            Dealt::default().push(7).push(33),
        );
        for p in 0..2 {
            let map = river_map(&*spot, &rivers, &from, &to, p);
            let there = &rivers.get(&from)[p].of_hand;
            let wanted = &rivers.get(&to)[p].of_hand;
            let mut start = 0;
            for (h, &end) in map.ends.iter().enumerate() {
                let list = &map.from[start..end as usize];
                start = end as usize;
                assert_eq!(list.is_empty(), wanted[h] < 0.0, "hand {h}");
                assert!(list.iter().all(|&o| there[o as usize] >= 0.0));
                let mean = list.iter().map(|&o| there[o as usize]).sum::<f32>();
                if !list.is_empty() {
                    let off = (mean / list.len() as f32 - wanted[h]).abs();
                    assert!(off < 0.2, "hand {h} is {off} off");
                }
            }
        }
    }

    /// Forget all but the cards a first pass solves, hand those over, and the
    /// solve goes on close to where it was; without the hand-over it does not.
    #[test]
    fn what_one_card_learned_helps_its_group() {
        for board in ["Ks8s3d", "Ks8h3d2c"] {
            let spot = spot(board);
            let mut learned = Solver::new(spot.clone());
            for _ in 0..30 {
                learned.iterate();
            }
            let options = PlanOptions {
                clusters: Some(SIZE),
                ..Default::default()
            };
            let plan = GpuPlan::build_with(&spot, true, &options);
            assert_eq!(plan.turn_branches.is_empty(), board.len() == 8);
            assert!(!plan.river_branches.is_empty());
            let start = |hand: bool| {
                let mut s = Solver::new(spot.clone());
                for (n, node) in spot.tree.nodes.iter().enumerate() {
                    if node.kind != KIND_ACTION || plan.node_data_off[n] == u64::MAX {
                        continue;
                    }
                    let p = node.player as usize;
                    let len = node.num_children as usize * spot.hands[p].len();
                    let mut room = vec![0.0; len];
                    unsafe {
                        learned.regrets[p].read_f32(n as u32, node.data_offset, len, &mut room);
                        s.regrets[p].write_f32(n as u32, node.data_offset, len, &room);
                    }
                }
                if hand {
                    hand_over(
                        &s,
                        &plan.river_branches,
                        &plan.turn_branches,
                        plan.cluster_rivers.as_ref(),
                    );
                }
                s.iteration = WARM_CLOCK;
                for _ in 0..5 {
                    s.iterate();
                }
                s.exploitability()
            };
            let (with, without) = (start(true), start(false));
            println!("{board}: {with:.3} handed over, {without:.3} not");
            assert!(with < 0.6 * without, "{board}: {with} against {without}");
        }
    }
}
