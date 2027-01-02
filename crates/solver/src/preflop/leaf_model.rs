//! Realization "leafnet": the balanced model plus the learned flop correction.
//!
//! Heads-up flop terminals with chips behind are priced as under "balanced",
//! plus a per-class correction (fraction of the pot) predicted by the leaf
//! net (leafnet.rs) from both players' ranges at that terminal. The ranges
//! move while the solve runs, so the net is run again on the average
//! strategies every few iterations and its output replaces the corrections
//! the solve prices with (or is blended into them, see `refresh_weight`).
//!
//! Accuracy is always measured against the net's output at the strategies
//! being measured (`leaf_measure_begin`), whatever the solve is iterating
//! on, and a finished solve is left priced that way (`leaf_settle`). A save
//! does not store corrections, so this is also what a reload computes: a
//! loaded game shows the EVs and the gap the solve reported.
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use rayon::prelude::*;
use std::time::Instant;

use super::{
    equity::{class_prob, NUM_CLASSES},
    leaf_fix::LeafFix,
    leaf_icm::{PayoutFlop, PayoutNet},
    leaf_total::{book_leaf, leaf_total, LeafBooks, LeafSums, LeafTotal},
    leafnet::{pot_type_for_raises, LeafNet, LeafSpot},
    PreflopSolver, KIND_ACTION, KIND_POT_SHARE,
};

const NO_SLOT: u32 = u32::MAX;

/// The learned terminals a GPU engine reads: node indices, (oop, ip) seats
/// and the current corrections.
pub type LeafTerminals<'a> = (&'a [u32], &'a [[u8; 2]], &'a [f32]);
/// Weight of the newest net output at a refresh (None: 2/(k+1) at refresh
/// k, a linearly weighted average of all refreshes so far).
///
/// The default, 1, replaces the corrections with the net's output at the
/// average strategies. On the usual 6-max game with the loop 4 net (GPU)
/// the gap against the net's output at the current strategies then falls
/// steadily: 0.0041 bb at 2,000 iterations, 0.0019 at 4,000, 0.0010 at
/// 8,000. Weights of 0.3 and 0.5 gave 0.011 at 2,000 and 0.006 at 4,000,
/// and 0.3 jumped to 0.019 at 8,000 when one seat's blended values fell
/// behind its ranges. The linear average used before 2026-11 gave 0.033 at
/// 2,000 while the status showed 0.010. On 3-handed CPU games with the v1
/// net (examples/leaf_settle.rs) the weights from 0.3 to 1 end within
/// noise of each other, 0.001 to 0.003 by 6,000 iterations, once pruning
/// is off (see `PreflopSolver::prune`). Env PREFLOP_LEAF_BLEND: a fixed weight
/// in (0, 1], or "lin" for the linear average.
const REFRESH_WEIGHT: f32 = 1.0;

fn refresh_weight() -> Option<f32> {
    match std::env::var("PREFLOP_LEAF_BLEND") {
        Ok(v) if v.trim() == "lin" => None,
        Ok(v) => Some(
            v.trim()
                .parse()
                .ok()
                .filter(|w: &f32| *w > 0.0 && *w <= 1.0)
                .unwrap_or(REFRESH_WEIGHT),
        ),
        Err(_) => Some(REFRESH_WEIGHT),
    }
}

pub(crate) struct LeafState {
    pub(crate) net: Arc<LeafNet>,
    /// Per node: index of its learned terminal, or NO_SLOT.
    pub(crate) slot: Vec<u32>,
    /// Per learned terminal: its node and its (out of position, in position) seats.
    pub(crate) nodes: Vec<u32>,
    pub(crate) seats: Vec<[u8; 2]>,
    /// Corrections, terminal-major: [terminal][oop, ip][169]. Empty until the
    /// first refresh (pricing is then exactly balanced).
    pub(crate) corr: Vec<f32>,
    pub(crate) refreshes: u32,
    pub(crate) interval: u32,
    /// Weight of the newest net output at a refresh (None: 2/(k+1)).
    pub(crate) weight: Option<f32>,
    /// The net's output at the average strategies of iteration `fresh_at`,
    /// laid out like `corr` (zero where a player does not reach the
    /// terminal). Empty until first computed.
    pub(crate) latest: Vec<f32>,
    pub(crate) fresh_at: Option<u32>,
    /// The blended corrections, put aside while `latest` prices a measurement.
    pub(crate) aside: Option<Vec<f32>>,
    /// Bumped whenever `corr` changes (the GPU engine re-uploads then).
    pub(crate) version: u32,
    /// Research settings: pinning the total, blocking at the leaf
    /// (leaf_total.rs). The default uses the net's output as it is.
    pub(crate) books: LeafBooks,
    /// Research setting: corrections from a file, added to the net's output
    /// (leaf_fix.rs). None by default.
    pub(crate) fix: Option<LeafFixAt>,
    /// The payout net of a tournament game (leaf_icm.rs), whose output is
    /// part of the corrections. None without payouts, and in games that
    /// name none.
    pub(crate) payout: Option<LeafPayouts>,
    /// Where the time of the last refresh went.
    pub(crate) seconds: LeafSeconds,
}

/// The payout net and what the payouts make of every learned terminal.
pub(crate) struct LeafPayouts {
    pub(crate) net: Arc<PayoutNet>,
    pub(crate) flops: Vec<PayoutFlop>,
}

/// A corrections file matched to this game's learned terminals.
pub(crate) struct LeafFixAt {
    fix: LeafFix,
    /// Per learned terminal: the index of its own line in the file, or NO_SLOT.
    line: Vec<u32>,
}

/// Rounds between two refreshes of the learned values. The oftener, the fewer
/// rounds a solve needs: to 0.005 bb a six-handed game with limps takes 750 at
/// 5 and 1,650 at 50. At 2 it takes hardly fewer. A refresh lasts about half a
/// round of such a game on a card and one to two on the processor. Checks
/// (`check_plan`) fall on these rounds too: a check where the nets just ran does
/// not need them again.
pub const REFRESH_EVERY: u32 = 5;
/// The same where a card plays the rounds and the processor runs the nets,
/// which takes as long as ten rounds and more.
pub const REFRESH_EVERY_APART: u32 = 25;

/// Flops the processor gives the nets at once: enough for `layer.rs`, few enough
/// that its cores share them evenly.
pub(super) const AT_ONCE: usize = 12;

/// `rounds`, unless PREFLOP_LEAF_REFRESH asks for something else (research).
pub(super) fn refresh_interval(rounds: u32) -> u32 {
    std::env::var("PREFLOP_LEAF_REFRESH")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&v| v > 0)
        .unwrap_or(rounds)
}

/// Summary of one refresh, for logs and tests.
#[derive(Debug, Clone, Default)]
pub struct LeafRefresh {
    /// Learned terminals that both players reach with positive mass.
    pub priced: usize,
    pub terminals: usize,
    /// Reach-weighted mean |correction| and largest |correction|, fraction of the pot.
    pub mean_abs: f64,
    pub max_abs: f64,
    /// Mean over terminals (weighted by how often both players get there) of
    /// the chips the corrections add to the pot: oop's range-average
    /// correction plus ip's. Zero would mean the net only moves value
    /// between the players; positive means postflop play is worth more
    /// than balanced says to both of them.
    pub mean_excess: f64,
    /// Terminals priced with a correction from a file on top of the net's
    /// output (leaf_fix.rs).
    pub fixed: usize,
    /// Terminals whose total was pinned at this refresh (leaf_total.rs).
    pub pinned: usize,
    /// Terminals whose total is known (exactly, or by the net file's rule),
    /// and over them, weighted by how often both players get there, what the
    /// net's output as the solve books it pays the two players together
    /// above that total (fraction of the pot).
    pub known: usize,
    pub surplus: f64,
}

/// Where the time of one refresh went, in seconds of wall clock
/// (`PreflopSolver::leaf_seconds`). For the bench and for tuning: a refresh
/// stops the solve, so on a game with many learned terminals it is a real
/// part of the solve's time.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
pub struct LeafSeconds {
    /// Walking the average strategies to every learned terminal.
    pub walk: f64,
    /// Each terminal's inputs: the balanced shares, the blocker shift, the features.
    pub inputs: f64,
    /// The net.
    pub net: f64,
    /// Corrections from a file, the clamp, the pin and the sums of each terminal.
    pub book: f64,
    /// Putting the output into the corrections table, with the refresh's statistics.
    pub blend: f64,
}

/// The sums of one learned terminal at the current average strategies
/// (`PreflopSolver::leaf_sums`).
#[derive(Debug, Clone)]
pub struct LeafTerminalSums {
    pub node: usize,
    /// Index into `leafnet::POT_TYPES`.
    pub pot_type: usize,
    pub pot_bb: f64,
    /// How often both players get there (the product of their reach masses).
    pub weight: f64,
    /// What the two values must add up to, where that is known.
    pub known: LeafTotal,
    pub sums: LeafSums,
}

/// The net's output for one learned terminal.
struct LeafPred {
    /// Corrections as the solve prices with them, oop 169 then ip 169. With
    /// blockers on they include the shift to the plain share
    /// (`leaf_blocker_shift`), and so do the statistics of a refresh.
    corr: Vec<f32>,
    /// Both seats' reaches, normalized.
    reach: [Vec<f32>; 2],
    /// The product of the two reach masses.
    joint: f64,
    known: LeafTotal,
    sums: LeafSums,
    /// A correction from a file was added (leaf_fix.rs).
    fixed: bool,
}

impl PreflopSolver {
    /// Load the net and find the learned terminals (called from `new`).
    pub(super) fn install_leaf_model(&mut self) -> Result<(), String> {
        let net = LeafNet::load_named(self.cfg.leaf_net.as_deref())
            .map_err(|e| format!("the learned realization needs its leaf net ({e}); set LEAF_NET or pick another realization"))?;
        self.install_leaf_net(Arc::new(net))
    }

    /// Use a specific net (tests; research).
    pub fn install_leaf_net(&mut self, net: Arc<LeafNet>) -> Result<(), String> {
        if self.cfg.realization != "leafnet" {
            return Err("the leaf net is only used under realization \"leafnet\"".into());
        }
        if self.fit.is_none() {
            return Err("the learned realization needs the balanced realization fit (cache/realization_fit.json)".into());
        }
        let order = self.postflop_order();
        let mut slot = vec![NO_SLOT; self.nodes.len()];
        let (mut nodes, mut seats) = (Vec::new(), Vec::new());
        for (i, nd) in self.nodes.iter().enumerate() {
            if nd.kind != KIND_POT_SHARE || nd.live.count_ones() != 2 || !nd.side_pots.is_empty() {
                continue;
            }
            let live: Vec<usize> = order
                .iter()
                .cloned()
                .filter(|&q| nd.live & (1 << q) != 0)
                .collect();
            let left = live
                .iter()
                .map(|&q| self.cfg.left(q, nd.invested[q]))
                .fold(f64::MAX, f64::min);
            if (left / nd.pot).partial_cmp(&1e-9) != Some(Ordering::Greater) {
                continue; // all in: no postflop play to learn
            }
            slot[i] = nodes.len() as u32;
            nodes.push(i as u32);
            seats.push([live[0] as u8, live[1] as u8]);
        }
        let books = LeafBooks::from_env()?;
        books.check(net.total_rule.is_some())?;
        let fix = match LeafFix::from_env()? {
            Some(fix) => Some(self.match_leaf_fix(&slot, nodes.len(), fix)?),
            None => None,
        };
        if let Some(f) = &fix {
            // a game priced with a corrections file says so wherever its status is shown
            let note = f.fix.summary();
            eprintln!("{note}");
            if !self.realization_note.is_empty() {
                self.realization_note.push_str("; ");
            }
            self.realization_note.push_str(&note);
        }
        self.leaf = Some(Box::new(LeafState {
            net,
            slot,
            nodes,
            seats,
            corr: Vec::new(),
            refreshes: 0,
            interval: refresh_interval(REFRESH_EVERY),
            weight: refresh_weight(),
            latest: Vec::new(),
            fresh_at: None,
            aside: None,
            version: 0,
            books,
            fix,
            payout: None,
            seconds: LeafSeconds::default(),
        }));
        match self.cfg.leaf_net_icm.as_deref() {
            Some(name) => self.install_payout_net(PayoutNet::load_shipped(name)?),
            None => Ok(()),
        }
    }

    /// Correct the learned terminals for the payouts with this net from here
    /// on (a game's own net at build; tests and research). Without payouts,
    /// or with another `stack_off` than the net was trained with, nothing
    /// changes.
    pub fn install_payout_net(&mut self, net: Arc<PayoutNet>) -> Result<(), String> {
        #[derive(Hash, PartialEq, Eq)]
        struct PayoutKey {
            behind: [u64; 2],
            others: Vec<u64>,
            bounties: Option<[u64; 3]>,
            pot: u64,
            stack: u64,
            pot_type: usize,
        }

        let Some(st) = self.leaf.as_ref() else {
            return Err("the payout net corrects a leaf net, and this game has none".into());
        };
        let (stack_off, bounties_cfg) = match &self.cfg.icm {
            Some(icm) if icm.stack_off == super::icm::default_stack_off() => {
                (icm.stack_off, icm.bounties.as_ref())
            }
            _ => return Ok(()),
        };
        let mut keys: HashMap<PayoutKey, usize> = HashMap::new();
        let mut unique: Vec<(u32, [u8; 2])> = Vec::new();
        let mut leaf_slot: Vec<usize> = Vec::with_capacity(st.nodes.len());
        for (&node, &seats) in st.nodes.iter().zip(&st.seats) {
            let nd = &self.nodes[node as usize];
            let s = seats.map(usize::from);
            let b0 = self.cfg.left(s[0], nd.invested[s[0]]);
            let b1 = self.cfg.left(s[1], nd.invested[s[1]]);
            let stack = b0.min(b1);
            let mut others: Vec<u64> = (0..self.n)
                .filter(|&i| i != s[0] && i != s[1])
                .map(|i| self.cfg.left(i, nd.invested[i]))
                .filter(|&x| x > 1e-9)
                .map(f64::to_bits)
                .collect();
            others.sort_unstable();
            let bounties = bounties_cfg.map(|b| {
                let elsewhere = (0..self.n)
                    .filter(|&i| i != s[0] && i != s[1])
                    .fold(b.elsewhere, |sum, i| sum + b.seats[i]);
                [
                    b.seats[s[0]].to_bits(),
                    b.seats[s[1]].to_bits(),
                    elsewhere.to_bits(),
                ]
            });
            let key = PayoutKey {
                behind: [b0.to_bits(), b1.to_bits()],
                others,
                bounties,
                pot: nd.pot.to_bits(),
                stack: stack.to_bits(),
                pot_type: pot_type_for_raises(nd.raises),
            };
            let slot = *keys.entry(key).or_insert_with(|| {
                let idx = unique.len();
                unique.push((node, seats));
                idx
            });
            leaf_slot.push(slot);
        }
        let unique_flops: Vec<PayoutFlop> = unique
            .par_iter()
            .map(|&(node, seats)| {
                let nd = &self.nodes[node as usize];
                let seats = seats.map(usize::from);
                let icm = self
                    .export_icm(nd, &seats, true)
                    .expect("a tournament game");
                let stack = seats
                    .iter()
                    .map(|&q| self.cfg.left(q, nd.invested[q]))
                    .fold(f64::MAX, f64::min);
                net.flop(
                    &icm,
                    nd.pot,
                    stack,
                    pot_type_for_raises(nd.raises),
                    stack_off,
                )
            })
            .collect();
        let flops: Vec<PayoutFlop> = leaf_slot.into_iter().map(|i| unique_flops[i]).collect();
        if let Some(st) = self.leaf.as_mut() {
            st.payout = Some(LeafPayouts { net, flops });
        }
        Ok(())
    }

