//! Tournament (ICM) payoffs for three-player postflop spots.
//!
//! Every terminal pays each player the change in its Malmuth–Harville prize
//! equity, in big-blind equivalents, measured from the root with the pot
//! split evenly (see `icm::postflop`). The terminal evaluator works with
//! payoff tables indexed by how each opponent's hand compares with the
//! traverser's (`payoff_table`), which fixes every player's chips. Under ICM
//! a player's prize also depends on the other players' stacks, so two cases
//! also need the order of the opponents' hands: both opponents beat the
//! traverser (or both lose to it, which matters when they contest a side
//! pot it is not in), and the traverser has folded while the other two show
//! down. For those the table holds the value when the second opponent wins,
//! and `order` the corrections when the first wins or they tie, which the
//! evaluator weights with the exact mass of the pairs in that order
//! (`eval::side_in_order`).
//!
//! Bounties fit the same tables: who takes one depends on the order of the
//! hands and nothing else. So does a side game (`MwTreeConfig.side_gains`):
//! a terminal then pays chips, net of rake, plus what each player gains when
//! a given player wins the main pot.

use std::{
    collections::{HashMap, HashSet},
    hash::{BuildHasherDefault, Hasher},
};

use rayon::prelude::*;

use super::tree::{others, payoff_table, MwNode, MwTree, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, NP};
use crate::{
    icm::postflop::{IcmPricer, PostflopIcm},
    side_game::Gains,
};

/// Net chips (won minus put) for every player at a terminal, given each
/// player's hand strength (higher wins), and for each live player who won the
/// last pot they were in, as a mask of bits. Pots are settled layer by
/// layer; folded players contribute but cannot win. No rake.
fn settle(node: &MwNode, strength: [i32; NP]) -> ([f64; NP], [u32; NP]) {
    let put = node.put.map(|x| x as f64);
    let max_put = put.iter().copied().fold(0.0f64, f64::max);
    let tol = 1e-9_f64.max(1e-6 * max_put);
    let mut levels: Vec<f64> = put.to_vec();
    levels.sort_by(f64::total_cmp);
    levels.dedup_by(|a, b| (*a - *b).abs() <= tol);
    let mut won = [0f64; NP];
    let mut last = [0u32; NP];
    let mut prev = 0.0;
    for &lv in &levels {
        let payers: Vec<usize> = (0..NP).filter(|&i| put[i] >= lv - tol).collect();
        let amount = (lv - prev) * payers.len() as f64;
        prev = lv;
        if amount <= 0.0 {
            continue;
        }
        let contenders: Vec<usize> = payers
            .iter()
            .copied()
            .filter(|&i| node.live & (1 << i) != 0)
            .collect();
        if contenders.is_empty() {
            // Only folded players paid this layer: give it back.
            for &i in &payers {
                won[i] += amount / payers.len() as f64;
            }
            continue;
        }
        let best = contenders.iter().map(|&i| strength[i]).max().unwrap();
        let winners: Vec<usize> = contenders
            .iter()
            .copied()
            .filter(|&i| strength[i] == best)
            .collect();
        for &i in &winners {
            won[i] += amount / winners.len() as f64;
        }
        // Only contested layers can bust a player or decide who takes a bounty;
        // an uncalled single-player excess layer never can.
        if contenders.len() >= 2 {
            let mask = winners.iter().fold(0, |m, w| m | 1 << w);
            for i in contenders {
                last[i] = mask;
            }
        }
    }
    (std::array::from_fn(|i| won[i] - put[i]), last)
}

/// What a terminal's money is worth.
enum Pricing {
    /// Prize equity of the stacks after the hand.
    Prizes {
        pricer: Box<IcmPricer>,
        reference: [f64; NP],
    },
    /// Chips net of rake, and the side game's money.
    SideGame {
        gains: Gains,
        rake_pct: f64,
        rake_cap: f64,
    },
}

/// Per-terminal payoff tables for a three-player tree whose players are not
/// paid in chips alone: tournament prizes or a side game.
pub struct MwIcm {
    pricing: Pricing,
    /// Per-player 3x3 table, as `payoff_table`, and order corrections (see
    /// `MwIcm::order`) of each `kind` of terminal.
    tables: Kinds<IcmTable>,
}

