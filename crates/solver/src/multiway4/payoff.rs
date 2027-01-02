//! Chips are linear in pot shares. Tournament equity instead depends on
//! the final stacks of *all* seats, including winners of deeper side pots.

use super::tree::{Kind, Mw4TreeConfig, Node, Tree, NP};
use crate::icm::postflop::IcmPricer;
use rayon::prelude::*;
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Copy, Debug)]
pub(super) struct Pot {
    pub amount: f64,
    pub eligible: u8,
}

pub(super) struct Table {
    pub base: [f64; NP],
    pub pots: Vec<Pot>,
    pub prizes: Option<Prizes>,
}

pub(super) type WinnerValues = [[f64; NP]; 1 << NP];

pub(super) enum Prizes {
    /// Only the set of main-pot winners matters.
    Winners(Box<WinnerValues>),
    /// One row for each of the 75 weak orders, including every possible tie.
    Ordered(Vec<([u8; NP], [f64; NP])>),
}

pub(super) struct Payoffs {
    pub scale: f64,
    pub equity: Vec<f64>,
    pub tables: Vec<Option<Arc<Table>>>,
    /// Prices final stacks, from these stacks at the root.
    icm: Option<(IcmPricer, [f64; NP])>,
}

fn layers(node: &Node, cfg: &Mw4TreeConfig) -> Table {
    let mut base = node.put.map(|x| -x);
    let mut levels = node.put;
    levels.sort_by(f64::total_cmp);
    let mut prev = 0.0;
    let mut pots: Vec<Pot> = Vec::new();
    for level in levels {
        let step = level - prev;
        if step == 0.0 {
            continue;
        }
        prev = level;
        let paid = (0..NP).fold(0u8, |m, i| m | (u8::from(node.put[i] >= level) << i));
        let eligible = paid & node.live;
        if paid.count_ones() == 1 || eligible == 0 {
            // Uncalled chips are returned in full, even with rake.
            for (p, b) in base.iter_mut().enumerate() {
                if paid & (1 << p) != 0 {
                    *b += step;
                }
            }
        } else {
            let amount = step * paid.count_ones() as f64;
            match pots.last_mut() {
                // Only players who have folded put in less: the same pot.
                Some(pot) if pot.eligible == eligible => pot.amount += amount,
                _ => pots.push(Pot { amount, eligible }),
            }
        }
    }
    // All supported roots have seen a flop. Take the cap once, across
    // all matched layers, then distribute the drop pro rata.
    let matched = pots.iter().map(|pot| pot.amount).sum::<f64>();
    let rate = cfg.rake(matched, node.street as usize + 3) / matched;
    for pot in &mut pots {
        pot.amount *= 1.0 - rate;
    }
    Table {
        base,
        pots,
        prizes: None,
    }
}

fn settle(table: &Table, rank: [u8; NP]) -> ([f64; NP], [u32; NP]) {
    let mut net = table.base;
    let mut last = [0; NP];
    for pot in &table.pots {
        let in_pot = |i: usize| pot.eligible & (1 << i) != 0;
        let best = (0..NP)
            .filter(|&i| in_pot(i))
            .map(|i| rank[i])
            .max()
            .unwrap();
        let winners = (0..NP)
            .filter(|&i| in_pot(i) && rank[i] == best)
            .fold(0u32, |m, i| m | 1 << i);
        for i in 0..NP {
            if winners & (1 << i) != 0 {
                net[i] += pot.amount / winners.count_ones() as f64;
            }
            if in_pot(i) && pot.eligible.count_ones() >= 2 {
                last[i] = winners;
            }
        }
    }
    (net, last)
}

/// The rankings that can make a difference to the prizes, for these seats left.
fn rankings(table: &Table, live: u8) -> Vec<[u8; NP]> {
    if nested(table, live) {
        // Keep exactly the rankings using consecutive labels from zero.
        let all = (0..=u8::MAX).map(|code| std::array::from_fn(|i| (code >> (2 * i)) & 3));
        let used = |ranks: &[u8; NP]| ranks.iter().fold(0u8, |m, &v| m | 1 << v);
        all.filter(|ranks| (used(ranks) + 1).is_power_of_two())
            .collect()
    } else {
        let winners = (1..=live).filter(|mask| mask & !live == 0);
        winners
            .map(|mask| std::array::from_fn(|i| (mask >> i) & 1))
            .collect()
    }
}

/// Whether different seats can win different pots.
fn nested(table: &Table, live: u8) -> bool {
    let smaller = |pot: &Pot| pot.eligible != live && pot.eligible.count_ones() > 1;
    table.pots.iter().any(smaller)
}