    /// Find the learned terminal each of the file's lines ends at. A line is
    /// the action labels from the root, folds included, joined as
    /// `datagen::line_key` joins a leaf's path.
    fn match_leaf_fix(
        &self,
        slot: &[u32],
        terminals: usize,
        fix: LeafFix,
    ) -> Result<LeafFixAt, String> {
        let mut line = vec![NO_SLOT; terminals];
        for (i, key) in fix.lines().enumerate() {
            let mut node = 0usize;
            for step in key.split(" | ") {
                let nd = &self.nodes[node];
                let labels = || -> Vec<String> {
                    nd.actions
                        .iter()
                        .map(|x| format!("{} {}", self.cfg.positions[nd.actor as usize], x.label))
                        .collect()
                };
                let a = (nd.kind == KIND_ACTION)
                    .then(|| labels().iter().position(|l| l == step))
                    .flatten()
                    .ok_or_else(|| {
                        let here = if nd.kind == KIND_ACTION {
                            format!("the actions there are {}", labels().join(", "))
                        } else {
                            "the hand is over before it".to_string()
                        };
                        format!(
                            "{}: line \"{key}\" is not in this game: no step \"{step}\" ({here})",
                            fix.source
                        )
                    })?;
                node = self.child(node, a);
            }
            let k = slot[node];
            if k == NO_SLOT {
                return Err(format!(
                    "{}: line \"{key}\" does not end at a heads-up flop with chips behind",
                    fix.source
                ));
            }
            line[k as usize] = i as u32;
        }
        Ok(LeafFixAt { fix, line })
    }

    /// Corrections added to the net's output at learned leaves (research;
    /// the default is the file named by env PREFLOP_LEAF_FIX, see
    /// leaf_fix.rs), or None for the net's output alone. They take effect at
    /// the next refresh or measurement. A save does not keep them: a game
    /// solved with them shows the same EVs and gap again only when it is
    /// loaded with the same corrections.
    pub fn set_leaf_fix(&mut self, fix: Option<LeafFix>) -> Result<(), String> {
        let st = self.leaf.as_ref().ok_or("the game has no learned leaves")?;
        let matched = match fix {
            Some(fix) => Some(self.match_leaf_fix(&st.slot, st.nodes.len(), fix)?),
            None => None,
        };
        let st = self.leaf.as_mut().unwrap();
        st.fix = matched;
        st.fresh_at = None;
        Ok(())
    }

    /// The corrections in use, if any.
    pub fn leaf_fix(&self) -> Option<&LeafFix> {
        self.leaf
            .as_ref()
            .and_then(|st| st.fix.as_ref())
            .map(|f| &f.fix)
    }

    /// The research settings for learned leaves (the defaults are the
    /// PREFLOP_LEAF_PIN, PREFLOP_LEAF_PIN_SUM and PREFLOP_LEAF_BLOCKING
    /// environment variables, see leaf_total.rs). They take effect at the
    /// next refresh or measurement. A save does not keep them: a game solved
    /// with them shows the same EVs and gap again only when it is loaded
    /// under the same settings.
    pub fn set_leaf_books(&mut self, books: LeafBooks) -> Result<(), String> {
        let st = self.leaf.as_mut().ok_or("the game has no learned leaves")?;
        books.check(st.net.total_rule.is_some())?;
        if st.books != books {
            st.books = books;
            st.fresh_at = None;
        }
        Ok(())
    }

    pub fn leaf_books(&self) -> Option<LeafBooks> {
        self.leaf.as_ref().map(|st| st.books)
    }

    /// Every learned terminal both players reach, with what its values add
    /// up to at the current average strategies: the net is run on them (as
    /// at a refresh, under the current settings) and the sums are taken of
    /// its output, the dealt sums included. The corrections the solve
    /// prices with are left as they are. None without a learned model.
    pub fn leaf_sums(&mut self) -> Option<Vec<LeafTerminalSums>> {
        let st = self.leaf.take()?;
        let rows = self
            .leaf_predictions(&st, true)
            .0
            .into_iter()
            .enumerate()
            .filter_map(|(k, pred)| {
                let pred = pred?;
                let nd = &self.nodes[st.nodes[k] as usize];
                Some(LeafTerminalSums {
                    node: st.nodes[k] as usize,
                    pot_type: pot_type_for_raises(nd.raises),
                    pot_bb: nd.pot,
                    weight: pred.joint,
                    known: pred.known,
                    sums: pred.sums,
                })
            })
            .collect();
        self.leaf = Some(st);
        Some(rows)
    }

    /// The learned correction for seat `p` at terminal `node`, if any.
    #[inline]
    pub(super) fn leaf_correction(&self, node: usize, p: usize) -> Option<&[f32]> {
        let at = self.leaf_correction_start(node, p)?;
        self.leaf.as_ref()?.corr.get(at..at + NUM_CLASSES)
    }

    /// Where it starts in the corrections of all terminals.
    #[inline]
    pub(super) fn leaf_correction_start(&self, node: usize, p: usize) -> Option<usize> {
        let st = self.leaf.as_ref()?;
        let k = *st.slot.get(node)?;
        if k == NO_SLOT {
            return None;
        }
        let side = if st.seats[k as usize][0] as usize == p {
            0
        } else {
            1
        };
        Some((k as usize * 2 + side) * NUM_CLASSES)
    }

    pub fn leaf_refresh_due(&self, iteration: u32) -> bool {
        self.leaf
            .as_ref()
            .is_some_and(|st| iteration > 0 && iteration.is_multiple_of(st.interval))
    }

    /// Refresh the values of both nets every `rounds` rounds from here on: a
    /// solve says so when it starts, by who runs the nets (`REFRESH_EVERY`,
    /// `REFRESH_EVERY_APART`).
    pub fn leaf_refresh_every(&mut self, rounds: u32) {
        let rounds = refresh_interval(rounds);
        if let Some(st) = self.leaf.as_mut() {
            st.interval = rounds;
        }
        if let Some(st) = self.leaf3.as_mut() {
            st.interval = rounds;
        }
    }

    /// Iterations between refreshes and the weight of the newest net output
    /// at each (None: 2/(k+1) at refresh k). Research: the defaults are
    /// PREFLOP_LEAF_REFRESH and PREFLOP_LEAF_BLEND.
    pub fn set_leaf_schedule(&mut self, interval: u32, weight: Option<f32>) {
        if let Some(st) = self.leaf.as_mut() {
            st.interval = interval.max(1);
            st.weight = weight;
        }
    }

    /// True when the average strategies have moved on since the net was last
    /// run on them (always false without a learned model).
    pub fn leaf_values_stale(&self) -> bool {
        self.leaf_values_stale_at(self.iteration)
    }

    /// `leaf_values_stale` for the strategies of `iteration` (a GPU engine
    /// can be ahead of the host's snapshot).
    pub fn leaf_values_stale_at(&self, iteration: u32) -> bool {
        self.leaf
            .as_ref()
            .is_some_and(|st| iteration > 0 && st.fresh_at != Some(iteration))
    }

    /// The net's output at the current average strategies as a corrections
    /// table (zero where a player does not reach the terminal), and how far
    /// the stored corrections are from it: the reach-weighted mean absolute
    /// difference, as a fraction of the pot.
    fn leaf_fresh_table(&self, st: &LeafState) -> (Vec<f32>, f64) {
        let mut table = vec![0f32; st.nodes.len() * 2 * NUM_CLASSES];
        let stored = st.aside.as_ref().unwrap_or(&st.corr);
        let (mut diff, mut weight) = (0f64, 0f64);
        for (k, pred) in self.leaf_predictions(st, false).0.into_iter().enumerate() {
            let Some(LeafPred {
                corr: new,
                reach,
                joint,
                ..
            }) = pred
            else {
                continue;
            };
            let at = k * 2 * NUM_CLASSES;
            for (side, reach_side) in reach.iter().enumerate() {
                for (h, &rw) in reach_side.iter().enumerate() {
                    let i = side * NUM_CLASSES + h;
                    let w = joint * rw as f64;
                    diff += w * (new[i] - stored.get(at + i).copied().unwrap_or(0.0)).abs() as f64;
                    weight += w;
                }
            }
            table[at..at + 2 * NUM_CLASSES].copy_from_slice(&new);
        }
        (table, if weight > 0.0 { diff / weight } else { 0.0 })
    }

    /// The average strategies moved without the iteration count moving (a
    /// stopped solve's last pass ends part-way, some seats swept): the net's
    /// output for this iteration no longer belongs to them, so the next
    /// measurement or settle runs the net again, and a settle the
    /// three-player net too. Does nothing without a learned model.
    pub fn leaf_mark_moved(&mut self) {
        if let Some(st) = self.leaf.as_mut() {
            st.fresh_at = None;
        }
        if let Some(st) = self.leaf3.as_mut() {
            st.fresh_at = None;
        }
    }

    /// Clear learned flop corrections when learning starts over from
    /// iteration 0 (`reset_learning`), so the fresh solve starts from
    /// balanced / check-down and never collides with the old `fresh_at` round.
    pub(crate) fn leaf_reset(&mut self) {
        if let Some(st) = self.leaf.as_mut() {
            st.corr.clear();
            st.latest.clear();
            st.aside = None;
            st.refreshes = 0;
            st.fresh_at = None;
            st.version = st.version.wrapping_add(1);
        }
        if let Some(st) = self.leaf3.as_mut() {
            st.corr.clear();
            st.refreshes = 0;
            st.fresh_at = None;
            st.version = st.version.wrapping_add(1);
        }
    }

    /// Run the net on the current average strategies if it has not been
    /// (the corrections the solve prices with are left as they are).
    fn leaf_bring_latest(&mut self) {
        if !self.leaf_values_stale() {
            return;
        }
        let Some(mut st) = self.leaf.take() else {
            return;
        };
        st.latest = self.leaf_fresh_table(&st).0;
        st.fresh_at = Some(self.iteration);
        self.leaf = Some(st);
    }

    /// Before an accuracy measurement: price with the net's output at the
    /// current average strategies until `leaf_measure_end`, instead of the
    /// blend of earlier refreshes the solve iterates on. The gap is then
    /// the gap of these strategies under the values the net gives for them,
    /// which is what a reload of this snapshot reports. A GPU engine needs
    /// `upload_leaf_corr` after this and after `leaf_measure_end`. Does
    /// nothing without a learned model.
    pub fn leaf_measure_begin(&mut self) {
        self.leaf_bring_latest();
        if let Some(st) = self.leaf.as_mut() {
            if st.aside.is_none() && !st.latest.is_empty() && st.latest != st.corr {
                st.aside = Some(std::mem::replace(&mut st.corr, st.latest.clone()));
                st.version += 1;
            }
        }
    }

    /// After the measurement: back to the corrections the solve iterates on.
    pub fn leaf_measure_end(&mut self) {
        if let Some(st) = self.leaf.as_mut() {
            if let Some(blend) = st.aside.take() {
                st.corr = blend;
                st.version += 1;
            }
        }
    }

    /// When a solve ends: leave the game priced with the net's output at
    /// its final average strategies, as a reload prices it. `force` runs
    /// the net even when the iteration has not moved (the table's rules may
    /// have changed the strategies).
    pub fn leaf_settle(&mut self, force: bool) {
        self.leaf_measure_end();
        if force {
            if let Some(st) = self.leaf.as_mut() {
                st.fresh_at = None;
            }
        }
        self.leaf_bring_latest();
        if let Some(st) = self.leaf.as_mut() {
            if !st.latest.is_empty() && st.corr != st.latest {
                st.corr = st.latest.clone();
                st.version += 1;
            }
        }
        self.leaf3_settle(force);
    }

    /// Best-response gaps and EVs measured as a solve reports them (see
    /// `leaf_measure_begin`), and how far the corrections the solve iterates
    /// on are from the net's output at the current strategies (reach-weighted
    /// mean absolute difference, fraction of the pot). The solve's state is
    /// left as it was. None without a learned model. For research
    /// (examples/leaf_settle.rs) and tests.
    pub fn consistent_gaps_and_evs(&mut self) -> Option<(Vec<f64>, Vec<f64>, f64)> {
        let mut st = self.leaf.take()?;
        let (table, drift) = self.leaf_fresh_table(&st);
        st.latest = table;
        st.fresh_at = Some(self.iteration);
        self.leaf = Some(st);
        self.leaf_measure_begin();
        let (gaps, evs) = self.gaps_and_evs();
        self.leaf_measure_end();
        Some((gaps, evs, drift))
    }