/// What a terminal's money depends on: what each player put in, and who is still
/// in.
fn kind(node: &MwNode) -> (u64, u64) {
    let [a, b, c] = node.put.map(|x| x.to_bits() as u64);
    (a << 32 | b, c << 32 | node.live as u64)
}

type Kinds<T> = HashMap<(u64, u64), T, BuildHasherDefault<Quick>>;

/// A quick hash for a `kind`: a solve looks one up at every terminal.
#[derive(Default)]
struct Quick(u64);

impl Hasher for Quick {
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|&x| self.write_u64(x.into()));
    }

    fn write_u64(&mut self, x: u64) {
        // both halves, so that each bit of the numbers changes the low bits too
        let x = (self.0 ^ x) as u128 * 0x9e37_79b9_7f4a_7c15;
        self.0 = x as u64 ^ (x >> 64) as u64;
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// One terminal's ICM prices per player: the 3x3 payoff table and the four
/// order corrections.
type IcmTable = [([[f64; 3]; 3], [f64; 4]); NP];

/// Final stacks, and who took each bounty (with a side game: what each player
/// put in, and the order of the hands).
type Outcome = ([u64; NP], [u32; NP]);

/// Prices already worked out.
pub type Priced = HashMap<Outcome, [f64; NP]>;

/// How three hands compare, as a number below 27: how many each of them beats.
fn standing(strength: [i32; NP]) -> usize {
    let beats = strength.map(|s| strength.iter().filter(|&&other| other < s).count());
    beats[0] + 3 * beats[1] + 9 * beats[2]
}

/// The thirteen ways three hands can compare: the `standing` of each, and
/// strengths that compare so.
fn orders() -> impl Iterator<Item = (usize, [i32; NP])> {
    let all = (0..27).map(|k| [k % 3, k / 3 % 3, k / 9]).enumerate();
    all.filter(|&(k, strength)| standing(strength) == k)
}

fn outcome(
    pricer: &IcmPricer,
    reference: &[f64; NP],
    node: &MwNode,
    strength: [i32; NP],
) -> Outcome {
    let (net, last) = settle(node, strength);
    let after: [f64; NP] = std::array::from_fn(|i| reference[i] + net[i]);
    let out = pricer.knocked_out(&after);
    let takers = std::array::from_fn(|q| last[q] * (out >> q & 1));
    (after.map(f64::to_bits), takers)
}

fn price(pricer: &IcmPricer, (after, takers): &Outcome) -> [f64; NP] {
    let v = pricer.value(&after.map(f64::from_bits), |q| takers[q]);
    [v[0], v[1], v[2]]
}

/// One terminal of each kind: a tree has the same ones on every runout.
fn ends(tree: &MwTree) -> Kinds<&MwNode> {
    tree.nodes
        .par_iter()
        // no thread is worth waking for fewer
        .with_min_len(1 << 12)
        .filter(|n| n.kind == KIND_TERM_FOLD || n.kind == KIND_TERM_SHOWDOWN)
        .fold(Kinds::default, |mut ends, node| {
            ends.entry(kind(node)).or_insert(node);
            ends
        })
        .reduce_with(|mut a, b| {
            a.extend(b);
            a
        })
        .unwrap_or_default()
}

/// The prizes for every way the three hands can compare at `ends`, worked out by
/// all threads.
fn priced<'a>(
    pricer: &IcmPricer,
    reference: &[f64; NP],
    ends: impl Iterator<Item = &'a MwNode>,
) -> Priced {
    let mut outcomes = HashSet::new();
    for node in ends {
        outcomes.extend(orders().map(|(_, s)| outcome(pricer, reference, node, s)));
    }
    let priced = |of| (of, price(pricer, &of));
    outcomes.into_par_iter().map(priced).collect()
}

