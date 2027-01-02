//! A player model's answer to a raise, moved by what the raise costs.
//!
//! "Folds 50% to a 3-bet" is one number, and people fold far more to a big
//! 3-bet than to a small one. A model that answers every size alike sells its
//! folds for the smallest raise on the menu, and HERO then plays nothing else.
//!
//! What counts is the price of the call (`of_call`). The log odds of a fold
//! gain a fixed pace per unit of price, counted over 8.1 million hands at
//! 25/50NL (docs/raise_sizes.md). A model's own number is for an ordinary
//! raise, whose price the profile keeps (`Prices`).
//!
//! The seats count too (`PreflopSolver::seats`): a raise from the small blind
//! is made with many hands and folded to less, and a button that opened wide
//! folds more of it to a 3-bet than who opened from an early seat.
//!
//! The hands follow the order the models are made with: the last hands to go
//! on are the first to fold to a higher price, and the first that fold are the
//! first to call a lower one. Hands that raise go on raising, and a hand the
//! user painted in the editor does what was painted at every price.

use std::{
    collections::{BTreeMap, HashMap},
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, OnceLock, RwLock},
};

use serde::{Deserialize, Serialize};

use super::{
    class_combos, class_prob, dataset::DatasetModel, hands_that_4bet, reference, BucketPolicy,
    BuildState, EquityTable, PAction, PreflopConfig, PreflopSolver, SeatProfile, BUCKET_UNOPENED,
    BUCKET_VS_LIMPS, BUCKET_VS_RAISE, NUM_CLASSES,
};

/// How the share of folds moves with the price of the call in one situation.
pub(super) struct Law {
    /// The situation, as the policies of a model are called elsewhere.
    pub key: &'static str,
    /// The price of an ordinary raise, which the number of a model is about.
    pub usual: f64,
    /// Log odds of a fold per unit of price.
    pub pace: f64,
}

pub(super) const LAWS: [Law; 5] = [
    // one raise, no money in by choice
    Law {
        key: "raise",
        usual: 0.38,
        pace: 7.5,
    },
    // the same with callers in between
    Law {
        key: "squeeze",
        usual: 0.355,
        pace: 8.0,
    },
    // a raise after limping
    Law {
        key: "limp_defense",
        usual: 0.34,
        pace: 17.0,
    },
    // a raise after raising or calling one; the pace is that of a player who
    // raised and is 3-bet, for the others see below
    Law {
        key: "reraise",
        usual: 0.32,
        pace: 15.0,
    },
    // a 4-bet or more, for a player with a number of his own for it ("fold to
    // 4-bet"); an ordinary one is 2.5 times the 3-bet, the pace as in `REBET`
    Law {
        key: "vs_4bet",
        usual: 0.29,
        pace: 19.0,
    },
];

/// Facing a re-raise, a model's "fold to 3-bet" is that of the player who raised
/// and is 3-bet. How he came in otherwise adds to the log odds of a fold and has a
/// pace of its own: a 3-bettor who is 4-bet, who called the raise before, to a
/// 3-bet and to a 4-bet or more, and who limped.
const REBET: (f64, f64) = (-0.4, 19.0);
const CALLED: [(f64, f64); 2] = [(-0.2, 22.0), (0.3, 22.0)];
const LIMPED: (f64, f64) = (0.0, 19.0);
/// Facing a 4-bet or more, a player raises this many times as often as facing
/// a 3-bet, whatever hands of the re-raise range he still has.
const DEEP_RAISES: f64 = 1.7;

/// What the seat of the raiser adds to the log odds of a fold, with nobody else
/// in: from the small blind, and from three or more seats before the button.
/// Between those it makes no difference.
const FROM_BLIND: f64 = -0.7;
const FROM_EARLY: f64 = 0.3;
/// The same for a raise over limpers, however many and whoever made it.
const OVER_LIMPS: f64 = 0.3;

/// What the seat a player raised from adds when he is 3-bet, by seats before
/// the button (`DatasetModel::role_of`; the blinds are negative).
fn opened_from(role: i32) -> f64 {
    match role {
        0 => 0.4,
        1 => 0.25,
        2 => 0.0,
        -1 => -0.15,
        -2 => -0.7,
        _ => -0.3,
    }
}
/// And what each limper he raised over does: such raises are made with better
/// hands.
const OVER_EACH: f64 = -0.3;

/// What a call costs on average over the seats that face a raise to `size` big
/// blinds with no money in or a blind. Where only the blinds can face one it
/// costs them less.
fn over_the_seats(size: f64, players: usize) -> f64 {
    0.5 - if players > 3 { 0.375 } else { 0.5 } / size
}

/// The usual size of a raise between two bounds of a profile's own numbers by
/// size, in big blinds. The first has none below it, the last none above.
fn usual_size(above: f64, up_to: f64) -> f64 {
    if above <= 0.0 {
        // most opens are to 2 to 3 big blinds, however far the numbers go
        up_to.min(3.0)
    } else if up_to > 3.0 * above {
        1.2 * above
    } else {
        (above + up_to) / 2.0
    }
}