    /// Learned terminals: node indices, (oop, ip) seats and the current
    /// corrections (empty before the first refresh). For the GPU engine.
    pub fn leaf_terminals(&self) -> Option<LeafTerminals<'_>> {
        self.leaf
            .as_ref()
            .map(|st| (st.nodes.as_slice(), st.seats.as_slice(), st.corr.as_slice()))
    }

    /// Where the time of the last refresh went (all zero before the first).
    pub fn leaf_seconds(&self) -> Option<LeafSeconds> {
        self.leaf.as_ref().map(|st| st.seconds)
    }

    /// Number of refreshes so far.
    pub fn leaf_refreshes(&self) -> u32 {
        self.leaf.as_ref().map_or(0, |st| st.refreshes)
    }

    /// Changes whenever the corrections do (the GPU engine re-uploads then).
    pub fn leaf_version(&self) -> u32 {
        self.leaf.as_ref().map_or(0, |st| st.version)
    }

    /// True when the standard on-device Leafnet refresh path covers this game's
    /// settings (no research pin/blocking rules and no external correction file).
    #[cfg(any(feature = "card", all(feature = "metal", target_os = "macos")))]
    pub(crate) fn leaf_can_run_on_gpu(&self) -> bool {
        self.leaf.as_ref().is_some_and(|st| {
            !st.nodes.is_empty() && st.books == LeafBooks::default() && st.fix.is_none()
        })
    }

    #[cfg(any(feature = "card", all(feature = "metal", target_os = "macos")))]
    pub(crate) fn leaf_net_arc(&self) -> Option<&Arc<LeafNet>> {
        self.leaf.as_ref().map(|st| &st.net)
    }

    /// The payout net of this game and its flops (leaf_icm.rs).
    #[cfg(any(feature = "card", all(feature = "metal", target_os = "macos")))]
    pub(crate) fn leaf_payout_net(&self) -> Option<&LeafPayouts> {
        self.leaf.as_ref()?.payout.as_ref()
    }

    /// `(replace, weight)` for the next scheduled refresh, matching
    /// `refresh_leaf_values`.
    #[cfg(feature = "card")]
    pub(crate) fn leaf_refresh_params(&self) -> Option<(bool, f32)> {
        let st = self.leaf.as_ref()?;
        let first = st.refreshes == 0 && st.corr.is_empty();
        let w = st.weight.unwrap_or(2.0 / (st.refreshes as f32 + 2.0));
        let replace = first || w >= 1.0;
        Some((replace, w))
    }

    /// Record metadata for a scheduled refresh computed directly on the GPU
    /// (without downloading `d_leaf_corr` until the next host snapshot).
    #[cfg(feature = "card")]
    pub(crate) fn leaf_record_gpu_refresh(&mut self, iteration: u32) {
        if let Some(st) = self.leaf.as_mut() {
            st.aside = None;
            st.refreshes += 1;
            st.version += 1;
            st.fresh_at = Some(iteration);
        }
    }

    /// Populate host `LeafState` corrections downloaded from the GPU.
    #[cfg(feature = "card")]
    pub(crate) fn leaf_apply_gpu_snapshot(
        &mut self,
        corr: Vec<f32>,
        latest_matches_corr: bool,
        fresh_at: Option<u32>,
    ) {
        if let Some(st) = self.leaf.as_mut() {
            st.aside = None;
            if latest_matches_corr {
                st.latest = corr.clone();
                st.fresh_at = fresh_at;
            } else {
                // Host doesn't hold the unblended latest table; clear fresh_at
                // so a CPU fallback recomputes it if needed.
                st.fresh_at = None;
            }
            st.corr = corr;
        }
    }

    /// The net's output for the average strategies of `iteration`, which a
    /// Mac's GPU ran it on (metal/preflop/nets.rs), as `leaf_bring_latest`
    /// leaves it.
    #[cfg(all(feature = "metal", target_os = "macos"))]
    pub(crate) fn leaf_take_latest(&mut self, latest: Vec<f32>, iteration: u32) {
        if let Some(st) = self.leaf.as_mut() {
            st.latest = latest;
            st.fresh_at = Some(iteration);
        }
    }

    /// A scheduled refresh with that output, as `refresh_leaf_values` makes one
    /// with its own. `reached`: the terminals that both players reach, for a
    /// blend leaves the others as they are.
    #[cfg(all(feature = "metal", target_os = "macos"))]
    pub(crate) fn leaf_take_refresh(&mut self, latest: Vec<f32>, iteration: u32, reached: &[bool]) {
        self.leaf_measure_end();
        self.leaf_take_latest(latest, iteration);
        let Some(st) = self.leaf.as_mut() else {
            return;
        };
        let w = st.weight.unwrap_or(2.0 / (st.refreshes as f32 + 2.0));
        if st.corr.is_empty() || w >= 1.0 {
            st.corr = st.latest.clone();
        } else {
            const EACH: usize = 2 * NUM_CLASSES;
            let blocks = st.corr.chunks_mut(EACH).zip(st.latest.chunks(EACH));
            for ((block, new), _) in blocks.zip(reached).filter(|(_, reached)| **reached) {
                for (c, n) in block.iter_mut().zip(new) {
                    *c = (1.0 - w) * *c + w * n;
                }
            }
        }
        st.refreshes += 1;
        st.version += 1;
    }

    /// Static per-leaf metadata for GPU feature construction:
    /// `(meta_10_per_leaf, room_per_leaf, rake_scale_per_leaf)`.
    #[cfg(any(feature = "card", all(feature = "metal", target_os = "macos")))]
    pub(crate) fn leaf_static_metadata(&self) -> Option<(Vec<f32>, Vec<f32>, Vec<f32>)> {
        let st = self.leaf.as_ref()?;
        let n = st.nodes.len();
        let mut meta = Vec::with_capacity(n * 10);
        let mut room = Vec::with_capacity(n);
        let mut rake_scale = Vec::with_capacity(n);
        let rake_frac = self.cfg.rake_pct / 100.0;
        let raked = if rake_frac > 0.0 { 1.0f32 } else { 0.0f32 };
        for (k, &node) in st.nodes.iter().enumerate() {
            let nd = &self.nodes[node as usize];
            let seats = st.seats[k];
            let stack = seats
                .iter()
                .map(|&q| self.cfg.left(q as usize, nd.invested[q as usize]))
                .fold(f64::MAX, f64::min);
            let pot = self.felt_pot(nd);
            let pot_type = pot_type_for_raises(nd.raises);
            meta.extend_from_slice(&[
                pot.ln() as f32,
                stack.ln() as f32,
                (stack / pot).ln() as f32,
                (10.0 * rake_frac) as f32,
                (self.cfg.rake_cap / pot) as f32,
                raked,
            ]);
            for t in 0..super::leafnet::POT_TYPES.len() {
                meta.push(if t == pot_type { 1.0 } else { 0.0 });
            }
            room.push((stack / pot) as f32);
            rake_scale.push(((nd.pot - self.rake_of(nd.pot)) / nd.pot) as f32);
        }
        Some((meta, room, rake_scale))
    }

    /// A scheduled refresh: run the net on the current average strategies
    /// and blend its output into the corrections the solve prices with.
    pub fn refresh_leaf_values(&mut self) -> Option<LeafRefresh> {
        self.leaf_measure_end();
        let mut st = self.leaf.take()?;
        let (fresh, mut seconds) = self.leaf_predictions(&st, false);
        let blending = Instant::now();
        let n = st.nodes.len() * 2 * NUM_CLASSES;
        let first = st.corr.is_empty();
        let mut stats = LeafRefresh {
            terminals: st.nodes.len(),
            ..Default::default()
        };
        let w = st.weight.unwrap_or(2.0 / (st.refreshes as f32 + 2.0));
        let replace = first || w >= 1.0;
        if replace {
            // The corrections then depend on the current average strategies
            // alone; a terminal that a player does not reach is plain balanced.
            st.corr = vec![0f32; n];
        }
        let mut latest = vec![0f32; n];
        let (mut weighted, mut weight) = (0f64, 0f64);
        let (mut excess, mut excess_w) = (0f64, 0f64);
        let (mut surplus, mut surplus_w) = (0f64, 0f64);
        for (k, pred) in fresh.into_iter().enumerate() {
            let Some(LeafPred {
                corr: new,
                reach,
                joint,
                sums,
                fixed,
                ..
            }) = pred
            else {
                continue;
            };
            stats.priced += 1;
            stats.fixed += fixed as usize;
            stats.pinned += sums.pinned as usize;
            if let Some(fair) = sums.fair {
                stats.known += 1;
                surplus += joint * (sums.booked - fair);
                surplus_w += joint;
            }
            latest[k * 2 * NUM_CLASSES..(k + 1) * 2 * NUM_CLASSES].copy_from_slice(&new);
            let block = &mut st.corr[k * 2 * NUM_CLASSES..(k + 1) * 2 * NUM_CLASSES];
            for (c, n) in block.iter_mut().zip(&new) {
                *c = if replace { *n } else { (1.0 - w) * *c + w * n };
                stats.max_abs = stats.max_abs.max(c.abs() as f64);
            }
            let mut added = 0f64;
            for side in 0..2 {
                for h in 0..NUM_CLASSES {
                    let w = reach[side][h] as f64;
                    weighted += joint * w * block[side * NUM_CLASSES + h].abs() as f64;
                    weight += joint * w;
                    added += w * block[side * NUM_CLASSES + h] as f64;
                }
            }
            excess += joint * added;
            excess_w += joint;
        }
        stats.mean_abs = if weight > 0.0 { weighted / weight } else { 0.0 };
        stats.mean_excess = if excess_w > 0.0 {
            excess / excess_w
        } else {
            0.0
        };
        stats.surplus = if surplus_w > 0.0 {
            surplus / surplus_w
        } else {
            0.0
        };
        seconds.blend = blending.elapsed().as_secs_f64();
        st.seconds = seconds;
        st.refreshes += 1;
        st.version += 1;
        st.latest = latest;
        st.fresh_at = Some(self.iteration);
        self.leaf = Some(st);
        Some(stats)
    }

    /// Net corrections per learned terminal (None where a player never gets
    /// there), with both seats' normalized reaches and the product of their
    /// reach masses, for weighting. `measure` asks for the dealt sums of
    /// every terminal (leaf_total.rs), needed or not. Runs with
    /// `self.leaf` taken, so terminal_value prices plain balanced.
    fn leaf_predictions(
        &self,
        st: &LeafState,
        measure: bool,
    ) -> (Vec<Option<LeafPred>>, LeafSeconds) {
        let mut seconds = LeafSeconds::default();
        let mut clock = Instant::now();
        // the seconds since the last call, for one step of the work
        let mut lap = move || {
            let now = Instant::now();
            let took = (now - clock).as_secs_f64();
            clock = now;
            took
        };
        // reaches of both seats at every learned terminal, under the average strategies
        let mut at: Vec<Option<[Vec<f32>; 2]>> = vec![None; st.nodes.len()];
        self.average_reaches(&st.nodes, |k, reaches| {
            at[k] = Some(st.seats[k].map(|q| reaches[q as usize].clone()));
        });
        seconds.walk = lap();
        // inputs of every reached terminal
        struct Leaf {
            k: usize,
            x: Vec<f32>,
            balanced: Vec<f32>,
            shift: Option<Vec<f32>>,
            room: f32,
            norm: [Vec<f32>; 2],
            joint: f64,
            invested: [f64; 2],
            known: LeafTotal,
            pot_type: usize,
        }
        let leaves: Vec<Leaf> = at
            .into_par_iter()
            .enumerate()
            .filter_map(|(k, pair)| {
                let pair = pair?;
                let node = st.nodes[k] as usize;
                let nd = &self.nodes[node];
                let mass = [pair[0].iter().sum::<f32>(), pair[1].iter().sum::<f32>()];
                if !(mass[0] > 1e-12 && mass[1] > 1e-12) {
                    return None;
                }
                let mut norm: Vec<Vec<f32>> = (0..self.n)
                    .map(|_| (0..NUM_CLASSES).map(class_prob).collect())
                    .collect();
                let seats = st.seats[k];
                for side in 0..2 {
                    norm[seats[side] as usize] =
                        pair[side].iter().map(|v| v / mass[side]).collect();
                }
                let balanced = self.leaf_balanced(node, seats, &norm);
                let shift = self.leaf_blocker_shift(node, seats, &norm, &balanced);
                let range = seats.map(|q| {
                    (0..NUM_CLASSES)
                        .map(|h| norm[q as usize][h] / class_prob(h))
                        .collect::<Vec<f32>>()
                });
                let stack = seats
                    .iter()
                    .map(|&q| self.cfg.left(q as usize, nd.invested[q as usize]))
                    .fold(f64::MAX, f64::min);
                let pot = self.felt_pot(nd);
                let spot = LeafSpot {
                    range: [&range[0], &range[1]],
                    balanced: [&balanced[0], &balanced[1]],
                    pot_bb: pot,
                    stack_bb: stack,
                    rake_frac: self.cfg.rake_pct / 100.0,
                    rake_cap_bb: self.cfg.rake_cap,
                    pot_type: pot_type_for_raises(nd.raises),
                };
                let x = LeafNet::features(&spot);
                let known = leaf_total(
                    st.net.total_rule.as_ref(),
                    spot.pot_bb,
                    spot.stack_bb,
                    spot.rake_frac,
                    spot.rake_cap_bb,
                    spot.pot_type,
                );
                let pot_type = spot.pot_type;
                let invested = seats.map(|q| nd.invested[q as usize] / pot);
                let [b0, b1] = balanced;
                let balanced: Vec<f32> = b0.into_iter().chain(b1).collect();
                let norm = [
                    std::mem::take(&mut norm[seats[0] as usize]),
                    std::mem::take(&mut norm[seats[1] as usize]),
                ];
                Some(Leaf {
                    k,
                    x,
                    balanced,
                    shift,
                    room: (stack / pot) as f32,
                    norm,
                    joint: mass[0] as f64 * mass[1] as f64,
                    invested,
                    known,
                    pot_type,
                })
            })
            .collect();
        seconds.inputs = lap();
        let corrs: Vec<Vec<f32>> = leaves
            .par_chunks(AT_ONCE)
            .flat_map_iter(|chunk| {
                let xs: Vec<f32> = chunk.iter().flat_map(|l| l.x.iter().cloned()).collect();
                let out = st.net.residual_batch(&xs);
                out.as_chunks::<{ 2 * NUM_CLASSES }>()
                    .0
                    .iter()
                    .map(|c| c.to_vec())
                    .collect::<Vec<_>>()
            })
            .collect();
        seconds.net = lap();
        let mut result: Vec<Option<LeafPred>> = (0..st.nodes.len()).map(|_| None).collect();
        let booked: Vec<(usize, LeafPred)> = leaves
            .into_par_iter()
            .zip(corrs)
            .map(|(leaf, mut corr)| {
                // corrections from a file, when there are any, on top of the net's output
                let fixed = st.fix.as_ref().is_some_and(|f| {
                    let line = Some(f.line[leaf.k])
                        .filter(|&i| i != NO_SLOT)
                        .map(|i| i as usize);
                    f.fix.add(leaf.pot_type, line, &mut corr)
                });
                // A class can lose at most what is behind and win at most the pot
                // plus what is behind: keep balanced + correction in that band.
                for (c, &b) in corr.iter_mut().zip(&leaf.balanced) {
                    *c = if c.is_finite() {
                        c.clamp(-leaf.room - b, 1.0 + leaf.room - b)
                    } else {
                        0.0
                    };
                }
                // the pin and the blocking, when they are on; the leaf's sums either way
                let sums = book_leaf(
                    st.books,
                    measure,
                    &mut corr,
                    &leaf.balanced,
                    [&leaf.norm[0], &leaf.norm[1]],
                    leaf.room,
                    leaf.invested,
                    leaf.known,
                );
                // what the payouts change, as a share of the pot (leaf_icm.rs)
                if let Some(p) = &st.payout {
                    let share: Vec<f32> = corr
                        .iter()
                        .zip(&leaf.balanced)
                        .map(|(c, b)| c + b)
                        .collect();
                    let range = [
                        &leaf.x[..NUM_CLASSES],
                        &leaf.x[NUM_CLASSES..2 * NUM_CLASSES],
                    ];
                    let more = p.net.correction(&p.flops[leaf.k], range, &share);
                    for (c, d) in corr.iter_mut().zip(more) {
                        *c += d;
                    }
                }
                // with blockers on, count the correction from the plain share (leaf_blocker_shift)
                if let Some(shift) = &leaf.shift {
                    for (c, d) in corr.iter_mut().zip(shift) {
                        *c += d;
                    }
                }
                (
                    leaf.k,
                    LeafPred {
                        corr,
                        reach: leaf.norm,
                        joint: leaf.joint,
                        known: leaf.known,
                        sums,
                        fixed,
                    },
                )
            })
            .collect();
        for (k, pred) in booked {
            result[k] = Some(pred);
        }
        seconds.book = lap();
        (result, seconds)
    }

    /// The net's balanced input at a learned terminal: each class's share of
    /// the pot (after rake) under the balanced model, out of position first,
    /// for reaches normalized to a mass of 1. This is the plain share the
    /// net was trained on (`hu_leaf_values`), without blockers: the blocker
    /// pricing would hand back each class's value times its own chance of
    /// meeting the opponent's range, which is not 1 and bends the input.
    /// Runs with `self.leaf` taken, so nothing learned is in it.
    fn leaf_balanced(&self, node: usize, seats: [u8; 2], norm: &[Vec<f32>]) -> [Vec<f32>; 2] {
        let nd = &self.nodes[node];
        seats.map(|q| {
            let seat = q as usize;
            let mut v = [0f32; NUM_CLASSES];
            self.plain_terminal_value(node, seat, norm, &mut v);
            let inv = nd.invested[seat];
            v.iter()
                .map(|&x| ((x as f64 + inv) / nd.pot) as f32)
                .collect()
        })
    }

    /// With blockers on: for each class, the plain pot share (`balanced`)
    /// less the share the blocker pricing uses at this terminal, the one
    /// against the opponent's range once the class holds its two cards. Out
    /// of position 169, then in position 169; None without blockers.
    ///
    /// The net's correction is what an exact flop solve pays a class above
    /// its plain share, and an exact solve already deals around the class's
    /// own cards. Added to the conditioned share as it is, the correction
    /// would count those cards twice. The terminal pricing (CPU and GPU)
    /// keeps the conditioned share, so the difference goes into the
    /// corrections here, at the same ranges the net is run on: the terminal
    /// then pays plain share + correction, times the class's own chance of
    /// meeting the opponent's range.
    fn leaf_blocker_shift(
        &self,
        node: usize,
        seats: [u8; 2],
        norm: &[Vec<f32>],
        balanced: &[Vec<f32>; 2],
    ) -> Option<Vec<f32>> {
        if !self.cfg.card_removal {
            return None;
        }
        let nd = &self.nodes[node];
        let mut shift = vec![0f32; 2 * NUM_CLASSES];
        for side in 0..2 {
            let seat = seats[side] as usize;
            // the blocker pricing in chips: chance x (pot x conditioned share - invested).
            // With tournament payouts too: they turn the share into prize money afterwards.
            let mut v = [0f32; NUM_CLASSES];
            self.chip_terminal_value(node, seat, norm, &mut v);
            // every other seat's reach has a mass of 1, so the chance is the opponent's conditioned mass
            let mut chance = [0f64; NUM_CLASSES];
            super::removal::conditioned_mass(&norm[seats[1 - side] as usize], &mut chance);
            let inv = nd.invested[seat];
            for h in 0..NUM_CLASSES {
                if chance[h] > 1e-9 {
                    let conditioned = (v[h] as f64 / chance[h] + inv) / nd.pot;
                    shift[side * NUM_CLASSES + h] = (balanced[side][h] as f64 - conditioned) as f32;
                }
            }
        }
        Some(shift)
    }

    /// Hands `found` the seats' reaches under the average strategies at each
    /// of the terminals `wanted`, with its place in there. Those behind a
    /// decision its player never gets to are left out.
    ///
    /// `wanted` is in the order of the nodes, and what is below a decision is
    /// numbered child after child: only the lines that lead to one of `wanted`
    /// are walked, a small part of a big game.
    pub(super) fn average_reaches(
        &self,
        wanted: &[u32],
        mut found: impl FnMut(usize, &[Vec<f32>]),
    ) {
        assert!(wanted.is_sorted(), "the terminals are out of order");
        self.walk_to(0, wanted, 0, &mut self.root_reaches(), &mut found);
    }

    /// `wanted` lies at or below `node`; the first of it is number `first`.
    fn walk_to(
        &self,
        node: usize,
        wanted: &[u32],
        first: usize,
        reaches: &mut [Vec<f32>],
        found: &mut dyn FnMut(usize, &[Vec<f32>]),
    ) {
        let nd = &self.nodes[node];
        if nd.kind != KIND_ACTION {
            assert_eq!(wanted, [node as u32], "a terminal of this line");
            return found(first, reaches);
        }
        let actor = nd.actor as usize;
        if reaches[actor].iter().all(|&v| v <= 0.0) {
            return; // nothing below is reached
        }
        let sigma = self.average_strategy(node);
        let saved = reaches[actor].clone();
        let mut done = 0;
        for a in 0..nd.actions.len() {
            let next = (a + 1 < nd.actions.len()).then(|| self.child(node, a + 1) as u32);
            let to = next.map_or(wanted.len(), |next| wanted.partition_point(|&w| w < next));
            if to > done {
                for h in 0..NUM_CLASSES {
                    reaches[actor][h] = saved[h] * sigma[a * NUM_CLASSES + h];
                }
                let below = &wanted[done..to];
                self.walk_to(self.child(node, a), below, first + done, reaches, found);
            }
            done = to;
        }
        reaches[actor] = saved;
    }
}

