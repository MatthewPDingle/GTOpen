//! Experimental full-deck payoffs for three-seat ICM shove/fold games.
//! A folded player's two cards stay out of the deck on both alternatives.
use super::{
    equities_after, pots_of, Endings, HashMap, PreflopSolver, KIND_FOLD_WIN, KIND_POT_SHARE,
};
use crate::preflop::{
    equity::{class_combos, EquityTable, NUM_CLASSES as N},
    PreflopConfig, KIND_ACTION,
};
use std::sync::Arc;

pub(crate) const NAME: &str = "three_orders_v1";
const ROWS: usize = N * (N + 1) * (N + 2) / 6;
const ORDERS: [[u8; 3]; 13] = [
    [0, 0, 0],
    [0, 0, 1],
    [0, 1, 0],
    [0, 1, 1],
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 0],
    [1, 0, 1],
    [1, 0, 2],
    [1, 1, 0],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];
const PERMS: [[usize; 3]; 6] = [
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];
const WIDTH: usize = N * N * N;
const DEN: f64 = 1225. * 1128. * 1_370_754.;

/// joint[a,b,h] is the factor correcting the two opponent priors given h.
/// Each showdown has a table in the same layout per traverser, including
/// the prize changes of players who folded. Walks only need joint.
pub(crate) struct Prices {
    joint: Vec<f32>,
    leaves: Vec<Leaf>,
}
struct Leaf {
    values: [[f64; 13]; 3],
    pay: [Vec<f32>; 3],
}

fn check_file(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() != 8 + ROWS * 52 || &bytes[..8] != b"GTO3ORD1" {
        return Err("expected a GTO3ORD1 table (42,577,868 bytes)".into());
    }
    // A word checksum against accidental edits or a different class ordering.
    let check = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .fold(0xcbf29ce484222325u64, |acc, b| {
            (acc ^ u32::from_le_bytes(*b) as u64).wrapping_mul(1099511628211)
        });
    if check != 0xfe1ee348670d3341 {
        return Err("unexpected three-seat table checksum".into());
    }
    Ok(())
}

fn winners(mask: u32, order: [u8; 3]) -> u32 {
    let best = (0..3)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| order[i])
        .min()
        .unwrap();
    (0..3)
        .filter(|&i| order[i] == best)
        .fold(0, |w, i| w | (mask & (1 << i)))
}

impl PreflopSolver {
    /// Explicit CPU opt-in. Accept the exact same config as new(), including
    /// stacks before blinds but excluding dead antes. Never fall back silently.
    pub fn new_order3(
        cfg: PreflopConfig,
        eq: Arc<EquityTable>,
        bytes: &[u8],
    ) -> Result<Self, String> {
        let Some(icm) = &cfg.icm else {
            return Err("three_orders_v1 needs ICM payouts".into());
        };
        if cfg.positions.len() != 3
            || cfg.limp
            || cfg.max_raises != 1
            || !cfg.add_allin
            || !cfg.open_raises.is_empty()
            || cfg.open_raises_by_seat.is_some()
            || cfg.has_straddle()
            || cfg.splash != 0.
            || !cfg.card_removal
            || !cfg.folded_cards
            || !icm.groups().is_empty()
            || icm.bounties.is_some()
            || cfg.side_game.is_some()
            || cfg.rake_pct != 0.
        {
            return Err("three_orders_v1 needs three-handed final-table shove/fold ICM, both card corrections, no bounties, rake, straddle or splash".into());
        }
        check_file(bytes)?;
        let mut game = Self::new(cfg, eq)?;
        let prices = Prices::build(&game, bytes)?;
        let table =
            Arc::get_mut(game.icm.as_mut().unwrap()).ok_or("shared ICM table at construction")?;
        table.order3 = Some(prices);
        Ok(game)
    }

    pub(crate) fn uses_order3(&self) -> bool {
        self.icm.as_ref().is_some_and(|t| t.order3.is_some())
    }
}

