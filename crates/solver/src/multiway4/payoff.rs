//! Chips are linear in pot shares. Tournament equity instead depends on
//! the final stacks of *all* seats, including winners of deeper side pots.

use super::tree::{Kind, Mw4TreeConfig, Node, Tree, NP};
use crate::icm::postflop::IcmPricer;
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
    let mut pots = Vec::new();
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
            pots.push(Pot {
                amount: step * paid.count_ones() as f64,
                eligible,
            });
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
        let mut outcomes = HashMap::new();
        let mut cache = HashMap::new();
        let tables = tree
            .nodes
            .iter()
            .map(|node| {
                if !matches!(node.kind, Kind::Fold | Kind::Showdown) {
                    return None;
                }
                let key = (node.live, node.put.map(f64::to_bits));
                let t = cache.entry(key).or_insert_with(|| {
                    let mut table = layers(node, cfg);
                    if let Some(icm) = &pricer {
                        let mut price = |ranks| {
                            let (net, mut takers) = settle(&table, ranks);
                            let after: [f64; NP] = std::array::from_fn(|i| reference[i] + net[i]);
                            let out = icm.knocked_out(&after);
                            for (i, t) in takers.iter_mut().enumerate() {
                                if out & (1 << i) == 0 {
                                    *t = 0;
                                }
                            }
                            *outcomes
                                .entry((after.map(f64::to_bits), takers))
                                .or_insert_with(|| {
                                    let pay = icm.value(&after, |q| takers[q]);
                                    std::array::from_fn(|i| pay[i])
                                })
                        };
                        let nested = table
                            .pots
                            .iter()
                            .any(|pot| pot.eligible != node.live && pot.eligible.count_ones() > 1);
                        table.prizes = Some(if nested {
                            let mut rows = Vec::with_capacity(75);
                            for code in 0..=u8::MAX {
                                let ranks = std::array::from_fn(|i| (code >> (2 * i)) & 3);
                                // Keep exactly the rankings using consecutive labels from zero.
                                let used = ranks.iter().fold(0u8, |m, &v| m | 1 << v);
                                if (used + 1).is_power_of_two() {
                                    rows.push((ranks, price(ranks)));
                                }
                            }
                            Prizes::Ordered(rows)
                        } else {
                            let mut wins = Box::new([[0.0; NP]; 1 << NP]);
                            let mut mask = node.live;
                            while mask != 0 {
                                wins[mask as usize] =
                                    price(std::array::from_fn(|i| (mask >> i) & 1));
                                mask = (mask - 1) & node.live;
                            }
                            Prizes::Winners(wins)
                        });
                    }
                    Arc::new(table)
                });
                Some(t.clone())
            })
            .collect();
        // Every Winners / Ordered row comes from outcomes. Check each
        // distinct price and each distinct set of chip layers just once.
        if outcomes.values().flatten().any(|x| !x.is_finite())
            || cache.values().any(|t| {
                t.base.iter().any(|x| !x.is_finite())
                    || t.pots.iter().any(|pot| !pot.amount.is_finite())
            })
        {
            return Err("non-finite four-player payoff".into());
        }
        Ok(Self {
            scale,
            equity: pricer
                .as_ref()
                .map_or_else(Vec::new, |p| p.start_equity().to_vec()),
            tables,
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
}