/// A heads-up flop leaf of a solved game, as the learned model sees it.
#[derive(Debug, Clone, serde::Serialize)]
pub struct FlopLeaf {
    pub node: usize,
    /// Action labels from the root, e.g. "UTG Raise 2.5", "BB Call 2.5".
    pub path: Vec<String>,
    /// Out of position first.
    pub positions: [String; 2],
    pub pot_bb: f64,
    pub stack_bb: f64,
    pub raises: u8,
    /// Per-class frequencies (largest 1), out of position first.
    pub range: [Vec<f32>; 2],
    /// Chance the hand follows this line: every seat's reach mass multiplied,
    /// folded seats included (a line that needs an unlikely fold is unlikely).
    pub reach: f64,
}

impl PreflopSolver {
    /// Every heads-up flop leaf with chips behind and no side pots (the ones
    /// "leafnet" corrects), with both ranges under the average strategies.
    pub fn hu_flop_leaves(&self) -> Vec<FlopLeaf> {
        let order = self.postflop_order();
        let mut out = Vec::new();
        let mut reaches = self.root_reaches();
        let mut path = Vec::new();
        self.flop_leaf_walk(0, &mut reaches, &mut path, &order, &mut out);
        out
    }

    fn flop_leaf_walk(
        &self,
        node: usize,
        reaches: &mut [Vec<f32>],
        path: &mut Vec<String>,
        order: &[usize],
        out: &mut Vec<FlopLeaf>,
    ) {
        let nd = &self.nodes[node];
        if nd.kind != KIND_ACTION {
            if nd.kind != KIND_POT_SHARE || nd.live.count_ones() != 2 || !nd.side_pots.is_empty() {
                return;
            }
            let live: Vec<usize> = order
                .iter()
                .cloned()
                .filter(|&q| nd.live & (1 << q) != 0)
                .collect();
            let stack = live
                .iter()
                .map(|&q| self.cfg.left(q, nd.invested[q]))
                .fold(f64::MAX, f64::min);
            let mass = [
                reaches[live[0]].iter().sum::<f32>(),
                reaches[live[1]].iter().sum::<f32>(),
            ];
            if (stack / nd.pot).partial_cmp(&1e-9) != Some(Ordering::Greater)
                || mass[0].partial_cmp(&1e-12) != Some(Ordering::Greater)
                || mass[1].partial_cmp(&1e-12) != Some(Ordering::Greater)
            {
                return;
            }
            let range = [0, 1].map(|side| {
                let f: Vec<f32> = (0..NUM_CLASSES)
                    .map(|h| reaches[live[side]][h] / class_prob(h))
                    .collect();
                let max = f.iter().cloned().fold(0f32, f32::max);
                f.iter().map(|v| v / max).collect::<Vec<f32>>()
            });
            out.push(FlopLeaf {
                node,
                path: path.clone(),
                positions: [0, 1].map(|side| self.cfg.positions[live[side]].clone()),
                pot_bb: nd.pot,
                stack_bb: stack,
                raises: nd.raises,
                range,
                reach: reaches
                    .iter()
                    .map(|r| r.iter().sum::<f32>() as f64)
                    .product(),
            });
            return;
        }
        let actor = nd.actor as usize;
        if reaches[actor].iter().all(|&v| v <= 0.0) {
            return;
        }
        let sigma = self.average_strategy(node);
        let saved = reaches[actor].clone();
        for a in 0..nd.actions.len() {
            for h in 0..NUM_CLASSES {
                reaches[actor][h] = saved[h] * sigma[a * NUM_CLASSES + h];
            }
            path.push(format!(
                "{} {}",
                self.cfg.positions[actor], nd.actions[a].label
            ));
            self.flop_leaf_walk(self.child(node, a), reaches, path, order, out);
            path.pop();
        }
        reaches[actor] = saved;
    }
}

/// A three-player flop leaf of a solved game, as the three-player leaf net
/// (tools/leafnet3) sees it.
#[derive(Debug, Clone, serde::Serialize)]
pub struct FlopLeaf3 {
    pub node: usize,
    /// Action labels from the root, e.g. "BTN Raise 2.5", "SB Call 2.5".
    pub path: Vec<String>,
    /// In flop action order: the first to act first.
    pub positions: [String; 3],
    pub pot_bb: f64,
    /// The least any of the three has behind.
    pub stack_bb: f64,
    pub raises: u8,
    /// Per-class frequencies (largest 1), in flop action order.
    pub range: [Vec<f32>; 3],
    /// Chance the hand follows this line (see [`FlopLeaf::reach`]).
    pub reach: f64,
}

impl PreflopSolver {
    /// Every flop leaf that three players see with chips behind and no side
    /// pots, with the three ranges under the average strategies.
    pub fn three_way_flop_leaves(&self) -> Vec<FlopLeaf3> {
        let order = self.postflop_order();
        let mut out = Vec::new();
        let mut reaches = self.root_reaches();
        let mut path = Vec::new();
        self.flop_leaf_walk3(0, &mut reaches, &mut path, &order, &mut out);
        out
    }

    fn flop_leaf_walk3(
        &self,
        node: usize,
        reaches: &mut [Vec<f32>],
        path: &mut Vec<String>,
        order: &[usize],
        out: &mut Vec<FlopLeaf3>,
    ) {
        let nd = &self.nodes[node];
        if nd.kind != KIND_ACTION {
            if nd.kind != KIND_POT_SHARE || nd.live.count_ones() != 3 || !nd.side_pots.is_empty() {
                return;
            }
            let live: Vec<usize> = order
                .iter()
                .cloned()
                .filter(|&q| nd.live & (1 << q) != 0)
                .collect();
            let stack = live
                .iter()
                .map(|&q| self.cfg.left(q, nd.invested[q]))
                .fold(f64::MAX, f64::min);
            let reached = live.iter().all(|&q| {
                reaches[q].iter().sum::<f32>().partial_cmp(&1e-12) == Some(Ordering::Greater)
            });
            if (stack / nd.pot).partial_cmp(&1e-9) != Some(Ordering::Greater) || !reached {
                return;
            }
            let range = [0, 1, 2].map(|side| {
                let f: Vec<f32> = (0..NUM_CLASSES)
                    .map(|h| reaches[live[side]][h] / class_prob(h))
                    .collect();
                let max = f.iter().cloned().fold(0f32, f32::max);
                f.iter().map(|v| v / max).collect::<Vec<f32>>()
            });
            out.push(FlopLeaf3 {
                node,
                path: path.clone(),
                positions: [0, 1, 2].map(|side| self.cfg.positions[live[side]].clone()),
                pot_bb: nd.pot,
                stack_bb: stack,
                raises: nd.raises,
                range,
                reach: reaches
                    .iter()
                    .map(|r| r.iter().sum::<f32>() as f64)
                    .product(),
            });
            return;
        }
        let actor = nd.actor as usize;
        if reaches[actor].iter().all(|&v| v <= 0.0) {
            return;
        }
        let sigma = self.average_strategy(node);
        let saved = reaches[actor].clone();
        for a in 0..nd.actions.len() {
            for h in 0..NUM_CLASSES {
                reaches[actor][h] = saved[h] * sigma[a * NUM_CLASSES + h];
            }
            path.push(format!(
                "{} {}",
                self.cfg.positions[actor], nd.actions[a].label
            ));
            self.flop_leaf_walk3(self.child(node, a), reaches, path, order, out);
            path.pop();
        }
        reaches[actor] = saved;
    }
}

