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
    store::{decode_i16, encode_i16, Store},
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
    let mut theirs = theirs.iter().peekable();
    // the weight of all hands so far, weakest first
    let mut sum = 0.0f32;
    let mut shares = Vec::with_capacity(mine.len());
    for tied in mine.chunk_by(|a, b| a.0 == b.0) {
        let strength = tied[0].0;
        while let Some(weaker) = theirs.next_if(|t| t.0 < strength) {
            sum += weights[weaker.1 as usize];
        }
        let below = sum;
        while let Some(as_strong) = theirs.next_if(|t| t.0 == strength) {
            sum += weights[as_strong.1 as usize];
        }
        shares.resize(shares.len() + tied.len(), below + sum);
    }
    for stronger in theirs {
        sum += weights[stronger.1 as usize];
    }
    let share = if sum > 0.0 { 1.0 / sum } else { 0.0 };
    for both in &mut shares {
        *both = (0.5 * *both * share).clamp(0.0, 1.0);
    }
    shares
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

/// Columns of a `Table`: enough for every card that can still come, and whole
/// vector registers.
const COLUMNS: usize = 56;

/// What the hands of a player, or the steps of a distribution, have on several
/// cards: a row for each hand or step and a column for each card. One card is
/// taken from all the others in one walk down the rows, in vector code, and
/// each column still adds up from the top as it would by itself.
type Table = Vec<[f32; COLUMNS]>;

/// The table of these cards; the columns to spare are below 0.
fn side_by_side(cards: &[&[f32]]) -> Table {
    let mut table = vec![[-1.0; COLUMNS]; cards[0].len()];
    for (i, row) in table.iter_mut().enumerate() {
        for (x, card) in row.iter_mut().zip(cards) {
            *x = card[i];
        }
    }
    table
}