/// What a call costs in the raises a profile's answers are about, by situation
/// (`Law::key`). An answer without a price here is the same for every size.
#[derive(Default, Serialize, Deserialize)]
#[serde(from = "BTreeMap<String, f64>", into = "BTreeMap<String, f64>")]
pub struct Prices {
    usual: BTreeMap<String, f64>,
    /// Answers moved so far: a solve asks for each of them every round. None =
    /// one that does not move.
    moved: RwLock<HashMap<Case, Option<Arc<AtPrice>>>>,
}

/// What a moved answer depends on: the situation, the size band of the
/// profile, how the seat came in (`past`) and by which locks (`locks_above`),
/// the price, what the seats add (`by_seats`) and whether the raise is a 4-bet
/// or more.
type Case = (&'static str, Option<usize>, [u64; 2], u32, u32, bool);

impl Prices {
    pub fn is_empty(&self) -> bool {
        self.usual.is_empty()
    }

    pub fn get(&self, key: &str) -> Option<f64> {
        self.usual.get(key).copied()
    }

    /// No answer of the profile moves with the price any more.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// As if no answer had been moved yet.
    #[cfg(test)]
    fn forget(&self) {
        self.moved.write().unwrap().clear();
    }

    /// Start from the answers worked out for `other`, the same profile in a
    /// larger tree.
    #[cfg(feature = "preflop-research")]
    pub(super) fn go_on_from(&self, other: &Self) {
        *self.moved.write().unwrap() = other.moved.read().unwrap().clone();
    }

    /// What an ordinary raise costs a player in the situation `key`, or in the
    /// size band `raise_…` of a profile with numbers by size. `players`: how
    /// many the table has.
    pub(super) fn ordinary(key: &str, players: usize) -> Option<f64> {
        let law = LAWS.iter().find(|l| l.key == key)?;
        Some(match key {
            // two or three players: everyone who faces a raise has a blind in
            "raise" if players <= 3 => over_the_seats(2.5, players),
            "squeeze" if players <= 3 => 0.27,
            _ => law.usual,
        })
    }

    /// The names of a profile's size bands and what a call costs on average in
    /// each, for bands with these upper bounds.
    pub(super) fn of_bands(bounds: &[f64], players: usize) -> Vec<(String, f64)> {
        let mut above = 0.0;
        bounds
            .iter()
            .map(|&up_to| {
                let price = over_the_seats(usual_size(above, up_to), players);
                above = up_to;
                (band_key(up_to), price.clamp(0.05, 0.49))
            })
            .collect()
    }

    /// Whether an answer called `key` can move with the price at all.
    pub(super) fn known(key: &str) -> bool {
        LAWS.iter().any(|l| l.key == key)
    }

    pub(super) fn valid(&self) -> bool {
        self.usual.iter().all(|(key, price)| {
            (Self::known(key) || key.starts_with("raise_"))
                && price.is_finite()
                && *price > 0.0
                && *price < 0.5
        })
    }
}

impl From<BTreeMap<String, f64>> for Prices {
    fn from(usual: BTreeMap<String, f64>) -> Self {
        Prices {
            usual,
            ..Default::default()
        }
    }
}

impl From<Prices> for BTreeMap<String, f64> {
    fn from(prices: Prices) -> Self {
        prices.usual
    }
}

/// (A copy is about to be changed: it starts without moved answers.)
impl Clone for Prices {
    fn clone(&self) -> Self {
        self.usual.clone().into()
    }
}

impl std::fmt::Debug for Prices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.usual.fmt(f)
    }
}

/// What the actor's call costs: its share of the pot with the call in it, as
/// if the raiser, the actor and the blinds were alone. Players look at the size
/// of a raise, not at the better price that callers and limpers leave them:
/// only counted this way do pots with and without them fall on one line. Antes
/// and a splash stay out too: the ordinary prices are those of games without
/// them, and counted in they made every model fold far too little.
/// Nobody plays for more than he can lose.
pub(super) fn of_call(cfg: &PreflopConfig, st: &BuildState, actor: usize) -> f64 {
    if st.raises == 0 {
        return 0.0;
    }
    let put = |i: usize| st.invested[i] - cfg.ante_of(i);
    let to = st.to_call.min(cfg.stack_of(actor));
    let call = (to - put(actor)).max(0.0);
    let raiser = st.aggressor as usize;
    let theirs: f64 = (0..cfg.posts.len())
        .map(|i| {
            if i == actor || i == raiser {
                put(i)
            } else {
                cfg.posts[i]
            }
        })
        .map(|chips| chips.min(to))
        .sum();
    let pot = theirs + call;
    if pot > 0.0 {
        call / pot
    } else {
        0.0
    }
}

/// The name of the size band up to `up_to` big blinds.
pub(super) fn band_key(up_to: f64) -> String {
    format!("raise_{up_to}")
}

/// The share that folds when the log odds of `usual` move by `by`. A model
/// that never folds, or always does, stays so.
fn moved(usual: f64, by: f64) -> f64 {
    if usual <= 0.0 || usual >= 1.0 {
        return usual.clamp(0.0, 1.0);
    }
    let z = (usual / (1.0 - usual)).ln() + by;
    1.0 / (1.0 + (-z).exp())
}