/// Give each end its prizes, and return all the different ones. They take most
/// of the time to open a spot with a large field: there all threads price.
fn award(
    icm: &IcmPricer,
    reference: &[f64; NP],
    large: bool,
    ends: &mut [(u8, Table)],
) -> Vec<[f64; NP]> {
    // By final stacks, and who takes the bounty of each seat that is out.
    let mut outcomes = Vec::new();
    let mut place_of = HashMap::new();
    let mut outcome = |table: &Table, ranks| {
        let (net, mut takers) = settle(table, ranks);
        let after: [f64; NP] = std::array::from_fn(|i| reference[i] + net[i]);
        let out = icm.knocked_out(&after);
        for (i, t) in takers.iter_mut().enumerate() {
            if out & (1 << i) == 0 {
                *t = 0;
            }
        }
        let place = place_of.entry((after.map(f64::to_bits), takers));
        *place.or_insert_with(|| {
            outcomes.push((after, takers));
            outcomes.len() - 1
        })
    };
    let mut rows: Vec<Vec<([u8; NP], usize)>> = Vec::with_capacity(ends.len());
    for (live, table) in ends.iter() {
        let ranks = rankings(table, *live).into_iter();
        rows.push(ranks.map(|ranks| (ranks, outcome(table, ranks))).collect());
    }
    let price = |(after, takers): &([f64; NP], [u32; NP])| -> [f64; NP] {
        let pay = icm.value(after, |q| takers[q]);
        std::array::from_fn(|i| pay[i])
    };
    let prices: Vec<[f64; NP]> = if large {
        outcomes.par_iter().map(price).collect()
    } else {
        outcomes.iter().map(price).collect()
    };
    for ((live, table), rows) in ends.iter_mut().zip(rows) {
        let rows = rows
            .into_iter()
            .map(|(ranks, place)| (ranks, prices[place]));
        table.prizes = Some(if nested(table, *live) {
            Prizes::Ordered(rows.collect())
        } else {
            let mut wins = Box::new([[0.0; NP]; 1 << NP]);
            for (won, pay) in rows {
                let mask = (0..NP).fold(0, |m, i| m | usize::from(won[i]) << i);
                wins[mask] = pay;
            }
            Prizes::Winners(wins)
        });
    }
    prices
}

impl Payoffs {
    pub fn new(cfg: &Mw4TreeConfig, tree: &Tree) -> Result<Self, String> {
        let reference = cfg.stacks.map(|s| s + cfg.root_put());
        let pricer = cfg
            .icm
            .as_ref()
            .map(|icm| IcmPricer::new(icm, reference.to_vec()));
        let scale = pricer.as_ref().map_or(1.0, |p| p.scale);
        if !scale.is_finite()
            || scale <= 0.0
            || pricer
                .as_ref()
                .is_some_and(|p| p.start_equity().iter().any(|x| !x.is_finite()))
        {
            return Err("unrepresentable ICM scale or starting equity".into());
        }
        // Ends with the same bets and the same players left share a table.
        let mut kinds = HashMap::new();
        let mut ends = Vec::new();
        let kind_of = tree.nodes.iter().map(|node| {
            matches!(node.kind, Kind::Fold | Kind::Showdown).then(|| {
                let key = (node.live, node.put.map(f64::to_bits));
                *kinds.entry(key).or_insert_with(|| {
                    ends.push((node.live, layers(node, cfg)));
                    ends.len() - 1
                })
            })
        });
        let kind_of: Vec<Option<usize>> = kind_of.collect();
        let mut prices = Vec::new();
        if let (Some(icm), Some(prizes)) = (&pricer, &cfg.icm) {
            // One price takes a microsecond at a final table and milliseconds
            // with a large field: a step for each way to place the others.
            let large = crate::icm::state_count(NP, &prizes.groups(), prizes.payouts.len())
                .is_none_or(|s| s > 256);
            prices = award(icm, &reference, large, &mut ends);
        }
        // Every Winners / Ordered row comes from `prices`. Check each
        // distinct price and each distinct set of chip layers just once.
        if prices.iter().flatten().any(|x| !x.is_finite())
            || ends.iter().any(|(_, t)| {
                t.base.iter().any(|x| !x.is_finite())
                    || t.pots.iter().any(|pot| !pot.amount.is_finite())
            })
        {
            return Err("non-finite four-player payoff".into());
        }
        let ends: Vec<Arc<Table>> = ends.into_iter().map(|(_, t)| Arc::new(t)).collect();
        let tables = kind_of
            .into_iter()
            .map(|kind| kind.map(|k| ends[k].clone()));
        Ok(Self {
            scale,
            equity: pricer
                .as_ref()
                .map_or_else(Vec::new, |p| p.start_equity().to_vec()),
            tables: tables.collect(),
            icm: pricer.map(|p| (p, reference)),
        })
    }

    /// Browse's zero for p where p has no fold, as with three players: each
    /// live opponent in turn takes the whole pot now, with equal weight.
    /// A bet nobody has called yet is part of the pot p gives up.
    pub fn given_up(&self, node: &Node, live: u8, p: usize) -> f64 {
        let Some((pricer, reference)) = &self.icm else {
            return -node.put[p];
        };
        let pot = node.put.iter().sum::<f64>();
        let lost: Vec<f64> = (0..NP)
            .filter(|&w| w != p && live & (1 << w) != 0)
            .map(|w| {
                let mut after: [f64; NP] = std::array::from_fn(|i| reference[i] - node.put[i]);
                after[w] += pot;
                pricer.value(&after, |_| 1 << w)[p]
            })
            .collect();
        lost.iter().sum::<f64>() / lost.len() as f64
    }

    /// What winning the pot as it lies at a node is worth to p over giving it
    /// up, as with three players. `None` without prizes.
    pub fn pot_worth(&self, node: &Node, live: u8, p: usize) -> Option<f64> {
        let (pricer, reference) = self.icm.as_ref()?;
        let mut after: [f64; NP] = std::array::from_fn(|i| reference[i] - node.put[i]);
        after[p] += node.put.iter().sum::<f64>();
        Some(pricer.value(&after, |_| 1 << p)[p] - self.given_up(node, live, p))
    }
}