impl MwIcm {
    pub fn build(tree: &MwTree, icm: &PostflopIcm) -> Self {
        let cfg = &tree.config;
        let share = cfg.starting_pot / NP as f64;
        let reference: [f64; NP] = std::array::from_fn(|i| cfg.stacks[i] + share);
        let pricer = IcmPricer::new(icm, reference.to_vec()).with_f32_puts(true);
        let ends = ends(tree);
        // One price takes a microsecond at a final table and milliseconds with a
        // large field: a step for each way to place the players not in the hand.
        let ways = icm.groups().into_iter().map(|g| g.count as f64 + 1.0);
        let cache = if ways.product::<f64>() > 16.0 {
            priced(&pricer, &reference, ends.values().copied())
        } else {
            Priced::new()
        };
        Self::with_pricing(
            ends,
            Pricing::Prizes {
                pricer: Box::new(pricer),
                reference,
            },
            cache,
        )
    }

    /// The tables of a cash game with a side game.
    pub fn build_side(tree: &MwTree, gains: &Gains) -> Self {
        Self::with_pricing(
            ends(tree),
            Pricing::SideGame {
                gains: gains.clone(),
                rake_pct: tree.config.rake_pct,
                rake_cap: tree.config.rake_cap,
            },
            Priced::new(),
        )
    }

    fn with_pricing(ends: Kinds<&MwNode>, pricing: Pricing, mut cache: Priced) -> Self {
        let mut me = MwIcm {
            pricing,
            tables: Kinds::default(),
        };
        let orders: Vec<_> = orders().collect();
        let mut table = |node| {
            let mut values = [[0.0; NP]; 27];
            for &(k, strength) in &orders {
                values[k] = me.values(node, strength, &mut cache);
            }
            std::array::from_fn(|p| Self::table_for(node, p, &values))
        };
        let tables = ends.into_iter().map(|(kind, node)| (kind, table(node)));
        me.tables = tables.collect();
        me
    }

    /// Big blinds per unit of prize (1 when no prizes are paid).
    pub fn scale(&self) -> f64 {
        match &self.pricing {
            Pricing::Prizes { pricer, .. } => pricer.scale,
            Pricing::SideGame { .. } => 1.0,
        }
    }

    /// Every player's prize equity at the root (empty when none are paid).
    pub fn start_equity(&self) -> &[f64] {
        match &self.pricing {
            Pricing::Prizes { pricer, .. } => pricer.start_equity(),
            Pricing::SideGame { .. } => &[],
        }
    }

    /// Browse reference when p has no fold action. Give the entire current
    /// pot to each live opponent in turn, with no more chips going in.
    /// These are hypothetical transfers, not showdowns: even a bet that
    /// hasn't been called yet is part of the pot p is giving up.
    pub(super) fn given_up(&self, node: &MwNode, live: u8, p: usize) -> f64 {
        let put = node.put.map(f64::from);
        let lost_to = |w: usize| match &self.pricing {
            Pricing::SideGame { gains, .. } => gains[w][p] - put[p],
            Pricing::Prizes { pricer, reference } => {
                let mut after: [f64; NP] = std::array::from_fn(|i| reference[i] - put[i]);
                after[w] += put.iter().sum::<f64>();
                pricer.value(&after, |_| 1 << w)[p]
            }
        };
        let (q, r) = others(p);
        if live & (1 << q) == 0 {
            lost_to(r)
        } else if live & (1 << r) == 0 {
            lost_to(q)
        } else {
            (lost_to(q) + lost_to(r)) / 2.0
        }
    }

    /// What winning the pot of a node is worth to p over giving it up
    /// (`given_up`). From a player who put in more than p that is no more than
    /// p did: the rest is not played for with p.
    pub(super) fn pot_worth(&self, node: &MwNode, p: usize) -> f64 {
        let put = node.put.map(f64::from);
        let (q, r) = others(p);
        let [q, r] = [q, r].map(|i| (i, put[i].min(put[p])));
        let won = match &self.pricing {
            Pricing::SideGame { gains, .. } => q.1 + r.1 + gains[p][p],
            Pricing::Prizes { pricer, reference } => {
                let mut after = *reference;
                after[p] += q.1 + r.1;
                after[q.0] -= q.1;
                after[r.0] -= r.1;
                pricer.value(&after, |_| 1 << p)[p]
            }
        };
        won - self.given_up(node, node.live, p)
    }