/// Where each hand class stands (0 = best) by equity against a random hand, by
/// how readily the reference solve goes on with it against a raise, and by equity
/// against the hands that 4-bet: the orders `generate_profile` fills a model's
/// ranges by.
#[derive(Default)]
pub(super) struct Ranks(OnceLock<[Vec<f64>; 3]>);

impl Ranks {
    pub(super) fn get(&self, eq: &EquityTable) -> &[Vec<f64>; 3] {
        self.0.get_or_init(|| {
            let strength: Vec<f64> = (0..NUM_CLASSES)
                .map(|h| {
                    (0..NUM_CLASSES)
                        .map(|j| class_prob(j) as f64 * eq.eq(h, j) as f64)
                        .sum()
                })
                .collect();
            let rank = |score: &dyn Fn(usize) -> f64| {
                let mut order: Vec<usize> = (0..NUM_CLASSES).collect();
                order.sort_by(|&x, &y| score(y).total_cmp(&score(x)));
                let mut at = vec![0.0; NUM_CLASSES];
                for (i, &h) in order.iter().enumerate() {
                    at[h] = i as f64;
                }
                at
            };
            let raisers = hands_that_4bet();
            [
                rank(&|h| strength[h]),
                rank(&|h| {
                    (reference::CALL_SCORE[h] + reference::THREEBET_SCORE[h]) as f64
                        + 1e-6 * strength[h]
                }),
                rank(&|h| {
                    let against = |&(j, w): &(usize, f64)| w * eq.eq(h, j) as f64;
                    raisers.iter().map(against).sum()
                }),
            ]
        })
    }

    /// The hand classes in the order a model goes on with them in a situation,
    /// first the one it folds last. `by_cards`: how far the player goes by his
    /// cards alone (`HudStats::flatten`); facing a re-raise everybody does, and
    /// a 4-bet is faced with what does best against the hands that make one.
    fn order(&self, eq: &EquityTable, key: &str, by_cards: f64) -> Vec<usize> {
        let [strength, defense, vs_4bet] = self.get(eq);
        let by_cards = if key == "reraise" { 1.0 } else { by_cards };
        let at = |h: usize| match key {
            "vs_4bet" => vs_4bet[h],
            _ => by_cards * strength[h] + (1.0 - by_cards) * defense[h],
        };
        let mut order: Vec<usize> = (0..NUM_CLASSES).collect();
        order.sort_by(|&x, &y| {
            at(x)
                .total_cmp(&at(y))
                .then(strength[x].total_cmp(&strength[y]))
        });
        order
    }
}

/// How often a policy goes on with a hand.
fn goes_on(p: &BucketPolicy, h: usize) -> f64 {
    ((p.call[h] + p.raise[h] + p.jam[h]) as f64).min(1.0)
}

/// The share of `range` a hand's shares come to, or None for a range of less
/// than one combo, which is none to take shares of.
fn share(range: &[f64], of: impl Fn(usize) -> f64) -> Option<f64> {
    let total: f64 = range.iter().sum();
    (total >= 1.0).then(|| {
        let part: f64 = (0..NUM_CLASSES).map(|h| range[h] * of(h)).sum();
        (part / total).clamp(0.0, 1.0)
    })
}

/// `p` with `fold` of `range` folding. `order` runs from the strongest hand to
/// the weakest of those that may change.
fn with_fold(p: &BucketPolicy, range: &[f64], fold: f64, order: &[usize]) -> BucketPolicy {
    let mut out = p.clone();
    let Some(stays) = share(range, |h| goes_on(p, h)) else {
        return out;
    };
    // combos that change sides
    let mut left = (fold - (1.0 - stays)) * range.iter().sum::<f64>();
    if left < 0.0 {
        for &h in order.iter().filter(|&&h| range[h] > 0.0) {
            let add = (-left / range[h]).min(1.0 - goes_on(&out, h));
            out.call[h] += add as f32;
            left += add * range[h];
            if left >= -1e-9 {
                break;
            }
        }
        return out;
    }
    // the calls give way first, then the raises
    for raises in [false, true] {
        for &h in order.iter().rev().filter(|&&h| range[h] > 0.0) {
            if left <= 1e-9 {
                return out;
            }
            let has = if raises {
                (out.raise[h] + out.jam[h]) as f64
            } else {
                out.call[h] as f64
            };
            if has <= 0.0 {
                continue;
            }
            let cut = (left / range[h]).min(has);
            left -= cut * range[h];
            let keeps = (1.0 - cut / has) as f32;
            if raises {
                out.raise[h] *= keeps;
                out.jam[h] *= keeps;
            } else {
                out.call[h] *= keeps;
            }
        }
    }
    out
}