impl PreflopSolver {
    /// The heads-up flop at the end of `path` as a situation the app may
    /// share with the public pool (`crate::share`), or why it may not be.
    /// Only a plain solve of this game counts: the dataset holds ranges a
    /// GTOpen solve produced, so a game with a player model, a frozen seat,
    /// a lock (or one taken off and not solved without since) or a seat that
    /// may not raise, cold call or limp where others may is refused (its
    /// ranges are partly somebody's own input), and so are tournament payouts
    /// and side games (their flop values are not chips alone) and a game
    /// solved for too few rounds to mean anything.
    pub fn share_situation(&self, path: &[usize]) -> Result<crate::share::Situation, String> {
        use crate::share::{class_weights, Situation, Table, MIN_ROUNDS};
        if !self.is_plain_solve() {
            return Err("the game has a player model, a hero or a lock".into());
        }
        if !self.cfg.call_only_seats.is_empty() {
            return Err("a seat of the game may not raise".into());
        }
        if !self.cfg.no_cold_call_seats.is_empty() {
            return Err("a seat of the game may not cold call".into());
        }
        if !self.cfg.no_limp_seats.is_empty() {
            return Err("only some seats of the game may limp".into());
        }
        if self.cfg.icm.is_some() {
            return Err("the game pays tournament prizes".into());
        }
        if self.cfg.side_game.is_some() {
            return Err("the game has a side game".into());
        }
        if self.iteration < MIN_ROUNDS {
            return Err(format!("the game was solved for under {MIN_ROUNDS} rounds"));
        }
        let (node, _) = self.walk(path)?;
        let nd = &self.nodes[node];
        if nd.kind != KIND_POT_SHARE || nd.live.count_ones() != 2 || !nd.side_pots.is_empty() {
            return Err("not a flop with two players and one pot".into());
        }
        // the very text the Lab hands to the postflop solver, read back the way a spot reads it
        let ex = self.export_spot(path)?;
        if !(ex.eff_stack_bb > 1e-9 && ex.pot_bb > 1e-9) {
            return Err("nothing is left to bet".into());
        }
        let classes = |text: &str| -> Result<Vec<f32>, String> {
            class_weights(&crate::range::Range::parse(text)?)
                .filter(|w| w.iter().any(|&x| x > 0.0))
                .ok_or_else(|| "a range is empty".to_string())
        };
        Ok(Situation {
            range: [classes(&ex.range_oop)?, classes(&ex.range_ip)?],
            pot_bb: ex.pot_bb,
            stack_bb: ex.eff_stack_bb,
            rake_pct: self.cfg.rake_pct / 100.0,
            rake_cap_bb: self.cfg.rake_cap,
            pot_type: super::leafnet::POT_TYPES[nd.raises.min(3) as usize].to_string(),
            seats: [ex.oop_pos, ex.ip_pos],
            table: Table {
                players: self.n as u8,
                stack_bb: self.cfg.max_stack(),
                ante_bb: self.cfg.ante_total(),
                straddle: self.cfg.has_straddle(),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preflop::{equity::EquityTable, leafnet::constant_net, PreflopConfig};

    fn table() -> Arc<EquityTable> {
        static T: std::sync::OnceLock<Arc<EquityTable>> = std::sync::OnceLock::new();
        T.get_or_init(|| Arc::new(EquityTable::build(300))).clone()
    }

    fn game(realization: &str, n: usize) -> PreflopSolver {
        let mut posts = vec![0.0; n];
        posts[n - 2] = 0.5;
        posts[n - 1] = 1.0;
        let cfg: PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions": (0..n).map(|p| format!("P{p}")).collect::<Vec<_>>(), "stack": 30.0,
            "posts": posts, "limp": true, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3,
            "add_allin": true, "rake_pct": 5.0, "rake_cap": 2.0, "realization": realization,
        })).unwrap();
        PreflopSolver::new(cfg, table()).unwrap()
    }

    /// A lock shapes the ranges until the game was solved without it.
    #[test]
    fn a_lock_taken_off_is_shared_only_after_a_solve_without_it() {
        use crate::share::MIN_ROUNDS;
        let mut s = game("raw", 3);
        (0..MIN_ROUNDS).for_each(|_| s.iterate());
        // the button raises, the big blind calls
        let mut path = Vec::new();
        for kind in ["raise", "fold", "call"] {
            let (node, _) = s.walk(&path).unwrap();
            let actions = &s.nodes[node].actions;
            path.push(actions.iter().position(|a| a.kind == kind).unwrap());
        }
        assert!(s.share_situation(&path).is_ok());
        s.lock_point(&[], None).unwrap();
        assert!(s.share_situation(&path).is_err());
        (0..MIN_ROUNDS).for_each(|_| s.iterate());
        s.unlock_point(&[]).unwrap();
        assert!(s.share_situation(&path).is_err(), "solved around the lock");
        s.restart_after_locks();
        while s.iteration < MIN_ROUNDS {
            assert!(s.share_situation(&path).is_err());
            s.iterate();
        }
        assert!(s.share_situation(&path).is_ok());
    }

    /// Every reach at every terminal, with a walk of the whole game.
    fn reaches_everywhere(
        s: &PreflopSolver,
        node: usize,
        reaches: Vec<Vec<f32>>,
        out: &mut Vec<(u32, Vec<Vec<f32>>)>,
    ) {
        let nd = &s.nodes[node];
        if nd.kind != KIND_ACTION {
            return out.push((node as u32, reaches));
        }
        let sigma = s.average_strategy(node);
        for (a, sigma) in sigma.as_chunks::<NUM_CLASSES>().0.iter().enumerate() {
            let mut below = reaches.clone();
            let actor = below[nd.actor as usize].iter_mut();
            actor.zip(sigma).for_each(|(r, s)| *r *= s);
            reaches_everywhere(s, s.child(node, a), below, out);
        }
    }

    #[test]
    fn the_lines_to_some_terminals_give_the_reaches_of_the_whole_walk() {
        let mut s = game("balanced", 4);
        for _ in 0..30 {
            s.iterate();
        }
        let mut all = Vec::new();
        reaches_everywhere(&s, 0, s.root_reaches(), &mut all);
        assert!(all.len() > 100, "{}", all.len());
        for (first, step) in [(0, 1), (2, 3), (5, 17), (all.len() - 1, 1), (all.len(), 1)] {
            let wanted: Vec<_> = all[first..].iter().step_by(step).collect();
            let nodes: Vec<u32> = wanted.iter().map(|w| w.0).collect();
            let mut found = vec![None; nodes.len()];
            s.average_reaches(&nodes, |k, r| {
                assert!(found[k].replace(r.to_vec()).is_none(), "{k} twice");
            });
            for (found, (node, want)) in found.into_iter().zip(wanted) {
                match found {
                    Some(found) => assert_eq!(&found, want, "terminal {node}"),
                    None => assert!(want.iter().any(|r| r.iter().all(|&x| x == 0.0))),
                }
            }
        }
    }

    /// `game` with blockers (card removal) on.
    fn blockers_game(realization: &str, n: usize) -> PreflopSolver {
        let mut cfg = game(realization, n).cfg.clone();
        cfg.card_removal = true;
        PreflopSolver::new(cfg, table()).unwrap()
    }

    /// Two ranges that block each other unevenly: out of position mostly
    /// big cards, in position everything a little. As reaches with a mass of 1.
    fn uneven_reaches() -> [Vec<f32>; 2] {
        [0, 1].map(|side| {
            let w: Vec<f32> = (0..NUM_CLASSES)
                .map(|h| {
                    let (hi, lo, _) = crate::preflop::equity::class_parts(h);
                    let big = hi >= 10 && lo >= 8;
                    class_prob(h)
                        * if side == 0 {
                            if big {
                                1.0
                            } else {
                                0.05
                            }
                        } else {
                            0.3 + 0.7 * ((h * 5) % 7) as f32 / 6.0
                        }
                })
                .collect();
            let mass: f32 = w.iter().sum();
            w.iter().map(|v| v / mass).collect()
        })
    }

    /// The net was trained on the plain pot share (`hu_leaf_values` of a game
    /// without blockers). With blockers on, the solve used to hand it each
    /// class's value times that class's own chance of meeting the opponent's
    /// range: 0.012 of the pot away for 22 against the big-card range here.
    #[test]
    fn with_blockers_on_the_net_still_gets_the_input_it_was_trained_on() {
        let mut s = blockers_game("leafnet", 2);
        let st = s.leaf.take().unwrap(); // as leaf_predictions runs
        let mut trained = game("balanced", 2);
        let reach = uneven_reaches();
        let ranges = [0, 1].map(|side| {
            (0..NUM_CLASSES)
                .map(|h| reach[side][h] / class_prob(h))
                .collect::<Vec<f32>>()
        });
        assert!(st.nodes.len() >= 2, "the game has heads-up flops");
        for (k, &node) in st.nodes.iter().enumerate() {
            let nd = &s.nodes[node as usize];
            let seats = st.seats[k];
            let mut norm = vec![Vec::new(), Vec::new()];
            for side in 0..2 {
                norm[seats[side] as usize] = reach[side].clone();
            }
            let got = s.leaf_balanced(node as usize, seats, &norm);
            let behind = s
                .cfg
                .left(seats[0] as usize, nd.invested[seats[0] as usize]);
            let want = trained
                .hu_leaf_values([&ranges[0], &ranges[1]], nd.pot, behind, 5.0, 2.0)
                .unwrap();
            for side in 0..2 {
                for h in 0..NUM_CLASSES {
                    assert!(
                        (got[side][h] - want[side][h]).abs() < 2e-6,
                        "leaf {k} side {side} class {h}: {} vs {}",
                        got[side][h],
                        want[side][h]
                    );
                }
            }
        }
    }

    /// An exact flop solve already deals around a class's own cards, and the
    /// net's correction is what such a solve pays above the plain share. So
    /// with blockers on a learned leaf pays plain share + correction, times
    /// the class's own chance of meeting the opponent's range; the share
    /// against the conditioned range would count the cards twice. Checked at
    /// the ranges of the refresh, where the shift is exact.
    #[test]
    fn with_blockers_on_a_learned_leaf_pays_the_plain_share_plus_the_correction() {
        let mut s = blockers_game("leafnet", 3);
        let bias = pattern(0.03);
        s.install_leaf_net(Arc::new(constant_net(&bias))).unwrap();
        for _ in 0..20 {
            s.iterate();
        }
        assert!(s.refresh_leaf_values().unwrap().priced > 0);
        let mut st = s.leaf.take().unwrap();
        let mut at: Vec<Option<[Vec<f32>; 2]>> = vec![None; st.nodes.len()];
        s.average_reaches(&st.nodes, |k, reaches| {
            at[k] = Some(st.seats[k].map(|q| reaches[q as usize].clone()));
        });
        let (mut blocked, mut moved, mut leaves) = (0f64, 0f64, 0);
        for (k, pair) in at.into_iter().enumerate() {
            let Some(pair) = pair else { continue };
            let mass = [pair[0].iter().sum::<f32>(), pair[1].iter().sum::<f32>()];
            if !(mass[0] > 1e-12 && mass[1] > 1e-12) {
                continue;
            }
            leaves += 1;
            let (node, seats) = (st.nodes[k] as usize, st.seats[k]);
            let (pot, invested) = (s.nodes[node].pot, s.nodes[node].invested.clone());
            // folded seats: the full deal, a mass of 1 for every class
            let mut norm: Vec<Vec<f32>> = (0..s.n)
                .map(|_| (0..NUM_CLASSES).map(class_prob).collect())
                .collect();
            for side in 0..2 {
                norm[seats[side] as usize] = pair[side].iter().map(|v| v / mass[side]).collect();
            }
            let plain = s.leaf_balanced(node, seats, &norm);
            for side in 0..2 {
                let seat = seats[side] as usize;
                let mut chance = [0f64; NUM_CLASSES];
                crate::preflop::removal::conditioned_mass(
                    &norm[seats[1 - side] as usize],
                    &mut chance,
                );
                // the balanced model with blockers on: the share against the conditioned range
                let mut conditioned = [0f32; NUM_CLASSES];
                s.terminal_value(node, seat, &norm, &mut conditioned);
                s.leaf = Some(st);
                let mut got = [0f32; NUM_CLASSES];
                s.terminal_value(node, seat, &norm, &mut got);
                st = s.leaf.take().unwrap();
                for h in 0..NUM_CLASSES {
                    let net = bias[side * NUM_CLASSES + h] as f64;
                    let expect = chance[h] * (pot * (plain[side][h] as f64 + net) - invested[seat]);
                    assert!(
                        (got[h] as f64 - expect).abs() < 2e-4 * (1.0 + expect.abs()),
                        "leaf {k} side {side} class {h}: {} vs {expect}",
                        got[h]
                    );
                    blocked = blocked.max((chance[h] - 1.0).abs());
                    moved = moved
                        .max((conditioned[h] as f64 + chance[h] * pot * net - expect).abs() / pot);
                }
            }
        }
        // the test means something: blockers matter here, and the old pricing was elsewhere
        assert!(
            leaves > 3 && blocked > 0.02 && moved > 0.002,
            "leaves {leaves} blocked {blocked} moved {moved}"
        );
    }

    /// The corrections are shares of a pot of chips, the blockers' shift in
    /// them included: tournament payouts turn the share into prize money
    /// after they are added, so the same strategies get the same corrections
    /// with and without payouts. (The shift is taken from a terminal's value,
    /// which is prize money when the game has payouts.)
    #[test]
    fn with_blockers_on_payouts_leave_the_corrections_alone() {
        let mut cfg = blockers_game("leafnet", 3).cfg.clone();
        (cfg.rake_pct, cfg.rake_cap) = (0.0, 0.0);
        let bias = pattern(0.03);
        let mut games = [None, Some(vec![50.0, 30.0, 20.0])].map(|payouts| {
            let mut cfg = cfg.clone();
            cfg.icm = payouts
                .map(|p| serde_json::from_value(serde_json::json!({ "payouts": p })).unwrap());
            let mut s = PreflopSolver::new(cfg, table()).unwrap();
            s.install_leaf_net(Arc::new(constant_net(&bias))).unwrap();
            s.set_leaf_schedule(u32::MAX, Some(1.0));
            s
        });
        let [chips, prizes] = &mut games;
        for _ in 0..20 {
            chips.iterate();
        }
        // SAFETY: nothing else reads or writes either solve
        unsafe {
            prizes
                .strat_sum
                .slice_mut()
                .copy_from_slice(chips.strat_sum.slice());
        }
        prizes.iteration = chips.iteration;
        assert!(chips.refresh_leaf_values().unwrap().priced > 3);
        prizes.refresh_leaf_values().unwrap();
        let (a, b) = (chips.leaf.as_ref().unwrap(), prizes.leaf.as_ref().unwrap());
        let mut shifted = 0f32;
        for (k, (x, y)) in a.corr.iter().zip(&b.corr).enumerate() {
            assert!((x - y).abs() < 1e-6, "{k}: chips {x} vs payouts {y}");
            shifted = shifted.max((x - bias[k % (2 * NUM_CLASSES)]).abs());
        }
        assert!(shifted > 0.002, "blockers shift nothing: {shifted}");
    }

    /// Different values per class and per side, so a swapped side or class shows.
    pub(crate) fn pattern(scale: f32) -> Vec<f32> {
        (0..2 * NUM_CLASSES)
            .map(|k| {
                scale * (((k * 7) % 11) as f32 - 5.0) / 5.0
                    + if k < NUM_CLASSES { 0.01 } else { -0.02 }
            })
            .collect()
    }

    /// With pruning on, this solve stays at 0.016 bb: the button's limp dies,
    /// the strategies behind it keep their old averages, and a best response
    /// limps aces into values the solve never sees.
    #[test]
    fn a_dead_line_leaves_no_phantom_gap() {
        let cfg: PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "stack": 60.0, "posts": [0.0, 0.5, 1.0], "limp": true, "open_raises": [2.5],
            "raise_mults": [3.0], "max_raises": 4, "add_allin": false, "rake_pct": 5.0, "rake_cap": 3.0,
            "no_flop_no_drop": true, "realization": "leafnet",
        })).unwrap();
        // the shipped equity table: the line dies with it
        let eq = EquityTable::load_or_build(
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../cache/preflop_eq169.bin"),
            20_000,
        );
        let mut s = PreflopSolver::new(cfg, Arc::new(eq)).unwrap();
        assert!(!s.prune);
        for _ in 0..800 {
            s.iterate();
        }
        let (gaps, _, _) = s.consistent_gaps_and_evs().unwrap();
        // pruned: 0.0136 for the button, 0.0178 in all
        assert!(
            gaps[0] < 0.004 && gaps.iter().sum::<f64>() < 0.01,
            "{gaps:?}"
        );

        // and a deep game without learned values, whose lines die too: with pruning it
        // stays at 0.0057 bb, however long it goes on
        let deep: PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "stack": 200.0, "posts": [0.0, 0.5, 1.0], "limp": false, "open_raises": [2.5],
            "raise_mults": [3.0], "max_raises": 5, "add_allin": true, "rake_pct": 0.0, "rake_cap": 0.0,
            "realization": "balanced", "card_removal": true,
        }))
        .unwrap();
        let mut s = PreflopSolver::new(deep, s.eq.clone()).unwrap();
        for _ in 0..600 {
            s.iterate();
        }
        let gap: f64 = s.gaps_and_evs().0.iter().sum();
        assert!(gap < 0.002, "{gap}");
    }

    #[test]
    fn a_zero_net_prices_exactly_balanced() {
        let mut bal = game("balanced", 3);
        let mut leaf = game("leafnet", 3);
        leaf.install_leaf_net(Arc::new(constant_net(&vec![0.0; 2 * NUM_CLASSES])))
            .unwrap();
        leaf.leaf.as_mut().unwrap().interval = 10;
        assert!(
            leaf.leaf.as_ref().unwrap().nodes.len() > 3,
            "the game has heads-up flops"
        );
        for _ in 0..40 {
            bal.iterate();
            leaf.iterate();
        }
        assert_eq!(leaf.leaf_refreshes(), 4);
        assert_eq!(bal.arena_snapshot(), leaf.arena_snapshot());
        assert_eq!(bal.gaps_and_evs(), leaf.gaps_and_evs());
    }

    #[test]
    fn corrections_land_on_the_right_seat_and_class() {
        let mut s = game("leafnet", 3);
        let bias = pattern(0.03);
        s.install_leaf_net(Arc::new(constant_net(&bias))).unwrap();
        for _ in 0..20 {
            s.iterate();
        }
        let stats = s.refresh_leaf_values().unwrap();
        assert!(stats.priced > 0 && stats.mean_abs > 0.0);
        let st = s.leaf.as_ref().unwrap();
        let (nodes, seats) = (st.nodes.clone(), st.seats.clone());
        let reaches: Vec<Vec<f32>> = (0..s.n)
            .map(|q| {
                (0..NUM_CLASSES)
                    .map(|h| class_prob(h) * (1.0 + 0.1 * q as f32))
                    .collect()
            })
            .collect();
        for (k, &node) in nodes.iter().enumerate() {
            let nd = &s.nodes[node as usize];
            let prob = |p: usize| {
                (0..s.n)
                    .filter(|&q| q != p)
                    .map(|q| reaches[q].iter().sum::<f32>() as f64)
                    .product::<f64>()
            };
            for side in 0..2 {
                let seat = seats[k][side] as usize;
                let mut with = [0f32; NUM_CLASSES];
                s.terminal_value(node as usize, seat, &reaches, &mut with);
                let saved = s.leaf.take();
                let mut without = [0f32; NUM_CLASSES];
                s.terminal_value(node as usize, seat, &reaches, &mut without);
                s.leaf = saved;
                for h in 0..NUM_CLASSES {
                    let expect = prob(seat) * nd.pot * bias[side * NUM_CLASSES + h] as f64;
                    let got = (with[h] - without[h]) as f64;
                    assert!(
                        (got - expect).abs() < 1e-4 * (1.0 + expect.abs()),
                        "leaf {k} side {side} class {h}: {got} vs {expect}"
                    );
                }
            }
        }
    }

    #[test]
    fn refreshes_blend_and_stay_in_the_possible_range() {
        let two_refreshes = |weight: Option<f32>| {
            let mut s = game("leafnet", 2);
            s.install_leaf_net(Arc::new(constant_net(&vec![0.02; 2 * NUM_CLASSES])))
                .unwrap();
            s.set_leaf_schedule(50, weight);
            for _ in 0..10 {
                s.iterate();
            }
            s.refresh_leaf_values().unwrap();
            s.leaf.as_mut().unwrap().net = Arc::new(constant_net(&vec![0.06; 2 * NUM_CLASSES]));
            s.refresh_leaf_values().unwrap();
            s
        };
        // a fixed weight on the newest output; 1 replaces
        for (weight, want) in [
            (Some(0.25f32), 0.03f32),
            (Some(1.0), 0.06),
            (None, 0.02 / 3.0 + 0.06 * 2.0 / 3.0),
        ] {
            let s = two_refreshes(weight);
            let st = s.leaf.as_ref().unwrap();
            assert!(
                st.corr.iter().all(|&c| (c - want).abs() < 1e-6),
                "weight {weight:?}: {}",
                st.corr[0]
            );
            // whatever the blend, the newest output is kept for measurements
            assert!(st.latest.iter().all(|&c| (c - 0.06).abs() < 1e-6));
        }
        let mut s = two_refreshes(Some(1.0));
        // an absurd net output is held to what a hand can win or lose
        s.leaf.as_mut().unwrap().net = Arc::new(constant_net(&vec![50.0; 2 * NUM_CLASSES]));
        s.leaf.as_mut().unwrap().corr.clear();
        s.refresh_leaf_values().unwrap();
        let st = s.leaf.as_ref().unwrap();
        for (k, &node) in st.nodes.iter().enumerate() {
            let nd = &s.nodes[node as usize];
            let room = st.seats[k]
                .iter()
                .map(|&q| s.cfg.left(q as usize, nd.invested[q as usize]))
                .fold(f64::MAX, f64::min)
                / nd.pot;
            let block = &st.corr[k * 2 * NUM_CLASSES..(k + 1) * 2 * NUM_CLASSES];
            assert!(block
                .iter()
                .all(|&c| c > 0.0 && (c as f64) <= 1.0 + room + 1e-6));
        }
    }

    #[test]
    fn both_nets_run_every_few_rounds_and_at_every_check() {
        let mut cfg = game("leafnet", 3).cfg.clone();
        cfg.leaf_net_3p = Some("v1".into());
        let mut s = PreflopSolver::new(cfg, table()).unwrap();
        let grid = crate::check_plan::PREFLOP_EVERY;
        for every in [REFRESH_EVERY, REFRESH_EVERY_APART] {
            assert!(grid.is_multiple_of(every));
            s.leaf_refresh_every(every);
            for round in 0..=2 * grid {
                let due = round > 0 && round.is_multiple_of(every);
                assert_eq!(s.leaf_refresh_due(round), due, "round {round}");
                assert_eq!(s.leaf3_refresh_due(round), due, "round {round}");
            }
        }
        // a solve that says nothing has the short way
        let mut s = PreflopSolver::new(s.cfg.clone(), table()).unwrap();
        for _ in 0..2 * REFRESH_EVERY {
            s.iterate();
        }
        assert_eq!(s.leaf_refreshes(), 2);
        assert_eq!(s.leaf3.as_ref().unwrap().refreshes, 2);
    }

    #[test]
    fn the_shipped_net_solves_and_survives_a_save() {
        let mut s = game("leafnet", 2);
        s.leaf.as_mut().unwrap().interval = 25;
        for _ in 0..100 {
            s.iterate();
        }
        assert_eq!(s.leaf_refreshes(), 4);
        s.leaf_settle(false); // as a finished solve is left
        let (gaps, evs) = s.gaps_and_evs();
        assert!(gaps.iter().chain(&evs).all(|v| v.is_finite()));
        assert!(
            s.leaf
                .as_ref()
                .unwrap()
                .corr
                .iter()
                .any(|&c| c.abs() > 1e-3),
            "the net corrects something"
        );
        let path = std::env::temp_dir().join(format!("leafnet_save_{}.bin", std::process::id()));
        let path = path.to_str().unwrap();
        s.save_game(path).unwrap();
        let loaded = PreflopSolver::load_game(path, table()).unwrap();
        std::fs::remove_file(path).ok();
        assert_eq!(loaded.cfg.realization, "leafnet");
        assert_eq!(
            loaded.leaf_refreshes(),
            1,
            "corrections are recomputed on load"
        );
        assert_eq!(loaded.arena_snapshot(), s.arena_snapshot());
        // the solve refreshed at its last iteration, so the reload prices and measures the same
        assert!(!s.leaf_values_stale() && !loaded.leaf_values_stale());
        assert_eq!(
            loaded.leaf.as_ref().unwrap().corr,
            s.leaf.as_ref().unwrap().corr
        );
        assert_eq!(loaded.gaps_and_evs(), (gaps, evs));
    }

    #[test]
    fn accuracy_is_measured_at_the_current_strategies() {
        for weight in [Some(1.0f32), Some(0.3), None] {
            let mut s = game("leafnet", 3);
            s.set_leaf_schedule(25, weight);
            for _ in 0..90 {
                s.iterate();
            }
            // 15 iterations after the last refresh the net has not seen these strategies
            assert!(s.leaf_values_stale());
            let iterating = s.gaps_and_evs();
            let blend = s.leaf.as_ref().unwrap().corr.clone();
            let version = s.leaf_version();
            // a measurement prices with the net's output at these strategies ...
            s.leaf_measure_begin();
            assert!(
                !s.leaf_values_stale() && s.leaf_version() > version,
                "weight {weight:?}"
            );
            let measured = s.gaps_and_evs();
            assert_ne!(measured, iterating);
            // ... and hands the solve back the corrections it was iterating on
            s.leaf_measure_end();
            assert_eq!(s.leaf.as_ref().unwrap().corr, blend);
            assert_eq!(s.gaps_and_evs(), iterating);
            let (gaps, evs, drift) = s.consistent_gaps_and_evs().unwrap();
            assert_eq!((gaps, evs), measured);
            assert!(drift > 0.0);
            assert_eq!(s.leaf.as_ref().unwrap().corr, blend);
            // a finished solve is left priced as it was measured, and its save reloads that way
            s.leaf_settle(false);
            assert_eq!(s.gaps_and_evs(), measured);
            assert_eq!(s.consistent_gaps_and_evs().unwrap().2, 0.0);
            let path = std::env::temp_dir().join(format!(
                "leafnet_gap_{}_{:?}.bin",
                std::process::id(),
                weight.map(|w| (w * 10.0) as u32)
            ));
            let path = path.to_str().unwrap();
            s.save_game(path).unwrap();
            let loaded = PreflopSolver::load_game(path, table()).unwrap();
            std::fs::remove_file(path).ok();
            assert_eq!(
                loaded.leaf.as_ref().unwrap().corr,
                s.leaf.as_ref().unwrap().corr
            );
            assert_eq!(loaded.gaps_and_evs(), measured);
        }
    }

    #[test]
    fn a_measurement_right_after_a_replacing_refresh_changes_nothing() {
        let mut s = game("leafnet", 3);
        s.set_leaf_schedule(25, Some(1.0));
        for _ in 0..50 {
            s.iterate();
        }
        let (version, before) = (s.leaf_version(), s.gaps_and_evs());
        s.leaf_measure_begin();
        assert_eq!(
            (s.leaf_version(), s.gaps_and_evs()),
            (version, before.clone())
        );
        s.leaf_measure_end();
        s.leaf_settle(false);
        assert_eq!((s.leaf_version(), s.gaps_and_evs()), (version, before));
        // with a blend the corrections are behind even then, and the GPU must be told
        let mut s = game("leafnet", 3);
        s.set_leaf_schedule(25, Some(0.3));
        for _ in 0..50 {
            s.iterate();
        }
        let (version, iterating) = (s.leaf_version(), s.gaps_and_evs());
        s.leaf_measure_begin();
        assert!(s.leaf_version() > version && s.gaps_and_evs() != iterating);
        s.leaf_measure_end();
        assert!(s.leaf_version() > version + 1);
        assert_eq!(s.gaps_and_evs(), iterating);
        // changed rules at the same iteration: only a forced settle looks again
        let fresh_at = s.leaf.as_ref().unwrap().fresh_at;
        s.leaf
            .as_mut()
            .unwrap()
            .latest
            .iter_mut()
            .for_each(|c| *c = 9.0);
        s.leaf_settle(false);
        assert!(s.leaf.as_ref().unwrap().corr.iter().all(|&c| c == 9.0));
        s.leaf_settle(true);
        assert!(s.leaf.as_ref().unwrap().corr.iter().all(|&c| c != 9.0));
        assert_eq!(s.leaf.as_ref().unwrap().fresh_at, fresh_at);
    }

    /// A stopped solve's last pass ends part-way: the strategies moved, the
    /// iteration count did not. Unmarked, the game would stay priced with the
    /// net's output for the strategies before that pass.
    #[test]
    fn a_pass_cut_short_makes_the_net_run_again() {
        let mut s = game("leafnet", 3);
        let drift = |s: &mut PreflopSolver| s.consistent_gaps_and_evs().unwrap().2;
        for _ in 0..20 {
            s.iterate();
        }
        s.leaf_settle(false);
        let settled = s.leaf.as_ref().unwrap().corr.clone();
        assert!(!s.leaf_values_stale());
        // one seat's sweep of the next pass, as STOP leaves it
        let mut reaches = s.root_reaches();
        s.traverse(0, 0, &mut reaches, 0, 0);
        assert_eq!(s.iteration, 20);
        assert!(
            !s.leaf_values_stale(),
            "the count alone does not show the move"
        );
        s.leaf_settle(false);
        assert_eq!(s.leaf.as_ref().unwrap().corr, settled);
        s.leaf_mark_moved();
        assert!(s.leaf_values_stale());
        s.leaf_settle(false);
        assert_ne!(
            s.leaf.as_ref().unwrap().corr,
            settled,
            "priced for the strategies after the sweep"
        );
        assert!(!s.leaf_values_stale());
        assert_eq!(drift(&mut s), 0.0);
    }

    #[test]
    fn flop_leaves_match_the_learned_terminals() {
        let mut s = game("leafnet", 3);
        for _ in 0..20 {
            s.iterate();
        }
        let leaves = s.hu_flop_leaves();
        let st = s.leaf.as_ref().unwrap();
        assert!(!leaves.is_empty() && leaves.len() <= st.nodes.len());
        for l in &leaves {
            let k = st.slot[l.node] as usize;
            assert!(
                k < st.nodes.len(),
                "every exported leaf is a learned terminal"
            );
            assert_eq!(
                l.positions[0], s.cfg.positions[st.seats[k][0] as usize],
                "out of position first"
            );
            assert!(l
                .range
                .iter()
                .all(|r| r.iter().cloned().fold(0f32, f32::max) == 1.0));
            assert!(l.reach > 0.0 && l.pot_bb > 0.0 && l.stack_bb > 0.0 && !l.path.is_empty());
        }
    }

    #[test]
    fn three_way_flop_leaves_are_in_flop_action_order() {
        let mut s = game("leafnet", 3);
        for _ in 0..20 {
            s.iterate();
        }
        let leaves = s.three_way_flop_leaves();
        assert!(!leaves.is_empty());
        let order = s.postflop_order();
        for l in &leaves {
            let nd = &s.nodes[l.node];
            assert_eq!(nd.live.count_ones(), 3);
            let live: Vec<&String> = order
                .iter()
                .filter(|&&q| nd.live & (1 << q) != 0)
                .map(|&q| &s.cfg.positions[q])
                .collect();
            assert_eq!(
                l.positions.iter().collect::<Vec<_>>(),
                live,
                "first to act first"
            );
            assert!(l
                .range
                .iter()
                .all(|r| r.len() == NUM_CLASSES && r.iter().cloned().fold(0f32, f32::max) == 1.0));
            assert!(l.reach > 0.0 && l.pot_bb > 0.0 && l.stack_bb > 0.0 && !l.path.is_empty());
        }
        // no leaf is both a heads-up and a three-player one
        let two: std::collections::HashSet<usize> =
            s.hu_flop_leaves().iter().map(|l| l.node).collect();
        assert!(leaves.iter().all(|l| !two.contains(&l.node)));
    }

    #[test]
    fn flop_leaf_reach_counts_the_seats_that_folded() {
        let mut s = game("leafnet", 3);
        for _ in 0..20 {
            s.iterate();
        }
        let leaves = s.hu_flop_leaves();
        // Lines are disjoint, so their probabilities add up to at most 1.
        let total: f64 = leaves.iter().map(|l| l.reach).sum();
        assert!(total > 0.0 && total <= 1.0 + 1e-5, "total reach {total}");
        // Replay every leaf's line from the root: the chance of a line is the
        // product over all seats, folded ones included, of the chance that
        // seat's hand takes its actions on the line.
        let mut checked_folds = 0;
        for l in &leaves {
            let mut seat = vec![
                (0..NUM_CLASSES)
                    .map(|h| class_prob(h) as f64)
                    .collect::<Vec<f64>>();
                3
            ];
            let mut node = 0;
            for step in &l.path {
                let nd = &s.nodes[node];
                let actor = nd.actor as usize;
                let a = nd
                    .actions
                    .iter()
                    .position(|x| format!("{} {}", s.cfg.positions[actor], x.label) == *step)
                    .expect("path step is an action");
                let sigma = s.average_strategy(node);
                for h in 0..NUM_CLASSES {
                    seat[actor][h] *= sigma[a * NUM_CLASSES + h] as f64;
                }
                node = s.child(node, a);
            }
            assert_eq!(node, l.node);
            let want: f64 = seat.iter().map(|v| v.iter().sum::<f64>()).product();
            assert!(
                (l.reach - want).abs() <= 1e-5 * want.max(1e-9),
                "{:?}: {} vs {want}",
                l.path,
                l.reach
            );
            checked_folds += l.path.iter().any(|x| x.ends_with("Fold")) as usize;
        }
        assert!(checked_folds > 0, "some leaves follow a fold");
    }

    /// `game` without rake when `rake` is false: every learned leaf's total is then the whole pot.
    fn pin_game(n: usize, rake: bool, books: LeafBooks) -> PreflopSolver {
        let mut posts = vec![0.0; n];
        posts[n - 2] = 0.5;
        posts[n - 1] = 1.0;
        let cfg: PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions": (0..n).map(|p| format!("P{p}")).collect::<Vec<_>>(), "stack": 30.0,
            "posts": posts, "limp": true, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3,
            "add_allin": true, "rake_pct": if rake { 5.0 } else { 0.0 }, "rake_cap": 2.0, "realization": "leafnet",
        })).unwrap();
        let mut s = PreflopSolver::new(cfg, table()).unwrap();
        s.install_leaf_net(Arc::new(constant_net(&pattern(0.03))))
            .unwrap();
        s.set_leaf_schedule(u32::MAX, Some(1.0)); // refreshes driven by the test
        s.set_leaf_books(books).unwrap();
        for _ in 0..20 {
            s.iterate();
        }
        s
    }

    #[test]
    fn the_pin_holds_every_known_total_and_leaves_the_rest_alone() {
        use crate::preflop::leaf_total::{PinSum, PinTotal};
        assert_eq!(
            game("leafnet", 3).leaf_books(),
            Some(LeafBooks::default()),
            "off unless asked for"
        );
        let pin = LeafBooks {
            pin: PinTotal::Exact,
            ..Default::default()
        };
        // no rake: every leaf's two values must add up to the pot
        let mut off = pin_game(3, false, LeafBooks::default());
        let mut on = pin_game(3, false, pin);
        assert_eq!(
            off.arena_snapshot(),
            on.arena_snapshot(),
            "the same strategies before the first refresh"
        );
        let (free, held) = (
            off.refresh_leaf_values().unwrap(),
            on.refresh_leaf_values().unwrap(),
        );
        assert!(free.priced > 3 && free.pinned == 0 && free.known == free.priced);
        assert_eq!(
            (held.priced, held.pinned, held.known),
            (free.priced, free.priced, free.priced)
        );
        let (unpinned, pinned) = (off.leaf_sums().unwrap(), on.leaf_sums().unwrap());
        assert_eq!(unpinned.len(), free.priced);
        let mut moved = 0;
        for (a, b) in unpinned.iter().zip(&pinned) {
            assert_eq!(
                (a.node, a.known, b.known),
                (b.node, LeafTotal::Exact(1.0), LeafTotal::Exact(1.0))
            );
            // the same net output on the same ranges, then held to the pot
            assert_eq!(a.sums.net_dealt, b.sums.net_dealt);
            assert_eq!(a.sums.dealt, a.sums.net_dealt);
            assert!(
                (b.sums.dealt.unwrap() - 1.0).abs() < 2e-5,
                "node {}: {:?}",
                b.node,
                b.sums
            );
            moved += ((a.sums.net_dealt.unwrap() - 1.0).abs() > 1e-3) as usize;
        }
        assert!(moved > 3, "the unpinned totals are off");
        // the solve prices with the pinned values: one shift for every class of a terminal
        let (free_corr, held_corr) = (
            off.leaf.as_ref().unwrap().corr.clone(),
            on.leaf.as_ref().unwrap().corr.clone(),
        );
        let st = on.leaf.as_ref().unwrap();
        for row in &pinned {
            let k = st.slot[row.node] as usize;
            let at = k * 2 * NUM_CLASSES;
            let shift = held_corr[at] - free_corr[at];
            let want = (1.0 - row.sums.net_dealt.unwrap()) / 2.0;
            assert!(
                (shift as f64 - want).abs() < 1e-4,
                "node {}: {shift} vs {want}",
                row.node
            );
        }
        // the books: above the pot with the pin on the dealt sum alone where ranges block each other,
        // level with blocking counted at the leaf or with the pin on the plain sum
        for books in [
            LeafBooks {
                blocking: true,
                ..pin
            },
            LeafBooks {
                sum: PinSum::Plain,
                ..pin
            },
        ] {
            let mut s = pin_game(3, false, books);
            assert_eq!(s.arena_snapshot(), on.arena_snapshot());
            let r = s.refresh_leaf_values().unwrap();
            assert!(
                r.pinned == r.priced && r.surplus.abs() < 2e-5,
                "{books:?}: {r:?}"
            );
            for _ in 0..20 {
                s.iterate();
            }
            let (gaps, evs) = s.gaps_and_evs();
            assert!(gaps.iter().chain(&evs).all(|v| v.is_finite()), "{books:?}");
        }
        assert!(
            held.surplus.abs() > 1e-5,
            "the plain sum is not the dealt sum: {}",
            held.surplus
        );
        // with rake, only the leaves at the cap are known: 5% of the pot reaches 2 bb at 40 bb
        let mut off = pin_game(3, true, LeafBooks::default());
        let mut on = pin_game(3, true, pin);
        let (free, held) = (
            off.refresh_leaf_values().unwrap(),
            on.refresh_leaf_values().unwrap(),
        );
        assert!(
            held.pinned > 0
                && held.pinned < held.priced
                && held.pinned == held.known
                && free.known == held.known
        );
        let rows = on.leaf_sums().unwrap();
        let (free_corr, held_corr) = (
            &off.leaf.as_ref().unwrap().corr,
            &on.leaf.as_ref().unwrap().corr,
        );
        let st = on.leaf.as_ref().unwrap();
        for row in &rows {
            let k = st.slot[row.node] as usize;
            let block = k * 2 * NUM_CLASSES..(k + 1) * 2 * NUM_CLASSES;
            if row.pot_bb >= 40.0 {
                assert_eq!(row.known, LeafTotal::Exact(1.0 - 2.0 / row.pot_bb));
                assert!(
                    row.sums.pinned
                        && (row.sums.dealt.unwrap() - (1.0 - 2.0 / row.pot_bb)).abs() < 2e-5
                );
            } else {
                assert_eq!(row.known, LeafTotal::Unknown);
                assert!(!row.sums.pinned && free_corr[block.clone()] == held_corr[block]);
            }
        }
        // "rule" needs a net file that carries one
        let err = on
            .set_leaf_books(LeafBooks {
                pin: PinTotal::Rule,
                ..Default::default()
            })
            .unwrap_err();
        assert!(err.contains("total_rule"), "{err}");
    }

    #[test]
    fn corrections_from_a_file_land_on_their_leaves() {
        let block = |s: &PreflopSolver, k: usize| {
            s.leaf.as_ref().unwrap().corr[k * 2 * NUM_CLASSES..(k + 1) * 2 * NUM_CLASSES].to_vec()
        };
        let mut off = pin_game(3, true, LeafBooks::default());
        let free = off.refresh_leaf_values().unwrap();
        assert!(off.leaf_fix().is_none() && free.fixed == 0 && free.priced > 3);
        let priced: Vec<usize> = off
            .leaf_sums()
            .unwrap()
            .iter()
            .map(|row| off.leaf.as_ref().unwrap().slot[row.node] as usize)
            .collect();
        let pot_type = |s: &PreflopSolver, k: usize| {
            pot_type_for_raises(s.nodes[s.leaf.as_ref().unwrap().nodes[k] as usize].raises)
        };
        let terminals = off.leaf.as_ref().unwrap().nodes.len();

        // one entry for every leaf: each side gets its own numbers, at every priced terminal
        let every: Vec<f32> = (0..2 * NUM_CLASSES)
            .map(|i| if i < NUM_CLASSES { 0.004 } else { -0.003 })
            .collect();
        let mut fix = LeafFix::named("test");
        fix.set_all(&every).unwrap();
        let mut on = pin_game(3, true, LeafBooks::default());
        assert_eq!(off.arena_snapshot(), on.arena_snapshot());
        on.set_leaf_fix(Some(fix)).unwrap();
        let fixed = on.refresh_leaf_values().unwrap();
        assert_eq!((fixed.priced, fixed.fixed), (free.priced, free.priced));
        for k in 0..terminals {
            let (a, b) = (block(&off, k), block(&on, k));
            for i in 0..2 * NUM_CLASSES {
                let want = if priced.contains(&k) { every[i] } else { 0.0 };
                assert!(
                    (b[i] - a[i] - want).abs() < 1e-6,
                    "terminal {k} entry {i}: {} vs {want}",
                    b[i] - a[i]
                );
            }
        }
        // the corrections are part of what the solve is measured against and left priced with
        let before = on.gaps_and_evs();
        on.leaf_settle(true);
        assert_eq!(
            on.leaf.as_ref().unwrap().corr,
            on.leaf.as_ref().unwrap().latest
        );
        assert_eq!(on.gaps_and_evs(), before);
        assert_ne!(before, off.gaps_and_evs(), "the EVs move with the values");
        assert_eq!(on.consistent_gaps_and_evs().unwrap().2, 0.0);

        // a pot type's entry and one line's entry: only their terminals move, and where both fit they add up
        let leaves = off.hu_flop_leaves();
        let leaf = leaves
            .iter()
            .find(|l| l.raises == 1)
            .expect("a single-raised leaf");
        let own = off.leaf.as_ref().unwrap().slot[leaf.node] as usize;
        let (by_type, by_line) = (pattern(0.002), pattern(-0.005));
        let mut fix = LeafFix::named("test");
        fix.set_pot_type(1, &by_type).unwrap();
        fix.set_line(&crate::datagen::line_key(&leaf.path), &by_line)
            .unwrap();
        on.set_leaf_fix(Some(fix)).unwrap();
        let fixed = on.refresh_leaf_values().unwrap();
        let single_raised = priced.iter().filter(|&&k| pot_type(&off, k) == 1).count();
        assert!(
            single_raised > 1 && single_raised < free.priced && fixed.fixed == single_raised,
            "{fixed:?}"
        );
        for k in 0..terminals {
            let (a, b) = (block(&off, k), block(&on, k));
            for i in 0..2 * NUM_CLASSES {
                let mut want = if priced.contains(&k) && pot_type(&off, k) == 1 {
                    by_type[i]
                } else {
                    0.0
                };
                want += if k == own { by_line[i] } else { 0.0 };
                assert!(
                    (b[i] - a[i] - want).abs() < 1e-6,
                    "terminal {k} entry {i}: {} vs {want}",
                    b[i] - a[i]
                );
            }
        }
        // taken away again, the net's output alone
        on.set_leaf_fix(None).unwrap();
        assert_eq!(on.refresh_leaf_values().unwrap().fixed, 0);
        assert_eq!(
            on.leaf.as_ref().unwrap().corr,
            off.leaf.as_ref().unwrap().corr
        );

        // a line that is not a learned leaf of this game is refused, and the game keeps what it had
        let step = leaf.path[0].clone();
        for (line, says) in [
            ("P0 Raise 99".to_string(), "not in this game"),
            (step.clone(), "does not end at a heads-up flop"),
            (
                format!("{} | P0 Fold", crate::datagen::line_key(&leaf.path)),
                "the hand is over",
            ),
        ] {
            let mut fix = LeafFix::named("test");
            fix.set_line(&line, &every).unwrap();
            let err = on.set_leaf_fix(Some(fix)).unwrap_err();
            assert!(err.contains(says), "{line}: {err}");
            assert!(on.leaf_fix().is_none());
        }
        assert!(
            game("balanced", 3).set_leaf_fix(None).is_err(),
            "no learned leaves, no corrections"
        );
    }

    #[test]
    fn the_pin_applies_after_the_corrections() {
        use crate::preflop::leaf_total::PinTotal;
        // no rake: every total is the pot. A file that adds 1% of the pot to both players is taken back by the pin.
        let pin = LeafBooks {
            pin: PinTotal::Exact,
            ..Default::default()
        };
        let (mut plain, mut fixed) = (pin_game(3, false, pin), pin_game(3, false, pin));
        let mut fix = LeafFix::named("test");
        fix.set_all(&vec![0.01; 2 * NUM_CLASSES]).unwrap();
        fixed.set_leaf_fix(Some(fix)).unwrap();
        let (a, b) = (
            plain.refresh_leaf_values().unwrap(),
            fixed.refresh_leaf_values().unwrap(),
        );
        assert!(b.fixed == b.priced && b.pinned == b.priced && a.pinned == a.priced);
        for (x, y) in plain
            .leaf
            .as_ref()
            .unwrap()
            .corr
            .iter()
            .zip(&fixed.leaf.as_ref().unwrap().corr)
        {
            assert!((x - y).abs() < 2e-5, "{x} vs {y}");
        }
        // one player up and the other down by the same amount moves value between them and stays
        let mut fix = LeafFix::named("test");
        fix.set_all(
            &(0..2 * NUM_CLASSES)
                .map(|i| if i < NUM_CLASSES { 0.01 } else { -0.01 })
                .collect::<Vec<f32>>(),
        )
        .unwrap();
        fixed.set_leaf_fix(Some(fix)).unwrap();
        fixed.refresh_leaf_values().unwrap();
        for row in fixed.leaf_sums().unwrap() {
            assert!(row.sums.pinned && (row.sums.dealt.unwrap() - 1.0).abs() < 2e-5);
            let k = fixed.leaf.as_ref().unwrap().slot[row.node] as usize * 2 * NUM_CLASSES;
            let moved = fixed.leaf.as_ref().unwrap().corr[k] - plain.leaf.as_ref().unwrap().corr[k];
            assert!((moved - 0.01).abs() < 2e-4, "node {}: {moved}", row.node);
        }
    }

    /// Corrections are chips of the pot: ICM turns each class's share of the
    /// pot into prize money after they are added, so a winner-take-all
    /// tournament prices exactly like the chip game, corrections included.
    #[test]
    fn winner_take_all_prices_the_corrections_as_chips() {
        let cfg = |icm: Option<serde_json::Value>| -> PreflopConfig {
            let mut v = serde_json::json!({
                "positions": ["BTN", "SB", "BB"], "stack": 20.0, "posts": [0.0, 0.5, 1.0], "bb_ante": 1.0,
                "limp": true, "open_raises": [2.0], "raise_mults": [2.5], "max_raises": 3, "add_allin": true,
                "realization": "leafnet",
            });
            if let Some(icm) = icm {
                v["icm"] = icm;
            }
            serde_json::from_value(v).unwrap()
        };
        let solve = |icm| {
            let mut s = PreflopSolver::new(cfg(icm), table()).unwrap();
            s.install_leaf_net(Arc::new(constant_net(&pattern(0.04))))
                .unwrap();
            s.set_leaf_schedule(u32::MAX, Some(1.0));
            for _ in 0..20 {
                s.iterate();
            }
            let stats = s.refresh_leaf_values().unwrap();
            assert!(stats.priced > 3 && stats.mean_abs > 0.0);
            s
        };
        let chips = solve(None);
        for stack_off in [0.0, 0.4] {
            let wta = solve(Some(
                serde_json::json!({"payouts": [100.0], "field": [20.0, 35.0], "stack_off": stack_off}),
            ));
            let (a, b) = (chips.gaps_and_evs(), wta.gaps_and_evs());
            for (x, y) in a.0.iter().chain(&a.1).zip(b.0.iter().chain(&b.1)) {
                assert!((x - y).abs() < 2e-3, "stack-off {stack_off}: {x} vs {y}");
            }
        }
        // with a pay ladder a correction is worth what its chips are worth in prize money there
        let mut ladder = solve(Some(
            serde_json::json!({"payouts": [50.0, 30.0, 20.0], "field": [20.0], "stack_off": 0.0}),
        ));
        let st = ladder.leaf.as_ref().unwrap();
        let (node, seat) = (st.nodes[0] as usize, st.seats[0][0] as usize);
        let corr = st.corr[..NUM_CLASSES].to_vec();
        let reaches: Vec<Vec<f32>> = (0..3)
            .map(|_| (0..NUM_CLASSES).map(class_prob).collect())
            .collect();
        let (mut with, mut without) = (vec![0f32; NUM_CLASSES], vec![0f32; NUM_CLASSES]);
        ladder.terminal_value(node, seat, &reaches, &mut with);
        ladder.leaf = None;
        ladder.terminal_value(node, seat, &reaches, &mut without);
        let per_pot: Vec<f64> = (0..NUM_CLASSES)
            .filter(|&h| corr[h].abs() > 1e-3)
            .map(|h| (with[h] - without[h]) as f64 / corr[h] as f64)
            .collect();
        assert!(per_pot.len() > 100);
        let pot = ladder.nodes[node].pot;
        for x in &per_pot {
            assert!((x - per_pot[0]).abs() < 1e-2, "{x} vs {}", per_pot[0]);
            assert!(
                *x > 0.3 * pot && (x - pot).abs() > 1e-2,
                "{x} for a pot of {pot}"
            );
        }
    }

    /// A three-handed 20 bb tournament game with a correction per class.
    fn payouts_game(icm: serde_json::Value) -> PreflopSolver {
        let cfg = serde_json::from_value(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "stack": 20.0, "stacks": [20.0, 14.0, 9.0], "posts": [0.0, 0.5, 1.0],
            "bb_ante": 1.0, "limp": true, "open_raises": [2.0], "raise_mults": [2.5], "max_raises": 3,
            "add_allin": true, "realization": "leafnet", "card_removal": true, "icm": icm,
        }));
        let mut s = PreflopSolver::new(cfg.unwrap(), table()).unwrap();
        s.install_leaf_net(Arc::new(constant_net(&pattern(0.04))))
            .unwrap();
        s.set_leaf_schedule(u32::MAX, Some(1.0));
        for _ in 0..10 {
            s.iterate();
        }
        s.refresh_leaf_values().unwrap();
        s
    }

    /// The payout net's money arrives as money: what one unit of correction
    /// is worth at a terminal is the slope the net divided its output by, at
    /// every flop and for both players, on one scale.
    #[test]
    fn the_payout_net_changes_the_money_and_nothing_else() {
        use crate::preflop::leaf_icm::random_net;
        let mut s = payouts_game(serde_json::json!({
            "payouts": [50.0, 30.0, 20.0], "field_groups": [{"stack": 18.0, "count": 5}],
            "bounties": {"start": 1.0, "seats": [4.0, 1.0, 2.0], "elsewhere": 7.0, "paid": 0.5},
        }));
        let before = s.leaf.as_ref().unwrap().corr.clone();
        s.install_payout_net(Arc::new(random_net(2, 5))).unwrap();
        s.refresh_leaf_values().unwrap();
        let st = s.leaf.as_ref().unwrap();
        let (nodes, players) = (st.nodes.clone(), st.seats.clone());
        let moved = |k: usize| (st.corr[k] - before[k]).abs();
        assert!((0..before.len()).map(moved).fold(0.0, f32::max) > 0.02);
        let reaches: Vec<Vec<f32>> = (0..3)
            .map(|_| (0..NUM_CLASSES).map(class_prob).collect())
            .collect();
        let mut scale: Option<f64> = None;
        for (k, seats) in players.iter().enumerate() {
            let node = nodes[k] as usize;
            let nd = &s.nodes[node];
            let icm = s.export_icm(nd, &seats.map(usize::from), true).unwrap();
            let stack = seats
                .iter()
                .map(|&q| s.cfg.left(q as usize, nd.invested[q as usize]))
                .fold(f64::MAX, f64::min);
            let prices = icm.flop_prices(nd.pot, stack);
            let spr = stack / nd.pot;
            let w = 0.4 / (0.4 + spr);
            for side in 0..2 {
                let [win, lose, win_all, lose_all, _] = prices[side];
                let slope = (1.0 - w) * (win - lose) + w * (win_all - lose_all) / (1.0 + 2.0 * spr);
                // what a share is worth to the solve: its value with every share a tenth higher
                let mut price = |corr: f32| {
                    let mut out = vec![0f32; NUM_CLASSES];
                    s.leaf.as_mut().unwrap().corr.fill(corr);
                    s.terminal_value(node, seats[side] as usize, &reaches, &mut out);
                    out[84] as f64
                };
                let per_share = (price(0.1) - price(0.0)) / 0.1;
                let ratio = per_share / slope;
                let scale = *scale.get_or_insert(ratio);
                assert!(
                    (ratio / scale - 1.0).abs() < 2e-3,
                    "flop {k}, side {side}: {ratio} vs {scale}"
                );
            }
        }
    }

    #[test]
    fn the_payout_net_leaves_a_winner_take_all_game_alone() {
        use crate::preflop::leaf_icm::random_net;
        let mut s = payouts_game(serde_json::json!({"payouts": [100.0], "field": [20.0, 35.0]}));
        let before = s.leaf.as_ref().unwrap().corr.clone();
        s.install_payout_net(Arc::new(random_net(2, 5))).unwrap();
        s.refresh_leaf_values().unwrap();
        for (a, b) in before.iter().zip(&s.leaf.as_ref().unwrap().corr) {
            assert!((a - b).abs() < 1e-5, "{a} vs {b}");
        }
    }

    /// Deduplicating `install_payout_net` across leaves must produce the same
    /// `PayoutFlop` and net corrections as calling `net.flop` directly on every
    /// leaf, both for equal-stack tables (heavy dedup) and unequal-stack bounty
    /// tables.
    #[test]
    fn install_payout_net_dedup_matches_direct() {
        use crate::preflop::leaf_icm::random_net;
        let net = Arc::new(random_net(2, 13));
        let stack_off = crate::preflop::icm::default_stack_off();
        let range_a: Vec<f32> = (0..NUM_CLASSES)
            .map(|h| ((h * 11 + 3) % 17) as f32 / 16.0)
            .collect();
        let range_b: Vec<f32> = (0..NUM_CLASSES)
            .map(|h| ((h * 7 + 5) % 13) as f32 / 12.0)
            .collect();
        let share: Vec<f32> = (0..2 * NUM_CLASSES)
            .map(|i| 0.2 + 0.6 * ((i * 19 + 1) % 23) as f32 / 22.0)
            .collect();
        let configs = [
            (
                "equal_5max",
                true,
                serde_json::json!({
                    "positions": ["HJ", "CO", "BTN", "SB", "BB"], "stack": 25.0,
                    "posts": [0.0, 0.0, 0.0, 0.5, 1.0], "bb_ante": 1.0, "limp": true,
                    "open_raises": [2.0], "raise_mults": [3.0], "max_raises": 2,
                    "add_allin": true, "realization": "leafnet", "card_removal": true,
                    "icm": {"payouts": [50.0, 30.0, 20.0], "field_groups": [{"stack": 25.0, "count": 4}]}
                }),
            ),
            (
                "unequal_bounty_5max",
                false,
                serde_json::json!({
                    "positions": ["HJ", "CO", "BTN", "SB", "BB"], "stack": 30.0,
                    "stacks": [25.0, 25.0, 14.0, 30.0, 18.0],
                    "posts": [0.0, 0.0, 0.0, 0.5, 1.0], "ante": 0.125, "limp": true,
                    "open_raises": [2.0], "raise_mults": [3.0], "max_raises": 2,
                    "add_allin": true, "realization": "leafnet", "card_removal": true,
                    "icm": {
                        "payouts": [45.0, 28.0, 17.0, 10.0],
                        "field": [12.0, 22.0],
                        "field_groups": [{"stack": 18.0, "count": 3}],
                        "bounties": {"start": 1.0, "seats": [2.0, 2.0, 4.0, 1.5, 3.0], "elsewhere": 9.0, "paid": 0.5}
                    }
                }),
            ),
        ];
        for (name, exact_flop, cfg_json) in configs {
            let cfg: crate::preflop::PreflopConfig = serde_json::from_value(cfg_json).unwrap();
            let mut s = PreflopSolver::new(cfg, table()).unwrap();
            s.install_leaf_net(Arc::new(constant_net(&pattern(0.04))))
                .unwrap();
            s.install_payout_net(net.clone()).unwrap();
            let st = s.leaf.as_ref().unwrap();
            let got_flops = &st.payout.as_ref().unwrap().flops;
            assert!(
                st.nodes.len() > 20,
                "{name}: expected >20 learned leaves, got {}",
                st.nodes.len()
            );
            for (k, (&node, &seats)) in st.nodes.iter().zip(&st.seats).enumerate() {
                let nd = &s.nodes[node as usize];
                let seats = seats.map(usize::from);
                let icm = s.export_icm(nd, &seats, true).unwrap();
                let stack = seats
                    .iter()
                    .map(|&q| s.cfg.left(q, nd.invested[q]))
                    .fold(f64::MAX, f64::min);
                let want = net.flop(
                    &icm,
                    nd.pot,
                    stack,
                    pot_type_for_raises(nd.raises),
                    stack_off,
                );
                let got = got_flops[k];
                if exact_flop {
                    assert_eq!(got, want, "{name}: leaf {k} mismatch");
                }
                let got_c = net.correction(&got, [&range_a, &range_b], &share);
                let want_c = net.correction(&want, [&range_a, &range_b], &share);
                for (h, (a, b)) in got_c.iter().zip(&want_c).enumerate() {
                    assert!(
                        (a - b).abs() < 1e-6,
                        "{name}: leaf {k} entry {h}: {a} vs {b}"
                    );
                }
            }
        }
    }
}
