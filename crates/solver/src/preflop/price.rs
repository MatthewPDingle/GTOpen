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
    sync::{Arc, OnceLock, RwLock},
};

use serde::{Deserialize, Serialize};

use super::{
    class_combos, class_prob, cold_vs_3bet_policy, dataset::DatasetModel, reference, BucketPolicy,
    BuildState, EquityTable, PreflopConfig, PreflopSolver, SeatProfile, BUCKET_SQUEEZE,
    BUCKET_UNOPENED, BUCKET_VS_3BET, BUCKET_VS_LIMPS, BUCKET_VS_RAISE, NUM_CLASSES,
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

pub(super) const LAWS: [Law; 4] = [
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
];

/// Facing a re-raise, a model's number is that of the player who raised and is
/// 3-bet. How he came in otherwise adds to the log odds of a fold and has a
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
/// profile, how the seat came in, the price, what the seats add (`by_seats`)
/// and whether the raise is a 4-bet or more.
type Case = (&'static str, Option<usize>, u32, u32, u32, bool);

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
/// only counted this way do pots with and without them fall on one line.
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
    let pot = theirs + cfg.ante_total() + cfg.splash + call;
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

/// Where each hand class stands (0 = best) by equity against a random hand,
/// and by how readily the reference solve goes on with it against a raise: the
/// two orders `generate_profile` fills a model's ranges by.
#[derive(Default)]
pub(super) struct Ranks(OnceLock<[Vec<f64>; 2]>);

impl Ranks {
    fn get(&self, eq: &EquityTable) -> &[Vec<f64>; 2] {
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
            [
                rank(&|h| strength[h]),
                rank(&|h| {
                    (reference::CALL_SCORE[h] + reference::THREEBET_SCORE[h]) as f64
                        + 1e-6 * strength[h]
                }),
            ]
        })
    }

    /// The hand classes in the order a model goes on with them in a situation,
    /// first the one it folds last. `by_cards`: how far the player goes by his
    /// cards alone (`HudStats::flatten`); facing a re-raise everybody does.
    fn order(&self, eq: &EquityTable, key: &str, by_cards: f64) -> Vec<usize> {
        let [strength, defense] = self.get(eq);
        let by_cards = if key == "reraise" { 1.0 } else { by_cards };
        let at = |h: usize| by_cards * strength[h] + (1.0 - by_cards) * defense[h];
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

fn steps(line: u32) -> impl Iterator<Item = (u8, bool)> {
    (0..8)
        .rev()
        .map(move |i| (line >> (4 * i)) & 15)
        .filter(|&s| s > 0)
        .map(|s| (((s - 1) / 2) as u8, (s - 1) % 2 == 1))
}

impl PreflopSolver {
    /// The combos of each hand class a seat still has after `line` when it
    /// plays by its model. A situation the model leaves to the solver takes
    /// nothing away.
    fn range_after(&self, prof: &SeatProfile, line: u32) -> Vec<f64> {
        let mut range: Vec<f64> = (0..NUM_CLASSES).map(|h| class_combos(h) as f64).collect();
        let bucket = |b: u8| prof.buckets.get(b as usize).and_then(|p| p.as_ref());
        let response = prof.response.as_ref();
        let mut before: Option<u8> = None;
        for (b, raised) in steps(line) {
            let cold;
            let policy = match (b, before) {
                (BUCKET_VS_RAISE | BUCKET_SQUEEZE, Some(entry)) => response
                    .and_then(|r| r.limp_unopened.as_ref())
                    .filter(|_| entry == BUCKET_UNOPENED)
                    .or(prof.limp_defense.as_ref())
                    .or(bucket(b)),
                (BUCKET_VS_3BET, None) => {
                    cold = match (
                        response.and_then(|r| r.cold_reraise.as_ref()),
                        bucket(BUCKET_VS_RAISE),
                        bucket(b),
                    ) {
                        (Some(p), _, _) => Some(p.clone()),
                        (None, Some(raise), Some(p)) => Some(cold_vs_3bet_policy(raise, p)),
                        (None, _, p) => p.cloned(),
                    };
                    cold.as_ref()
                }
                _ => bucket(b),
            };
            before = before.or(Some(b));
            let Some(p) = policy else { continue };
            for (h, combos) in range.iter_mut().enumerate() {
                let share = if raised {
                    p.raise[h] + p.jam[h]
                } else {
                    p.call[h]
                };
                *combos *= share.clamp(0.0, 1.0) as f64;
            }
        }
        range
    }

    /// The hands a seat makes the first raise with: what its "fold to 3-bet" is
    /// a share of.
    fn opens(&self, prof: &SeatProfile, seat: usize) -> Vec<f64> {
        let first_in = [BUCKET_UNOPENED, BUCKET_VS_LIMPS, BUCKET_VS_RAISE];
        first_in
            .iter()
            // the last blind never opens first in
            .skip((self.cfg.unraised_winner() == Some(seat)) as usize)
            .map(|&b| self.range_after(prof, step(b, true)))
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
        let nd = &self.nodes[node];
        let seats = self.seats(node, key);
        let case = (
            law.key,
            band.map(|b| b.0),
            nd.line,
            nd.price.to_bits(),
            (seats.0 as f32).to_bits(),
            nd.raises > 2,
        );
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
        let range = self.range_after(prof, nd.line);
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
        let first = steps(nd.line).next();
        let pol = match key {
            "limp_defense" => prof
                .response
                .as_ref()
                .and_then(|r| r.limp_unopened.as_ref())
                .filter(|_| matches!(first, Some((BUCKET_UNOPENED, _))))
                .or(prof.limp_defense.as_ref()),
            _ => prof.buckets.get(nd.bucket as usize)?.as_ref(),
        }?;
        self.at_price(node, prof, key, None, pol)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