impl Prices {
    fn build(s: &PreflopSolver, bytes: &[u8]) -> Result<Self, String> {
        let t = s.icm.as_ref().unwrap();
        let start: [f64; 3] = std::array::from_fn(|i| s.cfg.stack_of(i) + s.cfg.ante_of(i));
        let icm = s.cfg.icm.as_ref().unwrap();
        // Keep this prototype bounded in memory and exclude any flop with betting left.
        if s.nodes.len() > 13
            || s.nodes.iter().any(|nd| {
                (nd.kind == KIND_ACTION
                    && nd
                        .actions
                        .iter()
                        .any(|a| !matches!(a.kind.as_str(), "fold" | "jam" | "call")))
                    || (nd.kind == KIND_POT_SHARE
                        && (0..3)
                            .filter(|&p| {
                                nd.live & (1 << p) != 0 && s.cfg.left(p, nd.invested[p]) > 1e-9
                            })
                            .count()
                            > 1)
            })
        {
            return Err(
                "three_orders_v1 requires a pure three-seat shove/fold tree without postflop play"
                    .into(),
            );
        }
        let mut leaves = Vec::with_capacity(t.terms.len());
        let mut show = Vec::new();
        for (node, nd) in s
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, nd)| nd.kind != KIND_ACTION)
        {
            let pots = pots_of(nd);
            let mut end = Endings {
                start: &start,
                chips: start.iter().sum(),
                bounties: None,
                keys: HashMap::new(),
                stacks: Vec::new(),
            };
            let refs = ORDERS.map(|order| {
                let won: Vec<u32> = pots.iter().map(|&(_, mask)| winners(mask, order)).collect();
                end.end(&pots, &nd.invested, &won).stacks
            });
            let prizes = equities_after(&start, &end.stacks, &[], &icm.payouts);
            let values = std::array::from_fn(|p| {
                refs.map(|i| (prizes[i * 3 + p] - t.start_equity[p]) * t.scale)
            });
            debug_assert_eq!(t.index[node] as usize, leaves.len());
            let size = if nd.kind == KIND_FOLD_WIN {
                0
            } else {
                show.push(leaves.len());
                WIDTH
            };
            leaves.push(Leaf {
                values,
                pay: std::array::from_fn(|_| vec![0.; size]),
            });
        }
        let mut joint = vec![0.; WIDTH];
        // Map a canonical row back to table seat order. The file's rank grid
        // starts with AA, the solver's with 22. Only visit distinct assignments.
        let columns = PERMS.map(|perm| {
            ORDERS.map(|r| {
                let seat_order = perm.map(|p| r[p]);
                ORDERS.iter().position(|v| *v == seat_order).unwrap()
            })
        });
        let mut rows = bytes[8..].as_chunks::<52>().0.iter();
        for z in 0..N {
            for y in 0..=z {
                for x in 0..=y {
                    let row = rows.next().unwrap();
                    let counts: [f64; 13] = std::array::from_fn(|i| {
                        u32::from_le_bytes(row[4 * i..][..4].try_into().unwrap()) as f64
                    });
                    let sum = counts.iter().sum::<f64>();
                    if sum == 0. {
                        continue;
                    }
                    let key = [x, y, z].map(|i| N - 1 - i);
                    // Counterfactual reach already includes each opponent's class probability.
                    let factor = 1326. * 1326.
                        / (DEN * key.map(|h| class_combos(h) as f64).iter().product::<f64>());
                    for (&perm, cols) in PERMS.iter().zip(&columns) {
                        let cards = perm.map(|q| key[q]);
                        if (cards[0] == cards[1] && perm[0] > perm[1])
                            || (cards[0] == cards[2] && perm[0] > perm[2])
                            || (cards[1] == cards[2] && perm[1] > perm[2])
                        {
                            continue;
                        }
                        let mut weights = [0.; 13];
                        for (i, &j) in cols.iter().enumerate() {
                            weights[j] = counts[i] * factor;
                        }
                        let offsets: [usize; 3] = std::array::from_fn(|p| {
                            (cards[(p + 1) % 3] * N + cards[(p + 2) % 3]) * N + cards[p]
                        });
                        joint[offsets[0]] = (sum * factor) as f32;
                        for &leaf in &show {
                            let l = &mut leaves[leaf];
                            for (p, &offset) in offsets.iter().enumerate() {
                                l.pay[p][offset] = l.values[p]
                                    .iter()
                                    .zip(&weights)
                                    .map(|(v, w)| v * w)
                                    .sum::<f64>()
                                    as f32;
                            }
                        }
                    }
                }
            }
        }
        Ok(Self { joint, leaves })
    }

    pub(crate) fn mass(&self, p: usize, reaches: &[Vec<f32>]) -> [f64; N] {
        contract(&self.joint, p, reaches)
    }
    pub(crate) fn price(&self, index: usize, p: usize, reaches: &[Vec<f32>], out: &mut [f32]) {
        let l = &self.leaves[index];
        let (table, scale) = if l.pay[p].is_empty() {
            (&self.joint, l.values[p][0])
        } else {
            (&l.pay[p], 1.)
        };
        let values = contract(table, p, reaches);
        for (x, v) in out.iter_mut().zip(values) {
            *x = (v * scale) as f32;
        }
    }
}

fn contract(table: &[f32], p: usize, reaches: &[Vec<f32>]) -> [f64; N] {
    let a = &reaches[(p + 1) % 3];
    let b = &reaches[(p + 2) % 3];
    let mut out = [0f64; N];
    for (&x, block) in a.iter().zip(table.as_chunks::<{ N * N }>().0) {
        if x == 0. {
            continue;
        }
        for (&y, row) in b.iter().zip(block.as_chunks::<N>().0) {
            if y == 0. {
                continue;
            }
            let w = x as f64 * y as f64;
            for (dst, &v) in out.iter_mut().zip(row) {
                *dst += w * v as f64;
            }
        }
    }
    out
}