/// No more than `most` of `range` raises: the strongest hands that do go on
/// doing it, the others call. Hands that are not in `order` stay as they are.
fn cap_raises(p: &mut BucketPolicy, range: &[f64], most: f64, order: &[usize]) {
    let raising = |h: usize| range[h] * (p.raise[h] + p.jam[h]) as f64;
    let kept: f64 = (0..NUM_CLASSES)
        .filter(|h| !order.contains(h))
        .map(raising)
        .sum();
    let mut left = (most * range.iter().sum::<f64>() - kept).max(0.0);
    for &h in order.iter().filter(|&&h| range[h] > 0.0) {
        let has = (p.raise[h] + p.jam[h]) as f64;
        if has <= 0.0 {
            continue;
        }
        let keep = (left / range[h]).min(has);
        left -= keep * range[h];
        let keeps = (keep / has) as f32;
        p.call[h] += (has - keep) as f32;
        p.raise[h] *= keeps;
        p.jam[h] *= keeps;
    }
}

/// A model's answer to one raise.
pub(super) struct AtPrice {
    pub policy: BucketPolicy,
    /// What the call costs here and in the raises the model's number is about.
    pub price: f64,
    pub about: f64,
    /// The share of the seat's hands that folds to those, and here.
    pub usual: f64,
    pub fold: f64,
    /// What the seats have to do with it, if anything.
    pub seats: Option<&'static str>,
}

/// One earlier decision of a seat in `PNode::line`: the situation and whether
/// it raised. A line holds the last eight, four bits each, the latest lowest.
pub(super) fn step(bucket: u8, raised: bool) -> u32 {
    1 + bucket as u32 * 2 + raised as u32
}

pub(super) fn steps(line: u32) -> impl Iterator<Item = (u8, bool)> {
    (0..8)
        .rev()
        .map(move |i| (line >> (4 * i)) & 15)
        .filter(|&s| s > 0)
        .map(|s| (((s - 1) / 2) as u8, (s - 1) % 2 == 1))
}

impl PreflopSolver {
    /// How the seat to act at `node` came to where it is once it takes `action`,
    /// as one number: what it did at each of its decisions so far, and all that
    /// its model looked at there (`profile_sigma`). Nodes with the same number
    /// leave it the same hands (`range_at`) and share their answers, so nothing
    /// that moves an answer may be missing here.
    pub(super) fn past(&self, node: usize, action: usize) -> u64 {
        let nd = &self.nodes[node];
        let seat = nd.actor as usize;
        let put = |i: usize| nd.invested[i] - self.cfg.ante_of(i);
        // limpers, callers and raisers count by what they put in, whoever they are
        let mut chips: Vec<u64> = (0..self.n)
            .filter(|&i| i != seat && put(i) > self.cfg.posts[i] + 1e-9)
            .map(|i| put(i).to_bits())
            .collect();
        chips.sort_unstable();
        let raises = |a: &PAction| matches!(a.kind.as_str(), "raise" | "jam");
        let offers = |kind: &str| nd.actions.iter().any(|a| a.kind == kind);
        let mut hash = DefaultHasher::new();
        (nd.past, raises(&nd.actions[action])).hash(&mut hash);
        // (without a raise on offer the hands that would raise call, and without
        // an all-in those that would go all-in raise)
        (nd.bucket, nd.raises, offers("raise"), offers("jam")).hash(&mut hash);
        (nd.aggressor, chips).hash(&mut hash);
        (nd.limpers, nd.callers).hash(&mut hash);
        let amounts = [put(seat), self.faced_to(node), self.plays_for(node), nd.pot];
        amounts.map(f64::to_bits).hash(&mut hash);
        hash.finish()
    }

    /// The locks the seat to act at `node` went by on its way there, as one
    /// number: at which of its decisions, what they say, and what it did. 0 =
    /// none.
    fn locks_above(&self, node: usize) -> u64 {
        let seat = self.nodes[node].actor;
        let own = |&l: &u32| (l as usize) < node && self.nodes[l as usize].actor == seat;
        if !self.point_locks.keys().any(own) {
            return 0;
        }
        let (mut hash, mut any) = (DefaultHasher::new(), false);
        let (mut at, mut decision) = (0, 0);
        for a in self.path_to_node(node).expect("every node has a path") {
            if self.nodes[at].actor == seat {
                if let Some(lock) = self.point_locks.get(&(at as u32)) {
                    any = true;
                    (decision, a, lock.len()).hash(&mut hash);
                    lock.iter().for_each(|x| x.to_bits().hash(&mut hash));
                }
                decision += 1;
            }
            at = self.child(at, a);
        }
        if any {
            hash.finish()
        } else {
            0
        }
    }