/// Earth mover's distance of one distribution from each of a table's, all of
/// them given as running sums.
fn moved(from: &[f32; BINS], table: &Table) -> [f32; COLUMNS] {
    let mut sums = [0.0f32; COLUMNS];
    for (x, row) in from.iter().zip(table) {
        for (sum, y) in sums.iter_mut().zip(row) {
            *sum += (x - y).abs();
        }
    }
    sums.map(|sum| sum / BINS as f32)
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
        let mut sums = vec![0.0f32; weights.len()];
        let mut squares = sums.clone();
        let mut seen = vec![0u32; weights.len()];
        let mut spread = [0.0f32; BINS];
        let mut boards = 0.0f32;
        for river in cards_left(spot.board_mask() | 1 << turn) {
            let view = &rivers.get(&Dealt::default().push(turn).push(river))[p];
            boards += 1.0;
            for (s, x) in spread.iter_mut().zip(view.spread) {
                *s += x;
            }
            let hands = sums.iter_mut().zip(&mut squares).zip(&mut seen);
            for (((sum, squares), seen), &e) in hands.zip(&view.of_hand) {
                let (e, there) = if e >= 0.0 { (e, 1) } else { (0.0, 0) };
                *sum += e;
                *squares += e * e;
                *seen += there;
            }
        }
        spread.iter_mut().for_each(|s| *s /= boards);
        let mut hands: Vec<(f32, f32, u16)> = (0..weights.len())
            .filter(|&h| seen[h] > 0)
            .map(|h| {
                let n = seen[h] as f32;
                let mean = sums[h] / n;
                let swing = (squares[h] / n - mean * mean).max(0.0).sqrt();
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

/// `count` x `count` distances, from those of a card to the ones after it.
fn distances(count: usize, far: impl Fn(usize) -> [f32; COLUMNS] + Sync + Send) -> Vec<f32> {
    let rows: Vec<[f32; COLUMNS]> = (0..count).into_par_iter().map(far).collect();
    let mut all = vec![0.0; count * count];
    for (a, row) in rows.iter().enumerate() {
        for b in a + 1..count {
            all[a * count + b] = row[b];
            all[b * count + a] = row[b];
        }
    }
    all
}

/// How differently each two of these rivers play: hand by hand, and range by
/// range.
fn river_distances<S: Ranges>(spot: &S, cards: &[&[River]]) -> Vec<f32> {
    let seat = |p: usize| {
        let hands: Vec<&[f32]> = cards.iter().map(|c| &c[p].of_hand[..]).collect();
        let spreads: Vec<&[f32]> = cards.iter().map(|c| &c[p].spread[..]).collect();
        (side_by_side(&hands), side_by_side(&spreads))
    };
    let seats: Vec<(Table, Table)> = (0..spot.players()).map(seat).collect();
    distances(cards.len(), |a| {
        let mut far = [0.0; COLUMNS];
        for (p, (hands, spreads)) in seats.iter().enumerate() {
            let (mut sum, mut total) = ([0.0f32; COLUMNS], [0.0f32; COLUMNS]);
            for (row, &w) in hands.iter().zip(spot.weights(p)) {
                let x = row[a];
                // (below 0: the hand is not there. No number: next to nothing
                // weighs the range it is against)
                if x >= 0.0 {
                    for ((sum, total), &y) in sum.iter_mut().zip(&mut total).zip(row) {
                        let there = y >= 0.0;
                        *sum += if there { w * (x - y).abs() } else { 0.0 };
                        *total += if there { w } else { 0.0 };
                    }
                }
            }
            let moved = moved(&cards[a][p].spread, spreads);
            for (b, far) in far.iter_mut().enumerate() {
                if total[b] > 0.0 {
                    *far += 0.5 * sum[b] / total[b];
                }
                *far += 0.5 * moved[b];
            }
        }
        far
    })
}

/// The same for turns, with the swing of the equity to come.
fn turn_distances<S: Ranges>(spot: &S, cards: &[Vec<Turn>]) -> Vec<f32> {
    struct Seat {
        means: Table,
        swings: Table,
        spread: Table,
        swing: Table,
    }
    let seat = |p: usize| {
        let mut means = vec![[-1.0; COLUMNS]; spot.weights(p).len()];
        let mut swings = means.clone();
        for (c, card) in cards.iter().enumerate() {
            for &(mean, swing, h) in &card[p].hands {
                means[h as usize][c] = mean;
                swings[h as usize][c] = swing;
            }
        }
        let spread: Vec<&[f32]> = cards.iter().map(|c| &c[p].spread[..]).collect();
        let swing: Vec<&[f32]> = cards.iter().map(|c| &c[p].swing[..]).collect();
        Seat {
            means,
            swings,
            spread: side_by_side(&spread),
            swing: side_by_side(&swing),
        }
    };
    let seats: Vec<Seat> = (0..spot.players()).map(seat).collect();
    distances(cards.len(), |a| {
        let mut far = [0.0; COLUMNS];
        for (p, seat) in seats.iter().enumerate() {
            let mut equity = [0.0f32; COLUMNS];
            let (mut swing, mut total) = (equity, equity);
            for &(mean, sd, h) in &cards[a][p].hands {
                let w = spot.weights(p)[h as usize];
                let there = seat.means[h as usize].iter().zip(&seat.swings[h as usize]);
                let sums = equity.iter_mut().zip(&mut swing).zip(&mut total);
                for (((equity, swing), total), (m, s)) in sums.zip(there) {
                    let w = if *m >= 0.0 { w } else { 0.0 };
                    *equity += w * (mean - m).abs();
                    *swing += w * 2.0 * (sd - s).abs();
                    *total += w;
                }
            }
            let spread = moved(&cards[a][p].spread, &seat.spread);
            let swings = moved(&cards[a][p].swing, &seat.swing);
            for (b, far) in far.iter_mut().enumerate() {
                if total[b] > 0.0 {
                    *far += (0.35 * equity[b] + 0.25 * swing[b]) / total[b];
                }
                *far += 0.25 * spread[b] + 0.15 * swings[b];
            }
        }
        far
    })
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
            let far = || {
                let view = |c: &(u8, u32)| rivers.get(&dealt.push(c.0));
                river_distances(spot, &cards.iter().map(view).collect::<Vec<_>>())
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
        let of_turn = groups(&turns, size.turns, || turn_distances(spot, &views));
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
/// the suits are kept in balance. `far` gives the distance of each card from
/// each. Returns card -> the card solved for it.
fn groups(cards: &[(u8, u32)], most: usize, far: impl FnOnce() -> Vec<f32>) -> [u8; 52] {
    let mut solved: [u8; 52] = std::array::from_fn(|c| c as u8);
    let m = cards.len();
    if most == 0 || m <= most {
        return solved;
    }
    let dist = far();
    let weight = |x: usize| cards[x].1 as f32;
    let cost = |middle: usize, group: &[usize]| -> f32 {
        let row = &dist[middle * m..(middle + 1) * m];
        group.iter().map(|&x| weight(x) * row[x]).sum()
    };
    let middle = |group: &[usize]| -> (usize, f32) {
        let costs = group.iter().map(|&x| (x, cost(x, group)));
        costs.min_by(|a, b| a.1.total_cmp(&b.1)).expect("a card")
    };

    // A group keeps its number; `left` has the numbers of those there still are.
    let mut all: Vec<Vec<usize>> = (0..m).map(|i| vec![i]).collect();
    let mut left: Vec<usize> = (0..m).collect();
    let mut costs = vec![0.0f32; m];
    let mut joined = Vec::with_capacity(m);
    // What is lost by joining two groups, and what they cost together. It stays
    // the same until one of the two is joined.
    let mut join = |all: &[Vec<usize>], costs: &[f32], i: usize, j: usize| -> (f32, f32) {
        joined.clear();
        joined.extend_from_slice(&all[i]);
        joined.extend_from_slice(&all[j]);
        let together = middle(&joined).1;
        // the last part keeps groups of equal cards even in size
        let size: f32 = joined.iter().map(|&x| weight(x)).sum();
        (together - costs[i] - costs[j] + 1e-4 * size, together)
    };
    let mut losses = vec![(0.0f32, 0.0f32); m * m];
    for i in 0..m {
        for j in i + 1..m {
            losses[i * m + j] = join(&all, &costs, i, j);
        }
    }
    while left.len() > most {
        let mut best = (left[0], left[1], f32::INFINITY, 0.0);
        for (at, &i) in left.iter().enumerate() {
            for &j in &left[at + 1..] {
                let (loss, together) = losses[i * m + j];
                if loss < best.2 {
                    best = (i, j, loss, together);
                }
            }
        }
        let (i, j, _, together) = best;
        let other = std::mem::take(&mut all[j]);
        left.retain(|&k| k != j);
        all[i].extend(other);
        costs[i] = together;
        for &k in left.iter().filter(|&&k| k != i) {
            let (a, b) = (i.min(k), i.max(k));
            losses[a * m + b] = join(&all, &costs, a, b);
        }
    }
    all.retain(|g| !g.is_empty());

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

/// Whose regrets each hand of one player starts from on another board. Most
/// hands take their own: only the others are listed.
#[derive(Default)]
struct HandMap {
    /// How many hands there are.
    hands: usize,
    /// Hands that hold a board card start from nothing.
    blocked: Vec<u16>,
    /// Hands that take those of another one, after a suit swap: (hand, other).
    twins: Vec<(u16, u16)>,
    /// Hands that take the mean of several. Each entry is where a list of them
    /// ends in `from`, and in `to` the hands that take it: hands that are as
    /// strong as each other share one.
    lists: Vec<(u32, u32)>,
    from: Vec<u16>,
    to: Vec<u16>,
}

impl HandMap {
    /// Every hand `there` starts from its own regrets, the others from nothing.
    fn own(hands: usize, there: impl Fn(usize) -> bool) -> HandMap {
        let blocked = (0..hands).filter(|&h| !there(h)).map(|h| h as u16);
        HandMap {
            hands,
            blocked: blocked.collect(),
            ..Default::default()
        }
    }

    /// Hands added from now on start from the mean of these.
    fn list(&mut self, from: impl Iterator<Item = u16>) {
        self.from.extend(from);
        let ends = (self.from.len() as u32, self.to.len() as u32);
        self.lists.push(ends);
    }

    fn add(&mut self, hand: u16) {
        self.to.push(hand);
        self.lists.last_mut().expect("a list").1 += 1;
    }

    /// The same map from the board that a suit swap makes of the other one;
    /// `swapped` is what it makes of each hand.
    fn swap(&mut self, swapped: &[u16]) {
        let mut own = vec![true; self.hands];
        for &h in self.blocked.iter().chain(&self.to) {
            own[h as usize] = false;
        }
        let twin = |h: usize| (h as u16, swapped[h]);
        let own = (0..self.hands).filter(|&h| own[h]).map(twin);
        self.twins = own.filter(|(h, twin)| h != twin).collect();
        self.from.iter_mut().for_each(|h| *h = swapped[*h as usize]);
    }

    /// Fill `out` (actions x hands) from `held`, the other board's.
    fn apply(&self, held: &[f32], out: &mut [f32]) {
        if self.hands == 0 {
            return;
        }
        out.copy_from_slice(held);
        let rows = held.chunks_exact(self.hands);
        for (held, out) in rows.zip(out.chunks_exact_mut(self.hands)) {
            for &h in &self.blocked {
                out[h as usize] = 0.0;
            }
            for &(h, twin) in &self.twins {
                out[h as usize] = held[twin as usize];
            }
            let (mut from, mut to) = (0, 0);
            for &(from_end, to_end) in &self.lists {
                let list = &self.from[from..from_end as usize];
                let mean = if list.len() == 1 {
                    held[list[0] as usize]
                } else {
                    list.iter().map(|&h| held[h as usize]).sum::<f32>() / list.len() as f32
                };
                for &h in &self.to[to..to_end as usize] {
                    out[h as usize] = mean;
                }
                (from, to) = (from_end as usize, to_end as usize);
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
    let (there, here) = (&rivers.get(from)[p], &rivers.get(to)[p]);
    let equity = &there.equity;
    let mut map = HandMap::own(here.of_hand.len(), |h| {
        !(here.of_hand[h] < 0.0) && !theirs.is_empty()
    });
    if theirs.is_empty() {
        return map;
    }
    let kind = |i: usize| theirs[i].0 >> KIND;
    let mut place = vec![usize::MAX; map.hands];
    for (i, &(_, h)) in theirs.iter().enumerate() {
        place[h as usize] = i;
    }
    // Hands come weakest first, so what one of them starts from is mostly
    // what the last one did: hands of one strength have one equity.
    let (mut last, mut around) = (None, 0..0);
    for (&(strength, h), &e) in mine.iter().zip(&here.equity) {
        let same_kind = strength >> KIND;
        let own = place[h as usize];
        if own != usize::MAX && kind(own) == same_kind && (equity[own] - e).abs() <= 0.03 {
            continue;
        }
        if last != Some(strength) {
            last = Some(strength);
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
            let now = at - below..at + above + 1;
            if now != around {
                map.list(theirs[now.clone()].iter().map(|t| t.1));
                around = now;
            }
        }
        map.add(h);
    }
    map
}

/// The same between two turns: the hand itself if its equity and its swing
/// are about the same there, else up to four hands that come closest.
fn turn_map(from: &Turn, to: &Turn) -> HandMap {
    let mut map = HandMap::own(to.place.len(), |h| {
        to.place[h] != usize::MAX && !from.hands.is_empty()
    });
    if from.hands.is_empty() {
        return map;
    }
    for &(mean, swing, h) in &to.hands {
        let own = from.place[h as usize];
        if own != usize::MAX {
            let (m, s, _) = from.hands[own];
            if (m - mean).abs() <= 0.03 && (s - swing).abs() <= 0.04 {
                continue;
            }
        }
        // The hands are in order of equity: look both ways from here until the
        // equity alone is further off than the fourth. Of two that are as
        // close, the first in that order counts.
        let mut near = [(f32::INFINITY, usize::MAX); 4];
        let mut look = |i: usize| {
            let (m, s, _) = from.hands[i];
            let off = (m - mean).abs();
            let far = (off + 1.5 * (s - swing).abs(), i);
            let at = near.partition_point(|n| *n < far);
            if at < near.len() {
                near[at..].rotate_right(1);
                near[at] = far;
            }
            off <= near[3].0
        };
        let start = from.hands.partition_point(|x| x.0 < mean);
        for i in start..from.hands.len() {
            if !look(i) {
                break;
            }
        }
        for i in (0..start).rev() {
            if !look(i) {
                break;
            }
        }
        let reach = (near[0].0 + 0.03).min(0.08).max(near[0].0);
        let close = near.iter().take_while(|n| n.0 <= reach && n.0.is_finite());
        map.list(close.map(|n| from.hands[n.1].2));
        map.add(h);
    }
    map
}

/// Room for one decision, reused from node to node, and the pairs of nodes
/// still to visit.
#[derive(Default)]
struct Room {
    held: Vec<f32>,
    out: Vec<f32>,
    todo: Vec<(u32, u32)>,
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
    // (`next` hands down whole streets of its own on top of what is left here)
    let bottom = room.todo.len();
    room.todo.push((from, to));
    while room.todo.len() > bottom {
        let (from, to) = room.todo.pop().expect("a pair of nodes");
        let (a, b) = (solve.node(from), solve.node(to));
        debug_assert_eq!(a.kind, b.kind);
        match a.kind {
            KIND_ACTION => {
                if a.offset != crate::tree::NO_DATA && b.offset != crate::tree::NO_DATA {
                    let map = &maps[a.player];
                    let n = a.children.len() * map.hands;
                    // SAFETY: a branch is written by the one task that has it as
                    // its `to`, and the branches read here are written by none
                    // (read through shared `read_slice` so concurrent medoid reads
                    // never create overlapping `&mut` references).
                    unsafe {
                        match solve.regrets(a.player) {
                            Store::F32(r) => {
                                map.apply(r.read_slice(a.offset, n), r.slice(b.offset, n));
                            }
                            Store::I16 { q, scale } => {
                                room.held.resize(n, 0.0);
                                room.out.resize(n, 0.0);
                                let from_scale = scale.read_at(from as usize);
                                decode_i16(q.read_slice(a.offset, n), from_scale, &mut room.held);
                                map.apply(&room.held, &mut room.out);
                                let to_scale = encode_i16(&room.out, q.slice(b.offset, n));
                                scale.write_at(to as usize, to_scale);
                            }
                            Store::U16 { .. } => unreachable!("regrets have a sign"),
                        }
                    }
                }
                // (the first child is next: they lie in this order in memory)
                let children = a.children.iter().zip(b.children).rev();
                room.todo.extend(children.map(|(&a, &b)| (a, b)));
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
    // (in one list, all branches have the same number of cards dealt)
    type Pair = u32;
    let pair = |b: &Branch| -> Pair {
        let ([a, b], [c, d]) = (b.from_dealt.cards, b.to_dealt.cards);
        u32::from_le_bytes([a, b, c, d])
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
            let there = After::new(spot, boards, from);
            let river = |card: u8| {
                let dealt = b.to_dealt.push(card);
                let like = there.most_like(boards, &dealt);
                let from_dealt = b.from_dealt.push(like);
                let mut maps: Vec<HandMap> = seats()
                    .map(|p| river_map(spot, boards, &from_dealt, &dealt, p))
                    .collect();
                // what a suit twin learned is in the branch that was walked
                let (walked, swap) = solve.walked(&b.from_dealt, like);
                if let Some(k) = swap {
                    for (p, map) in maps.iter_mut().enumerate() {
                        map.swap(solve.swapped(k, p));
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

/// The rivers after one turn card.
struct After {
    turn: u8,
    rivers: Vec<u8>,
    /// By player: how the ranges stand on each of them.
    spreads: Vec<Table>,
}

impl After {
    fn new<S: Ranges>(spot: &S, boards: &Rivers, turn: u8) -> After {
        let rivers = cards_left(spot.board_mask() | 1 << turn);
        let view = |&c: &u8| boards.get(&Dealt::default().push(turn).push(c));
        let views: Vec<&[River]> = rivers.iter().map(view).collect();
        let spreads = |p: usize| {
            let spreads: Vec<&[f32]> = views.iter().map(|v| &v[p].spread[..]).collect();
            side_by_side(&spreads)
        };
        After {
            turn,
            spreads: (0..spot.players()).map(spreads).collect(),
            rivers,
        }
    }

    /// The river on which the ranges stand most like they do on `dealt`; the
    /// same card wins when it is about as good.
    fn most_like(&self, boards: &Rivers, dealt: &Dealt) -> u8 {
        let [to_turn, river] = dealt.cards;
        let same = if river == self.turn { to_turn } else { river };
        let mut far = [0.0f32; COLUMNS];
        for (wanted, there) in boards.get(dealt).iter().zip(&self.spreads) {
            for (far, moved) in far.iter_mut().zip(moved(&wanted.spread, there)) {
                *far += moved;
            }
        }
        let scored = self.rivers.iter().zip(far).map(|(&card, sum)| {
            let bonus = if card == same { 0.015 } else { 0.0 };
            (card, sum / self.spreads.len() as f32 - bonus)
        });
        let best = scored.min_by(|a, b| a.1.total_cmp(&b.1));
        best.expect("a river to come").0
    }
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
        multiway::{MwSolver, MwSpot, MwSpotConfig, MwTreeConfig},
        store::Storage,
        tree::{parse_sizes, StreetSizing, TreeConfig, NO_DATA},
        warm::WARM_CLOCK,
    };

    const SIZE: Clusters = Clusters {
        turns: 12,
        rivers: 12,
    };

    /// Cards on a line: the distance is that between their places.
    fn on_a_line(places: &[f32], counts: &[u32], most: usize) -> Vec<u8> {
        let cards: Vec<(u8, u32)> = (0..).zip(counts.iter().copied()).collect();
        let from = |&a: &f32| places.iter().map(move |b| (a - b).abs());
        let solved = groups(&cards, most, || places.iter().flat_map(from).collect());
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
        spot_of_two(board, usual)
    }

    /// Makes the second player's range out of a usual one.
    type Second = fn(&str) -> String;

    fn usual(range: &str) -> String {
        range.into()
    }

    fn spot_of_two(board: &str, second: Second) -> Arc<Spot> {
        let street = || StreetSizing {
            bet: parse_sizes("60").unwrap(),
            raise: vec![],
            donk: vec![],
        };
        let streets = || [street(), street(), street()];
        let spot = Spot::new(SpotConfig {
            board: board.into(),
            range_oop: "AA,KK,TT,99,AKs,AQs,JTs,87s,76s".into(),
            range_ip: second("AA,QQ,TT,77,AQs,KQs,QJs,98s,65s"),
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
            // equity in place of regrets: 1 to 2, and no number for a hand that
            // is not there and has nothing to give
            let there = rivers.get(&from)[p].of_hand.iter();
            let held: Vec<f32> = there
                .map(|&e| if e < 0.0 { f32::NAN } else { 1.0 + e })
                .collect();
            let mut got = vec![0.0; held.len()];
            map.apply(&held, &mut got);
            for (h, (got, &e)) in got.iter().zip(&rivers.get(&to)[p].of_hand).enumerate() {
                let wanted = if e < 0.0 { 0.0 } else { 1.0 + e };
                assert!((got - wanted).abs() < 0.2, "hand {h}: {got} for {wanted}");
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

    /// The regrets of every decision of a solve: the store, the node, where in the
    /// store they begin and how many there are.
    fn decisions<L: Learner>(solve: &L, mut visit: impl FnMut(&Store, u32, u64, usize)) {
        let mut todo = vec![0u32];
        while let Some(n) = todo.pop() {
            let node = solve.node(n);
            if node.kind == KIND_ACTION && node.offset != NO_DATA {
                let entries = node.children.len() * solve.spot().weights(node.player).len();
                visit(solve.regrets(node.player), n, node.offset, entries);
            }
            todo.extend(node.children.iter().filter(|&&child| child != SENTINEL));
        }
    }

    /// The card that is put into groups for this one: itself with three players,
    /// the suit twin that stands for it with two.
    fn in_groups<L: Learner>(solve: &L, dealt: &Dealt, card: u8) -> u8 {
        match solve.spot().players() {
            2 => solve.walked(dealt, card).0,
            _ => card,
        }
    }

    /// The groups a first pass solves the cards in.
    fn card_groups<L: Learner>(solve: &L, size: Clusters) -> CardGroups {
        let board = solve.spot().board_mask();
        CardGroups::new(solve.spot(), board.count_ones() == 3, size, |dealt| {
            let mut count = [0u32; 52];
            for card in cards_left(board) {
                if !dealt.contains(card) {
                    count[in_groups(solve, dealt, card) as usize] += 1;
                }
            }
            (0..52u8).zip(count).filter(|c| c.1 > 0).collect()
        })
    }

    /// The branches such a pass leaves out: whole turns, and rivers behind the
    /// turns that are solved.
    fn left_out<L: Learner>(solve: &L, groups: &CardGroups) -> (Vec<Branch>, Vec<Branch>) {
        let flop = solve.spot().board_mask().count_ones() == 3;
        let (mut turns, mut rivers) = (Vec::new(), Vec::new());
        let mut todo = vec![(0u32, Dealt::default())];
        while let Some((n, dealt)) = todo.pop() {
            let node = solve.node(n);
            if node.kind != KIND_CHANCE {
                todo.extend(node.children.iter().map(|&child| (child, dealt)));
                continue;
            }
            for (card, &to) in (0u8..).zip(node.children) {
                if to == SENTINEL || dealt.contains(card) {
                    continue;
                }
                let like = groups.after(&dealt)[in_groups(solve, &dealt, card) as usize];
                if like == card {
                    todo.push((to, dealt.push(card)));
                } else if solve.walked(&dealt, card).0 == card {
                    let whole_turn = flop && dealt.len == 0;
                    (if whole_turn { &mut turns } else { &mut rivers }).push(Branch {
                        from: node.children[like as usize],
                        to,
                        from_dealt: dealt.push(like),
                        to_dealt: dealt.push(card),
                    });
                }
            }
        }
        (turns, rivers)
    }

    /// Fill a solve with made-up regrets, always the same ones, let the solved
    /// cards hand over theirs, and make one number of all there are then.
    fn handed_over<L: Learner>(solve: &L, size: Clusters) -> u64 {
        let mut seed = 1u64;
        decisions(solve, |store, n, offset, entries| {
            let numbers = std::iter::repeat_with(|| {
                seed = (seed.wrapping_mul(6364136223846793005)).wrapping_add(1442695040888963407);
                ((seed >> 40) as f32 - 1e7) / 1e4
            });
            let numbers: Vec<f32> = numbers.take(entries).collect();
            unsafe { store.write_f32(n, offset, entries, &numbers) };
        });
        let groups = card_groups(solve, size);
        let (turns, rivers) = left_out(solve, &groups);
        hand_over(solve, &rivers, &turns, Some(&groups.into_rivers()));
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        decisions(solve, |store, n, offset, entries| {
            let mut numbers = vec![0.0; entries];
            unsafe { store.read_f32(n, offset, entries, &mut numbers) };
            for x in numbers {
                assert!(x.is_finite(), "non-finite regret after hand_over: {x}");
                hash = (hash ^ u64::from(x.to_bits())).wrapping_mul(0x0000_0100_0000_01b3);
            }
        });
        hash
    }

    fn spot_of_three(board: &str, second: Second) -> Arc<MwSpot> {
        let spot = MwSpot::new(MwSpotConfig {
            board: board.into(),
            ranges: [
                "AA,KK,TT,AKs,JTs,87s".into(),
                second("QQ,TT,77,AQs,QJs,98s"),
                "AA,99,KQs,AJs,65s".into(),
            ],
            tree: MwTreeConfig::uniform(30.0, 20.0, &parse_sizes("60").unwrap(), &[]),
            seats: None,
        });
        Arc::new(spot.unwrap())
    }

    /// The same hands with weights that add up to next to nothing: 1 divided by
    /// that is no number any more, nor is the equity of a hand that beats none.
    fn light(range: &str) -> String {
        let hands = range.split(',').map(|hand| format!("{hand}:{:.42}", 1e-42));
        hands.collect::<Vec<_>>().join(",")
    }

    /// Grouping and hand-over stay finite and bit-identical across 1, 4 and 8
    /// threads, for two and three players, in F32 and Q16, and with tiny weights.
    #[test]
    fn hand_over_is_deterministic_across_threads_and_tiny_weights() {
        use Storage::{Compressed as Q16, F32};
        let cases: [(&str, Second, Storage); 5] = [
            ("Js8s3s", usual, F32),
            ("8s8h3d", usual, Q16),
            ("8s8h3d", light, F32),
            ("Ks8s3d2c", usual, F32),
            ("Ks8s3d2c", usual, Q16),
        ];
        for (board, second, storage) in cases {
            let two = Solver::with_storage(spot_of_two(board, second), storage);
            let three = MwSolver::new(spot_of_three(board, second), storage);
            let run = |threads: usize| {
                let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
                pool.build()
                    .unwrap()
                    .install(|| [handed_over(&two, SIZE), handed_over(&three, SIZE)])
            };
            let single = run(1);
            for threads in [4, 8] {
                assert_eq!(
                    run(threads),
                    single,
                    "{board}, {storage:?}, {threads} threads"
                );
            }
        }
    }
}