    /// Every player's value for given hand strengths (higher wins).
    pub fn values(&self, node: &MwNode, strength: [i32; NP], cache: &mut Priced) -> [f64; NP] {
        let (pricer, reference) = match &self.pricing {
            Pricing::Prizes { pricer, reference } => (pricer, reference),
            Pricing::SideGame {
                gains,
                rake_pct,
                rake_cap,
            } => {
                // how p does against o: 0 better, 1 tied, 2 worse
                let against =
                    |p: usize, o: usize| (strength[o].cmp(&strength[p]) as i8 + 1) as usize;
                // only who beats whom matters, and who is still in
                let order = [(0, 1), (0, 2), (1, 2)].map(|(p, o)| against(p, o) as u32);
                let key = [order[0], order[1], order[2] + 3 * node.live as u32];
                return *cache
                    .entry((node.put.map(|x| x.to_bits() as u64), key))
                    .or_insert_with(|| {
                        let live = (0..NP).filter(|&i| node.live & (1 << i) != 0);
                        let best = live.clone().map(|i| strength[i]).max().unwrap_or(0);
                        let mut first = live.filter(|&i| strength[i] == best);
                        // who wins the main pot alone, if anyone does
                        let winner = first.next().filter(|_| first.next().is_none());
                        std::array::from_fn(|p| {
                            let (q, r) = others(p);
                            let chips = payoff_table(node, p, *rake_pct, *rake_cap);
                            chips[against(p, q)][against(p, r)]
                                + winner.map_or(0.0, |w| gains[w][p])
                        })
                    });
            }
        };
        let outcome = outcome(pricer, reference, node, strength);
        *cache
            .entry(outcome)
            .or_insert_with(|| price(pricer, &outcome))
    }

    /// Player p's table and corrections from everyone's `values`, by `standing`.
    fn table_for(node: &MwNode, p: usize, values: &[[f64; NP]; 27]) -> ([[f64; 3]; 3], [f64; 4]) {
        let (q, r) = others(p);
        let live = |i: usize| node.live & (1 << i) != 0;
        let both = live(q) && live(r);
        let value = |sq: i32, sr: i32| {
            let mut s = [0i32; NP];
            s[p] = 10;
            s[q] = sq;
            s[r] = sr;
            values[standing(s)][p]
        };
        let mut pay = [[0f64; 3]; 3];
        let mut order = [0f64; 4];
        if both && !live(p) {
            // Folded: only q against r matters. Table: r wins.
            let base = value(1, 2);
            pay = [[base; 3]; 3];
            order[0] = value(2, 1) - base;
            order[1] = value(1, 1) - base;
            return (pay, order);
        }
        // An opponent weaker than p sits at 5, tied at 10, stronger at 15.
        let at = |c: usize| 5 * (c as i32 + 1);
        for (cq, prow) in pay.iter_mut().enumerate() {
            for (cr, entry) in prow.iter_mut().enumerate() {
                let (x, y) = (at(cq), at(cr));
                if both && cq == cr && cq != 1 {
                    // Both above or both below p: r wins in the table.
                    let base = value(x, x + 1);
                    *entry = base;
                    let slot = if cq == 2 { 0 } else { 2 };
                    order[slot] = value(x + 1, x) - base;
                    order[slot + 1] = value(x, x) - base;
                } else {
                    *entry = value(x, y);
                }
            }
        }
        (pay, order)
    }

    /// Player p's payoff table at a terminal of the tree this was built for.
    pub fn table(&self, node: &MwNode, p: usize) -> [[f64; 3]; 3] {
        self.tables[&kind(node)][p].0
    }

    /// By player whether some showdown pays by the opponents' order too: when
    /// both beat that player or the player has folded, and when both lose to it.
    #[cfg(all(feature = "metal", target_os = "macos"))]
    pub(crate) fn by_order(&self) -> [[bool; 2]; NP] {
        std::array::from_fn(|p| {
            [0, 2].map(|i| {
                let mut orders = self.tables.values().map(|t| t[p].1);
                orders.any(|o| o[i] != 0.0 || o[i + 1] != 0.0)
            })
        })
    }

    /// Player p's corrections for the opponents' order, added to the table
    /// value where it holds the second opponent (r) winning: [q beats r, q
    /// ties r] when both beat p, then the same when both lose to p. With p
    /// folded only the first pair is used, over all hands.
    pub fn order(&self, node: &MwNode, p: usize) -> [f64; 4] {
        self.tables[&kind(node)][p].1
    }
}