    /// The combos of each hand class the seat to act at `node` still has when
    /// it plays by its model: those that did what it did at each of its
    /// decisions on the way, at the price it had there. A lock goes before the
    /// model, as in play (`forced_sigma`), and a decision left to the solver
    /// takes nothing away.
    fn range_at(&self, node: usize) -> Vec<f64> {
        let mut range: Vec<f64> = (0..NUM_CLASSES).map(|h| class_combos(h) as f64).collect();
        let mut at = 0;
        let path = self.path_to_node(node).expect("every node has a path");
        for a in path {
            let nd = &self.nodes[at];
            let own = nd.actor == self.nodes[node].actor;
            if let Some(sigma) = own.then(|| self.forced_sigma(at)).flatten() {
                // a model raises the same hands to every size, and those it puts
                // all-in have nothing left to decide; a lock goes size by size
                let locked = self.point_locks.contains_key(&(at as u32));
                let alike: Vec<usize> = (0..nd.actions.len())
                    .filter(|&b| b == a || !locked && nd.actions[b].kind == nd.actions[a].kind)
                    .collect();
                for (h, combos) in range.iter_mut().enumerate() {
                    let share: f32 = alike.iter().map(|b| sigma[b * NUM_CLASSES + h]).sum();
                    *combos *= share.clamp(0.0, 1.0) as f64;
                }
            }
            at = self.child(at, a);
        }
        range
    }

    /// The hands a seat makes the first raise with: what its "fold to 3-bet" is
    /// a share of.
    fn opens(&self, prof: &SeatProfile, seat: usize) -> Vec<f64> {
        let raised = |b: u8| -> Vec<f64> {
            let policy = prof.buckets.get(b as usize).and_then(|p| p.as_ref());
            let share = |h: usize| policy.map_or(1.0, |p| (p.raise[h] + p.jam[h]).clamp(0.0, 1.0));
            (0..NUM_CLASSES)
                .map(|h| class_combos(h) as f64 * share(h) as f64)
                .collect()
        };
        [BUCKET_UNOPENED, BUCKET_VS_LIMPS, BUCKET_VS_RAISE]
            .into_iter()
            // the last blind never opens first in
            .skip((self.cfg.unraised_winner() == Some(seat)) as usize)
            .map(raised)
            .find(|range| range.iter().sum::<f64>() >= 1.0)
            .unwrap_or_else(|| vec![0.0; NUM_CLASSES])
    }

    /// What the seats add to the log odds of a fold at `node`, and in words.
    /// The numbers of a heads-up player are about the only two seats there are.
    fn seats(&self, node: usize, key: &str) -> (f64, Option<&'static str>) {
        let nd = &self.nodes[node];
        let (actor, raiser) = (nd.actor as usize, nd.aggressor as usize);
        if self.n < 3 || raiser >= self.n {
            return (0.0, None);
        }
        let role = |seat| DatasetModel::role_of(&self.cfg, seat);
        let put = |i: usize| nd.invested[i] - self.cfg.ante_of(i);
        // who put chips in by choice, but not as many as a raise to `to`
        let limpers = |to: f64| {
            (0..self.n)
                .filter(|&i| i != actor && i != raiser)
                .filter(|&i| put(i) > self.cfg.posts[i] + 1e-9 && put(i) < to - 1e-9)
                .count()
        };
        match key {
            "raise" if limpers(put(raiser)) > 0 => {
                (OVER_LIMPS, Some("More hands fold to a raise over limpers."))
            }
            "raise" if role(raiser) == -1 => (
                FROM_BLIND,
                Some("Fewer hands fold to a raise from the small blind."),
            ),
            "raise" if role(raiser) >= 3 => (
                FROM_EARLY,
                Some("More hands fold to a raise from an early seat."),
            ),
            "reraise" if nd.raises == 2 && matches!(steps(nd.line).last(), Some((_, true))) => {
                let limped = limpers(put(actor)).min(3);
                let by = opened_from(role(actor)) + OVER_EACH * limped as f64;
                let why = if by == 0.0 {
                    return (0.0, None);
                } else if by > 0.0 {
                    "Who raised from a late seat folds more of it to a 3-bet."
                } else if limped > 0 {
                    "Who raised over limpers folds less of it to a 3-bet."
                } else if role(actor) < 0 {
                    "Who raised from a blind folds less of it to a 3-bet."
                } else {
                    "Who raised from an early seat folds less of it to a 3-bet."
                };
                (by, Some(why))
            }
            _ => (0.0, None),
        }
    }

    fn case(&self, node: usize, law: &Law, band: Option<usize>, by_seats: f64) -> Case {
        let nd = &self.nodes[node];
        (
            law.key,
            band,
            [nd.past, self.locks_above(node)],
            nd.price.to_bits(),
            (by_seats as f32).to_bits(),
            nd.raises > 2,
        )
    }

    /// The answer `pol` of the seat's model to the raise at `node`, moved from
    /// an ordinary raise to this one. None for an answer that does not move.
    /// `band`: which of the profile's size bands `pol` is, and its bound.
    pub(super) fn at_price(
        &self,
        node: usize,
        prof: &SeatProfile,
        key: &str,
        band: Option<(usize, f64)>,
        pol: &BucketPolicy,
    ) -> Option<Arc<AtPrice>> {
        let prices = &prof.response.as_ref()?.usual_prices;
        if prices.is_empty() {
            return None;
        }
        let law = LAWS.iter().find(|l| l.key == key)?;
        let seats = self.seats(node, key);
        let case = self.case(node, law, band.map(|b| b.0), seats.0);
        if let Some(known) = prices.moved.read().unwrap().get(&case) {
            return known.clone();
        }
        let about = match band {
            Some((_, up_to)) => prices.get(&band_key(up_to)),
            None => prices.get(key),
        };
        let moved = about
            .and_then(|about| self.move_answer(node, prof, law, about, seats, pol))
            .map(Arc::new);
        prices.moved.write().unwrap().insert(case, moved.clone());
        moved
    }

    fn move_answer(
        &self,
        node: usize,
        prof: &SeatProfile,
        law: &Law,
        about: f64,
        (by_seats, seats): (f64, Option<&'static str>),
        pol: &BucketPolicy,
    ) -> Option<AtPrice> {
        let nd = &self.nodes[node];
        let price = nd.price as f64;
        let range = self.range_at(node);
        let (mut extra, mut pace) = (0.0, law.pace);
        let mut most_raises = None;
        let usual = if law.key == "reraise" {
            // the share of the hands he raised with, whatever he has here: as
            // many 3-bettors fold to a 4-bet as openers to a 3-bet of the price
            let opens = self.opens(prof, nd.actor as usize);
            (extra, pace) = match steps(nd.line).last() {
                Some((BUCKET_UNOPENED | BUCKET_VS_LIMPS, false)) => LIMPED,
                Some((_, false)) => CALLED[(nd.raises > 2) as usize],
                _ if nd.raises > 2 => REBET,
                _ => (extra, pace),
            };
            if nd.raises > 2 {
                let raises = share(&opens, |h| (pol.raise[h] + pol.jam[h]) as f64)?;
                most_raises = Some((DEEP_RAISES * raises).min(1.0));
            }
            1.0 - share(&opens, |h| goes_on(pol, h))?
        } else {
            1.0 - share(&range, |h| goes_on(pol, h))?
        };
        // (nothing to take shares of: a line the model never plays)
        share(&range, |_| 1.0)?;
        let source = prof.response.as_ref().and_then(|r| r.source_stats.as_ref());
        let by_cards = source.map_or(0.5, |s| s.flatten);
        let mut order = self.ranks.order(&self.eq, law.key, by_cards);
        if let Some(painted) = prof
            .response
            .as_ref()
            .and_then(|r| r.painted_hands.get(law.key))
        {
            order.retain(|&h| !painted.contains(&(h as u8)));
        }
        let fold = moved(usual, pace * (price - about) + extra + by_seats);
        let mut policy = with_fold(pol, &range, fold, &order);
        if let Some(most) = most_raises {
            cap_raises(&mut policy, &range, most, &order);
        }
        // (the others cannot always make up for the painted hands)
        let fold = 1.0 - share(&range, |h| goes_on(&policy, h))?;
        Some(AtPrice {
            policy,
            price,
            about,
            usual,
            fold,
            seats,
        })
    }

    /// The answer the actor's model gives to the raise at `node` in the
    /// situation `key`, for saying how the price moved it.
    pub(super) fn answer_at_price(&self, node: usize, key: &str) -> Option<Arc<AtPrice>> {
        let nd = &self.nodes[node];
        let prof = self.seat_profiles[nd.actor as usize].as_ref()?;
        if let Some(bands) = prof.vs_raise_bands.as_ref() {
            let named = |(_, (up_to, _)): &(usize, &(f64, _))| band_key(*up_to) == key;
            if let Some((k, (up_to, pol))) = bands.iter().enumerate().find(named) {
                return self.at_price(node, prof, "raise", Some((k, *up_to)), pol);
            }
        }
        let pol = match key {
            "limp_defense" => prof
                .response
                .as_ref()
                .and_then(|r| r.limp_unopened.as_ref())
                .filter(|_| self.first_in(nd))
                .or(prof.limp_defense.as_ref()),
            "vs_4bet" => prof.response.as_ref()?.vs_4bet.as_ref(),
            _ => prof.buckets.get(nd.bucket as usize)?.as_ref(),
        }?;
        self.at_price(node, prof, key, None, pol)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{contextual, dataset, HudStats, PfHistoryStep, BUCKET_VS_3BET},
        *,
    };

    fn flat(call: f32, raise: f32) -> BucketPolicy {
        BucketPolicy {
            raise_multiples: vec![],
            raise_sizes: vec![],
            call: vec![call; NUM_CLASSES],
            raise: vec![raise; NUM_CLASSES],
            jam: vec![0.0; NUM_CLASSES],
            raise_size: "min".into(),
        }
    }

    fn folds(p: &BucketPolicy, range: &[f64]) -> f64 {
        1.0 - share(range, |h| goes_on(p, h)).unwrap()
    }

    #[test]
    fn the_number_moves_with_the_price() {
        assert!((moved(0.5, 0.0) - 0.5).abs() < 1e-12);
        assert!((moved(0.5, 1.0) - 0.7311).abs() < 1e-4);
        assert!((moved(0.5, -1.0) - 0.2689).abs() < 1e-4);
        // a player who never folds does not start to
        assert_eq!(moved(0.0, 2.0), 0.0);
        assert_eq!(moved(1.0, -2.0), 1.0);
    }

    #[test]
    fn the_weakest_calls_fold_first_and_raises_stay() {
        let range = vec![1.0; NUM_CLASSES];
        let order: Vec<usize> = (0..NUM_CLASSES).collect();
        let p = flat(0.5, 0.1);
        // 0.4 folds; ask for 0.6: a fifth of the range gives up its call
        let q = with_fold(&p, &range, 0.6, &order);
        assert!((folds(&q, &range) - 0.6).abs() < 1e-6);
        assert_eq!(q.raise, p.raise);
        assert_eq!(q.call[0], 0.5);
        assert_eq!(q.call[NUM_CLASSES - 1], 0.0);
        // more folds than there are calls: the raises give way from below
        let q = with_fold(&p, &range, 0.95, &order);
        assert!((folds(&q, &range) - 0.95).abs() < 1e-6);
        assert!(q.call.iter().all(|&c| c < 1e-6));
        assert!((q.raise[0] - 0.1).abs() < 1e-6 && q.raise[NUM_CLASSES - 1] < 1e-6);
        // a lower price: the strongest folds call
        let q = with_fold(&p, &range, 0.2, &order);
        assert!((folds(&q, &range) - 0.2).abs() < 1e-6);
        assert_eq!(q.raise, p.raise);
        assert!((q.call[0] - 0.9).abs() < 1e-6);
        assert_eq!(q.call[NUM_CLASSES - 1], 0.5);
        // painted hands (not in the order) stay, the others make up for them
        let q = with_fold(&p, &range, 0.6, &order[..NUM_CLASSES - 20]);
        assert!((folds(&q, &range) - 0.6).abs() < 1e-6);
        assert!(q.call[NUM_CLASSES - 20..].iter().all(|&c| c == 0.5));
        // hands the seat cannot have here are left alone
        let mut half = range.clone();
        half[..80].iter_mut().for_each(|w| *w = 0.0);
        let q = with_fold(&p, &half, 0.1, &order);
        assert!((folds(&q, &half) - 0.1).abs() < 1e-6);
        assert!(q.call[..80].iter().all(|&c| c == 0.5));
    }

    #[test]
    fn only_the_strongest_raises_stay_under_a_cap() {
        let range = vec![1.0; NUM_CLASSES];
        let order: Vec<usize> = (0..NUM_CLASSES).collect();
        let mut p = flat(0.2, 0.4);
        let before = folds(&p, &range);
        cap_raises(&mut p, &range, 0.1, &order);
        let raises = share(&range, |h| p.raise[h] as f64).unwrap();
        assert!((raises - 0.1).abs() < 1e-6);
        assert_eq!(p.raise[0], 0.4);
        assert_eq!(p.raise[NUM_CLASSES - 1], 0.0);
        assert!((folds(&p, &range) - before).abs() < 1e-6);
        // painted raises count, and stay
        let mut p = flat(0.2, 0.4);
        cap_raises(&mut p, &range, 0.1, &order[..NUM_CLASSES - 20]);
        let raises = share(&range, |h| p.raise[h] as f64).unwrap();
        assert!((raises - 0.1).abs() < 1e-6);
        assert_eq!(p.raise[NUM_CLASSES - 1], 0.4);
        // a cap above what raises changes nothing
        let mut p = flat(0.2, 0.4);
        cap_raises(&mut p, &range, 0.7, &order);
        assert!(p.raise.iter().all(|&r| (r - 0.4).abs() < 1e-6));
    }

    /// A game with a model on every seat, in turn: numbers of a tracker and some
    /// hands painted all-in, numbers of its own by size of the raise, and answers
    /// that were measured by raiser, size, pot and stacks.
    fn full_of_models(cfg: serde_json::Value) -> PreflopSolver {
        let mut cfg: PreflopConfig = serde_json::from_value(cfg).unwrap();
        cfg.realization = "raw".into();
        let mut s = PreflopSolver::new(cfg, Arc::new(EquityTable::build(64))).unwrap();
        s.iteration = 1; // models are made from a solved game: any will do
        let seats = (0..s.n)
            .map(|seat| {
                let mut stats: HudStats = serde_json::from_value(serde_json::json!({
                    "vpip": 55.0, "pfr": 30.0, "threebet": 9.0, "fold_to_3bet": 75.0,
                    "squeeze": 7.0, "fourbet": 14.0, "flatten": 0.3, "raise_size": "max",
                    "cont_vs_raise": 45.0, "cont_vs_raise_limped": 55.0, "open_limp": 25.0
                }))
                .unwrap();
                if seat % 3 == 1 {
                    stats.fold_to_4bet = Some(45.0);
                    stats.cont_vs_raise_bands = Some(vec![(3.5, 50.0), (999.0, 25.0)]);
                }
                let (mut p, _) = s.generate_profile(seat, &stats, "p").unwrap();
                if seat % 3 == 0 {
                    for b in p.buckets.iter_mut().flatten() {
                        for h in (0..NUM_CLASSES).step_by(5) {
                            b.jam[h] += std::mem::take(&mut b.raise[h]);
                        }
                    }
                }
                if seat % 3 == 2 {
                    let r = p.response.as_mut().unwrap();
                    let table = |k: usize| (k * 37 % 11) as f32 * 0.06 - 0.3;
                    for key in ["raise", "squeeze", "limp_defense"] {
                        let table = (0..dataset::TILT_LEN).map(table).collect();
                        r.raise_tilts.insert(key.into(), table);
                    }
                    r.contextual_reraise = Some(contextual::MODEL_ID.into());
                }
                Some(p)
            })
            .collect();
        s.set_table(vec![false; s.n], seats).unwrap();
        s
    }

    /// Locks on some of the nodes: every hand does one thing there, and other
    /// hands raise to every size.
    fn lock_some(s: &mut PreflopSolver) {
        for node in (0..s.nodes.len()).step_by(7) {
            let na = s.nodes[node].actions.len();
            if na == 0 {
                continue;
            }
            let mut sigma = vec![0f32; na * NUM_CLASSES];
            for h in 0..NUM_CLASSES {
                sigma[(h * 31 + node) % na * NUM_CLASSES + h] = 1.0;
            }
            s.point_locks.insert(node as u32, sigma);
        }
    }

    /// An answer is worked out once for all the nodes with its key, for whichever
    /// of them is asked first. So the seat must have the same hands at all of
    /// them, and play each as it would if nobody had asked before. With locks too.
    fn one_answer_fits_all(cfg: serde_json::Value) {
        let (mut s, mut alone) = (full_of_models(cfg.clone()), full_of_models(cfg));
        each_its_own_answer(&s, &alone);
        lock_some(&mut s);
        lock_some(&mut alone);
        each_its_own_answer(&s, &alone);
    }

    fn each_its_own_answer(s: &PreflopSolver, alone: &PreflopSolver) {
        let line = |node: usize| {
            let path = s.path_to_node(node).unwrap();
            let steps = s.node_view(&path).unwrap().history;
            let step =
                |h: &PfHistoryStep| Some(format!("{} {}", h.actor_pos, h.actions[h.chosen?].label));
            steps.iter().filter_map(step).collect::<Vec<_>>().join(", ")
        };
        let mut seen: HashMap<(u8, Case), (usize, Vec<f64>)> = HashMap::new();
        for node in 0..s.nodes.len() {
            let nd = &s.nodes[node];
            if nd.actions.is_empty() || nd.raises == 0 {
                continue;
            }
            let range = s.range_at(node);
            for law in &LAWS {
                let case = s.case(node, law, None, s.seats(node, law.key).0);
                let (first, hands) = seen
                    .entry((nd.actor, case))
                    .or_insert_with(|| (node, range.clone()));
                let off: f64 = range.iter().zip(&*hands).map(|(a, b)| (a - b).abs()).sum();
                assert!(
                    off < 1e-3,
                    "one key, but {off:.1} combos apart:\n  {}\n  {}",
                    line(*first),
                    line(node)
                );
            }
            let prof = alone.seat_profiles[nd.actor as usize].as_ref().unwrap();
            prof.response.as_ref().unwrap().usual_prices.forget();
            let (kept, own) = (s.profile_sigma(node), alone.profile_sigma(node));
            assert_eq!(kept, own, "not its own answer: {}", line(node));
        }
    }

    #[test]
    fn nodes_with_one_key_have_the_same_hands() {
        one_answer_fits_all(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 100.0,
            "limp": true, "open_raises": [3.0, 5.0], "raise_mults": [3.0, 5.0],
            "fourbet_mults": [2.0, 2.5], "max_raises": 4, "add_allin": true
        }));
    }

    #[test]
    fn nodes_with_one_key_have_the_same_hands_with_other_stacks() {
        one_answer_fits_all(serde_json::json!({
            "positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.5, 1.0], "stack": 100.0,
            "stacks": [100.0, 25.0, 60.0, 14.0],
            "limp": true, "open_raises": [2.5, 5.0], "raise_mults": [2.0, 3.0],
            "fourbet_mults": [2.0], "max_raises": 4, "add_allin": true
        }));
        one_answer_fits_all(serde_json::json!({
            "positions": ["HJ", "CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.0, 0.5, 1.0], "stack": 100.0,
            "stacks": [100.0, 40.0, 20.0, 100.0, 60.0],
            "limp": true, "open_raises": [3.0], "raise_mults": [3.0], "max_raises": 3, "add_allin": true
        }));
    }

    #[test]
    fn a_line_reads_back_in_order() {
        let line = [
            step(BUCKET_VS_LIMPS, false),
            step(BUCKET_VS_RAISE, true),
            step(BUCKET_VS_3BET, false),
        ]
        .iter()
        .fold(0u32, |l, s| l << 4 | s);
        assert_eq!(
            steps(line).collect::<Vec<_>>(),
            [
                (BUCKET_VS_LIMPS, false),
                (BUCKET_VS_RAISE, true),
                (BUCKET_VS_3BET, false)
            ]
        );
        assert_eq!(steps(0).count(), 0);
    }
}
