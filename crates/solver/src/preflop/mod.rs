//! Multiway preflop solver over a postflop equity-realization model.
//!
//! Solves the configured 2..9-player action tree with modeled continuation
//! payoffs, not a full postflop game. New 3+ player leaves use a fixed coupled
//! deck rank approximation that divides one pot, net of rake. Heads-up keeps
//! the equity table and optional calibrated realization. Legacy saves retain
//! their original pairwise-product payoffs until rebuilt.
//!
//! The 169-class chance model ignores joint card removal. Coupled ranks improve
//! broad-range equity but can still err substantially for overlapping narrow
//! ranges. Multiway continuation is showdown value, not learned postflop EV.
//! DCFR reports each seat's best-response gap against these model payoffs;
//! a small gap is not evidence of an accurate poker model or a Nash equilibrium.

pub mod equity;
pub mod icm;
pub mod multiway;
pub mod three_way;
pub use icm::{Bounties, FieldGroup, IcmConfig, IcmSummary};
pub mod contextual;
pub mod dataset;
pub mod deal;
mod ev_view;
pub use ev_view::PreflopNodeEvs;
pub mod evidence;
pub mod leaf3;
pub mod leaf_fix;
pub mod leaf_icm;
mod leaf_model;
pub mod leaf_total;
pub mod leafnet;
pub mod leafnet_catalog;
mod locks;
pub use locks::FrequencyLock;
pub mod reference;
pub use leaf_model::{FlopLeaf, FlopLeaf3, LeafRefresh, LeafTerminalSums};
mod continuation;
mod pairwise;
pub mod price;
pub use price::Prices;
pub mod removal;
pub mod rnr;
mod seven_deuce;
pub mod shape;
pub use continuation::{ContinuationEstimate, ContinuationPlayerValue};
mod compare;
#[cfg(feature = "preflop-research")]
mod convergence_behavioral_transition;
#[cfg(feature = "preflop-research")]
pub mod convergence_policy_repair;
#[cfg(feature = "preflop-research")]
mod convergence_quality;
#[cfg(feature = "preflop-research")]
mod convergence_refine;
#[cfg(feature = "preflop-research")]
mod convergence_refine_gpu;
#[cfg(feature = "preflop-research")]
pub mod convergence_research;
#[cfg(feature = "card")]
pub mod gpu;
pub use compare::StrategyDistance;
mod save;
#[cfg(feature = "preflop-research")]
pub use convergence_refine_gpu::AncestorResearchState;
pub use save::Measured;
#[cfg(feature = "preflop-research")]
mod convergence_fixed_units;
use std::{
    cell::UnsafeCell,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

#[cfg(feature = "preflop-research")]
pub use convergence_fixed_units::FixedUnitResearchState;
use equity::{class_combos, class_prob, EquityTable, NUM_CLASSES};
use pairwise::pots::{self, Pots};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    side_game::{Gains, SideGame},
    warm::WARM_CLOCK,
};

const KIND_ACTION: u8 = 0;
const KIND_FOLD_WIN: u8 = 1;
const KIND_POT_SHARE: u8 = 2;

// DCFR constants (match the postflop engine: alpha=1.5, beta=0, gamma=2)
const DCFR_ALPHA: f64 = 1.5;
const DCFR_GAMMA: f64 = 2.0;

/// Live straddles other than the single UTG straddle (`utg_straddle`). The
/// amounts are in `posts`; the blinds stay in the last two seats and seat
/// identities never move. The last straddler acts last before the flop;
/// after the flop every seat acts in its usual place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StraddleSetup {
    /// Seats that post a straddle, in the order they post: each amount is at
    /// least double the one before (the first at least double the big blind).
    pub seats: Vec<usize>,
    /// False: the seat after the last straddle acts first and action runs
    /// clockwise from there (re-straddles from UTG, a Mississippi straddle).
    /// True, with one straddle: seat 0 acts first as in an unstraddled hand
    /// and the straddler is passed over, acting after the big blind for the
    /// whole preflop round (the button straddle where UTG starts).
    #[serde(default, skip_serializing_if = "is_false")]
    pub utg_first: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflopConfig {
    /// Seats clockwise from the usual first preflop seat (UTG..BTN,SB,BB).
    /// A live UTG straddle rotates first action, never these seat identities.
    pub positions: Vec<String>,
    /// Starting stack in bb, before antes (the ante is posted on top). With
    /// `stacks` present this is ignored for play; keep it at the deepest stack.
    pub stack: f64,
    /// Per-seat starting stacks in bb, aligned with `positions`. Absent (or
    /// all equal to `stack`) is the equal-stack game; unequal stacks create
    /// all-ins for less, uncalled returns and side pots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stacks: Option<Vec<f64>>,
    /// Blind/straddle posted per seat, aligned with `positions` (counts
    /// toward calling); e.g. [0,0,0,0,0.5,1].
    pub posts: Vec<f64>,
    /// Live UTG straddle at posts[0]; preflop starts at seat 1. Other posts
    /// remain SB/BB in the final two seats. False preserves legacy trees.
    #[serde(default, skip_serializing_if = "is_false")]
    pub utg_straddle: bool,
    /// Every other straddle set-up: several straddles, a straddle from the
    /// button or another seat, either order of action. Absent (every older
    /// game) leaves the tree exactly as `utg_straddle` alone makes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub straddle: Option<StraddleSetup>,
    /// Dead ante per seat (goes to the pot, does not count toward calls).
    #[serde(default)]
    pub ante: f64,
    /// Big blind ante: a dead ante only the big blind (the last seat) pays,
    /// on top of `ante`. Like `ante` it is paid on top of the stack, so the
    /// big blind still has `stack_of` to play with. Zero (the default, and
    /// every older save) leaves the game exactly as it was.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bb_ante: f64,
    /// Splash pot: money the house puts in the pot before the cards are
    /// dealt. No seat pays it, so it is in every node's `pot` and in no
    /// seat's `invested`; whoever wins the hand wins it, a preflop fold-out
    /// included, and it is raked like the rest of the pot. Zero (the
    /// default, and every older save) leaves the game exactly as it was.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub splash: f64,
    /// Allow open-limps / limps behind (calls with no raise pending).
    #[serde(default)]
    pub limp: bool,
    /// Seats that may not limp in a game with limps: with no raise in, they
    /// raise or fold. A stack no bigger than the biggest blind keeps its
    /// all-in call, as without limps, and a raise is called as ever. Empty
    /// (the default, and every older save) leaves the tree exactly as it was.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub no_limp_seats: Vec<usize>,
    /// First-raise TO-amounts in bb (e.g. [2.5] or [2.0, 2.5, 3.0]).
    pub open_raises: Vec<f64>,
    /// Re-raise TO-amount as multiples of the current bet (e.g. [3.0]).
    pub raise_mults: Vec<f64>,
    /// Max raises in total (open counts as the first).
    #[serde(default = "default_max_raises")]
    pub max_raises: u8,
    /// Always offer jam as a raise option.
    #[serde(default)]
    pub add_allin: bool,
    /// A raise TO more than this fraction of the stack becomes a jam.
    #[serde(default = "default_allin_threshold")]
    pub allin_threshold: f64,
    /// Rake in percent (e.g. 5.0) with a cap in bb; taken from pots that see
    /// a flop, and from preflop fold-outs under the rules below.
    #[serde(default)]
    pub rake_pct: f64,
    #[serde(default)]
    pub rake_cap: f64,
    /// The live-cash rule: a pot that ends before the flop is not raked.
    /// False rakes every pot, including a preflop fold-out (the Lab's "Full").
    #[serde(default = "default_true")]
    pub no_flop_no_drop: bool,
    /// GG Network's rule: while no_flop_no_drop is true, a preflop fold-out
    /// is raked once the line had a 3-bet or more. Redundant (and
    /// ignored) when no_flop_no_drop is false, since every pot is raked then.
    #[serde(default, skip_serializing_if = "is_false")]
    pub rake_threebet: bool,
    /// "raw" (R = 1), "static" (positional realization vs SPR), "balanced",
    /// "calibrated" (legacy) or "leafnet" (balanced plus the learned flop
    /// correction, see leaf_model.rs).
    #[serde(default = "default_realization")]
    pub realization: String,
    /// Which leaf net realization "leafnet" uses: None (or "v1") is the
    /// first shipped net; "v4" is the shipped net a new Preflop Lab game
    /// uses, "v3" and "v2" the ones before it; "SNAPSHOT/RUN" is a net the leaf-net harness (tools/leafnet)
    /// exported under its work folder. Kept in saves, so a loaded game is
    /// priced by the net it was solved with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaf_net: Option<String>,
    /// The three-player leaf net that prices a flop three players see
    /// (leaf3.rs), by its shipped name ("v1"): None is none, the check-down
    /// of every game built before that net shipped. Only under realization
    /// "leafnet". With tournament payouts its share of the pot is turned into
    /// prize money as the check-down's is. Kept in saves, so a loaded game is
    /// priced as it was solved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaf_net_3p: Option<String>,
    /// The payout net that corrects the leaf net's flops for tournament
    /// payouts and bounties (leaf_icm.rs), by its shipped name ("v1"): None
    /// is none, the formula alone of every game built before that net
    /// shipped. Only under realization "leafnet" and with tournament
    /// payouts at the default `icm.stack_off` (which it was trained with).
    /// Kept in saves like `leaf_net_3p`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaf_net_icm: Option<String>,
    /// Seats that may never raise: their action menus keep fold/limp/call/check
    /// but drop every raise and jam (prop-player / calling-station constraint
    /// studies). Other seats' menus are unaffected.
    #[serde(default)]
    pub call_only_seats: Vec<usize>,
    /// Seats that may not cold call: facing a raise before they have acted,
    /// they raise or fold. Everything else stays a call: an all-in, a raise
    /// nobody can raise again (or aces would have to fold to it), and any
    /// raise after a limp or a raise of their own. Empty (the default, and
    /// every older save) leaves the tree exactly as it was.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub no_cold_call_seats: Vec<usize>,
    /// Per-seat size-menu overrides (len n when present; an empty inner list
    /// means "use the global menu"). Lets one seat explore a wide sizing menu
    /// while modeled opponents stay pinned to their observed sizes.
    #[serde(default)]
    pub open_raises_by_seat: Option<Vec<Vec<f64>>>,
    #[serde(default)]
    pub raise_mults_by_seat: Option<Vec<Vec<f64>>>,
    /// 4-bets and later; absent preserves the legacy re-raise menu.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fourbet_mults: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fourbet_mults_by_seat: Option<Vec<Vec<f64>>>,
    /// Tournament payouts: when present every terminal pays the change in
    /// Malmuth–Harville prize equity (in bb equivalents) instead of chips.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icm: Option<IcmConfig>,
    /// A side game (stand-up, squid, a prize for one seat): what winning a
    /// pot is worth on top of the pot (`crate::side_game`). It is paid with
    /// every terminal, never raked, and not with tournament payouts. Absent
    /// (every older save) leaves the game exactly as it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_game: Option<SideGame>,
    /// Blockers: condition each opponent's range on the traverser's own two
    /// cards at every terminal (removal.rs), so hands differ in how often
    /// the others fold. Off keeps the independent-class model, and with it
    /// every older save's payoffs. With ICM payouts too since 1.66.0.
    #[serde(default, skip_serializing_if = "is_false")]
    pub card_removal: bool,
    /// Sizes that follow the action so far (all off by default, which keeps
    /// every older tree). Each spot keeps the same number of raise sizes;
    /// only the amounts change.
    ///
    /// Raising over limpers: every open size grows by this many bb for each
    /// limper already in (open 3 with two limpers and 1 here = 5).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub limper_extra: f64,
    /// Re-raising over callers: this share of what the callers of the raise
    /// faced have put in is added on top of the multiple (1 = all of it: 3x
    /// an open of 3 with two callers = 9 + 3 + 3 = 15). Limpers who have
    /// not called the raise are not callers.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub caller_extra: f64,
    /// 3-bet multipliers for a seat that is out of position to the raiser
    /// it faces (acts before that seat on the flop, see `postflop_order`).
    /// None = the same as in position (`raise_mults`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raise_mults_oop: Option<Vec<f64>>,
    /// The same for 4-bets and later. None = `fourbet_mults`, or with that
    /// absent too the 3-bet menu for the seat's position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fourbet_mults_oop: Option<Vec<f64>>,
}

/// The total weight of a range. Eight running sums, as one would have to wait
/// for every addition before the next.
fn reach_mass(reach: &[f32]) -> f32 {
    let (eights, rest) = reach.as_chunks::<8>();
    let mut sums = [0f32; 8];
    for eight in eights {
        for (sum, x) in sums.iter_mut().zip(eight) {
            *sum += x;
        }
    }
    sums.iter().chain(rest).sum()
}

/// Turn each class's weights on the actions (`actions x 169`) into shares of
/// one; a class without any plays every action alike.
fn normalize_actions(weights: &mut [f32]) {
    let mut sum = [0f32; NUM_CLASSES];
    for row in weights.as_chunks::<NUM_CLASSES>().0 {
        for (sum, w) in sum.iter_mut().zip(row) {
            *sum += w;
        }
    }
    let alike = NUM_CLASSES as f32 / weights.len() as f32;
    for row in weights.as_chunks_mut::<NUM_CLASSES>().0 {
        for (w, &sum) in row.iter_mut().zip(&sum) {
            *w = if sum > 1e-12 && sum.is_finite() {
                *w / sum
            } else {
                alike
            };
        }
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}
fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

impl PreflopConfig {
    /// Seat `seat`'s starting stack (bb, before antes).
    #[inline]
    pub fn stack_of(&self, seat: usize) -> f64 {
        match &self.stacks {
            Some(v) => v[seat],
            None => self.stack,
        }
    }
    /// The deepest starting stack at the table.
    pub fn max_stack(&self) -> f64 {
        match &self.stacks {
            Some(v) => v.iter().cloned().fold(f64::MIN, f64::max),
            None => self.stack,
        }
    }

    /// A tournament game that counts bounties.
    pub fn has_bounties(&self) -> bool {
        self.icm.as_ref().is_some_and(|icm| icm.bounties.is_some())
    }
    /// True when some seat's stack differs from another's.
    pub fn unequal_stacks(&self) -> bool {
        self.stacks
            .as_ref()
            .is_some_and(|v| v.iter().any(|&x| x != v[0]))
    }
    /// What only the big blind pays of the dead antes (see `bb_ante`).
    #[inline]
    pub fn bb_extra(&self, seat: usize) -> f64 {
        if seat + 1 == self.positions.len() {
            self.bb_ante
        } else {
            0.0
        }
    }
    /// Seat `seat`'s dead ante: the per-seat ante, plus the big blind ante
    /// for the big blind. A node's `invested` holds it; it never counts
    /// toward matching a bet.
    #[inline]
    pub fn ante_of(&self, seat: usize) -> f64 {
        self.ante + self.bb_extra(seat)
    }
    /// All the dead antes in the pot.
    pub fn ante_total(&self) -> f64 {
        self.ante * self.positions.len() as f64 + self.bb_ante
    }
    pub fn has_ante(&self) -> bool {
        self.ante != 0.0 || self.bb_ante != 0.0
    }
    /// Chips seat `seat` still has behind given its total investment
    /// (`invested` includes the dead ante, which is posted on top of the stack).
    #[inline]
    pub fn left(&self, seat: usize, invested: f64) -> f64 {
        self.stack_of(seat) - invested + self.ante_of(seat)
    }
    /// True with any live straddle.
    pub fn has_straddle(&self) -> bool {
        self.utg_straddle || self.straddle.is_some()
    }
    /// Seats holding a live straddle, in the order they posted.
    pub fn straddle_seats(&self) -> &[usize] {
        match &self.straddle {
            Some(setup) => &setup.seats,
            None if self.utg_straddle => &[0],
            None => &[],
        }
    }
    /// The straddler who is passed over and acts after the big blind
    /// (`StraddleSetup::utg_first`).
    fn late_seat(&self) -> Option<usize> {
        self.straddle
            .as_ref()
            .filter(|setup| setup.utg_first)
            .map(|setup| setup.seats[0])
    }
    pub fn first_to_act(&self) -> usize {
        match &self.straddle {
            Some(setup) if setup.utg_first => 0,
            Some(setup) => (setup.seats[setup.seats.len() - 1] + 1) % self.positions.len(),
            None => usize::from(self.utg_straddle),
        }
    }
    /// The seat whose turn follows `seat`'s before the flop: the next seat
    /// clockwise, except around a straddler who acts after the big blind.
    #[inline]
    pub fn next_to_act(&self, seat: usize) -> usize {
        let n = self.positions.len();
        match self.late_seat() {
            None => (seat + 1) % n,
            Some(late) if seat == late => 0,
            Some(late) if seat + 1 == n => late,
            Some(late) if seat + 1 == late => seat + 2,
            Some(_) => seat + 1,
        }
    }
    /// Every seat in the order they act before the flop.
    pub fn preflop_order(&self) -> Vec<usize> {
        let mut out = vec![self.first_to_act()];
        while out.len() < self.positions.len() {
            out.push(self.next_to_act(out[out.len() - 1]));
        }
        out
    }
    pub fn unraised_winner(&self) -> Option<usize> {
        if self.straddle.is_some() {
            self.preflop_order().last().copied()
        } else if self.utg_straddle {
            Some(0)
        } else {
            self.posts.iter().rposition(|p| *p > 0.0)
        }
    }
    fn posted_blind(&self, seat: usize) -> bool {
        self.posts[seat] > 0.0 && !self.straddle_seats().contains(&seat)
    }
    /// Whether the rules of the game let `actor` limp.
    fn may_limp(&self, actor: usize) -> bool {
        self.limp && !self.no_limp_seats.contains(&actor)
    }
    fn opens_of(&self, actor: usize) -> &[f64] {
        match &self.open_raises_by_seat {
            Some(per) if !per[actor].is_empty() => &per[actor],
            _ => &self.open_raises,
        }
    }
    /// Re-raise multipliers for `actor` facing raise number `raises`. A
    /// seat's own list wins; otherwise `oop` (the seat acts before the
    /// raiser on the flop) picks the out-of-position list when one is set.
    fn mults_of(&self, actor: usize, raises: u8, oop: bool) -> &[f64] {
        if raises >= 2 {
            if let Some(per) = &self.fourbet_mults_by_seat {
                if !per[actor].is_empty() {
                    return &per[actor];
                }
            }
            if oop {
                if let Some(out) = &self.fourbet_mults_oop {
                    return out;
                }
            }
            if let Some(global) = &self.fourbet_mults {
                return global;
            }
        }
        if let Some(per) = &self.raise_mults_by_seat {
            if !per[actor].is_empty() {
                return &per[actor];
            }
        }
        match &self.raise_mults_oop {
            Some(out) if oop => out,
            _ => &self.raise_mults,
        }
    }
    /// Postflop acting order: seats with posts first (SB before BB by post
    /// size), then the rest in seat order (matches standard table layouts).
    /// Heads-up is the exception: the SB IS the button and acts LAST
    /// postflop, so the BB is OOP.
    pub fn postflop_order(&self) -> Vec<usize> {
        let n = self.positions.len();
        if n == 2 {
            let mut out = vec![0usize, 1];
            out.sort_by(|&a, &b| {
                self.posts[b]
                    .partial_cmp(&self.posts[a])
                    .unwrap()
                    .then_with(|| b.cmp(&a))
            }); // Equal blinds: seat 1 is still the BB/OOP.
            return out;
        }
        if self.straddle.is_some() {
            // A straddle buys last action before the flop only: after it
            // the blinds act first and every other seat keeps its place.
            return [n - 2, n - 1].into_iter().chain(0..n - 2).collect();
        }
        let mut blinds: Vec<usize> = (0..n).filter(|&i| self.posts[i] > 0.0).collect();
        blinds.sort_by(|&a, &b| self.posts[a].partial_cmp(&self.posts[b]).unwrap());
        let mut out = blinds.clone();
        out.extend((0..n).filter(|i| !blinds.contains(i)));
        out
    }
    /// True when `seat` is out of position to `other`: it acts before
    /// `other` on the flop and every later street.
    pub fn out_of_position(&self, seat: usize, other: usize) -> bool {
        let order = self.postflop_order();
        let rank = |s: usize| order.iter().position(|&x| x == s);
        rank(seat) < rank(other)
    }
    /// True when any size follows the action (limpers, callers, position).
    /// Such games save in a format older binaries refuse (save.rs).
    pub fn situational_sizing(&self) -> bool {
        self.limper_extra != 0.0
            || self.caller_extra != 0.0
            || self.raise_mults_oop.is_some()
            || self.fourbet_mults_oop.is_some()
    }
}

fn default_max_raises() -> u8 {
    4
}
fn default_allin_threshold() -> f64 {
    0.85
}
fn default_true() -> bool {
    true
}
fn default_realization() -> String {
    "static".to_string()
}
/// "balanced" and "leafnet" share the balanced heads-up pricing; "leafnet"
/// adds the learned correction on top.
pub(crate) fn balanced_family(realization: &str) -> bool {
    realization == "balanced" || realization == "leafnet"
}

/// One situation bucket of a player profile: per-class mass on the passive
/// action, on a raise (at the chosen size), and on the jam; fold gets the
/// remainder. Actions that don't exist at a node degrade sensibly
/// (raise -> jam -> passive -> fold; fold -> passive when checking is free).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BucketPolicy {
    /// Optional non-jam multiples of the current faced raise-to, excluding ante.
    /// Kept separate so old binaries ignore this and retain min/max sizing
    /// instead of reinterpreting a multiplier as an absolute bb amount.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raise_multiples: Vec<(f64, f64)>,
    /// Optional non-jam absolute raise-to amounts (bb) and relative weights.
    /// Mapped to the nearest legal non-jam size in log space; ties go smaller.
    /// Empty retains the legacy min/max rule. Independent of hand conditional on raise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raise_sizes: Vec<(f64, f64)>,
    pub call: Vec<f32>,
    pub raise: Vec<f32>,
    pub jam: Vec<f32>,
    /// "min" | "max" — which raise size this player uses.
    #[serde(default = "default_raise_size")]
    pub raise_size: String,
}
fn default_raise_size() -> String {
    "max".to_string()
}
impl BucketPolicy {
    fn valid_sizing(&self) -> bool {
        (self.raise_sizes.is_empty() || self.raise_multiples.is_empty())
            && self
                .raise_sizes
                .iter()
                .chain(&self.raise_multiples)
                .all(|(size, w)| size.is_finite() && *size > 0.0 && w.is_finite() && *w > 0.0)
            && self
                .raise_sizes
                .iter()
                .chain(&self.raise_multiples)
                .map(|x| x.1)
                .sum::<f64>()
                .is_finite()
    }

    /// Validate a bucket policy sent for a point lock: valid raise-size choice
    /// and distribution, 169 finite non-negative entries per action slice, and
    /// bounded per-class totals.
    pub fn validate_for_lock(&self) -> Result<(), String> {
        if !self.valid_sizing() {
            return Err("invalid or conflicting raise size distributions".into());
        }
        if !matches!(self.raise_size.as_str(), "min" | "max") {
            return Err(format!(
                "raise_size must be \"min\" or \"max\", got {:?}",
                self.raise_size
            ));
        }
        if self.call.len() != NUM_CLASSES
            || self.raise.len() != NUM_CLASSES
            || self.jam.len() != NUM_CLASSES
        {
            return Err(format!(
                "bucket policy needs {NUM_CLASSES}-class call, raise, and jam vectors"
            ));
        }
        if let Some(v) = self
            .call
            .iter()
            .chain(&self.raise)
            .chain(&self.jam)
            .find(|v| !v.is_finite() || **v < 0.0)
        {
            return Err(format!(
                "bucket policy weight must be finite and >= 0, got {v}"
            ));
        }
        for h in 0..NUM_CLASSES {
            let sum = self.call[h] as f64 + self.raise[h] as f64 + self.jam[h] as f64;
            if !sum.is_finite() || sum > 1e9 {
                return Err(format!(
                    "bucket policy weights for {} sum to {sum} (must be finite and <= 1e9)",
                    equity::class_label(h)
                ));
            }
        }
        Ok(())
    }
}

/// A seat's behavioral model: one optional policy per situation bucket
/// (None = the solver plays that bucket normally).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeatProfile {
    pub name: String,
    pub buckets: Vec<Option<BucketPolicy>>,
    /// Size-banded VS_RAISE response: ascending (max_faced_to_bb, policy)
    /// pairs. Facing a SINGLE raise, the first band whose threshold covers
    /// the TO-amount the seat must call is applied (anything above the last
    /// threshold uses the last band); `buckets[BUCKET_VS_RAISE]` stays as
    /// the band-less fallback. Squeeze and re-raise buckets are unaffected.
    /// Defaulted so pre-band profiles and game saves keep loading.
    #[serde(default)]
    pub vs_raise_bands: Option<Vec<(f64, BucketPolicy)>>,
    /// Postflop HUD stats carried with the player (used when a lab spot is
    /// sent to the postflop solver: they compile into node locks there).
    /// Defaulted so pre-2026-07-05 saved profiles keep loading.
    #[serde(default)]
    pub postflop: Option<crate::query::PostflopStats>,
    /// How the player defends AFTER LIMPING (or calling) when a raise comes
    /// in: a policy built over its limp range at the measured after-limping
    /// continue rate (`HudStats::cont_vs_raise_limped`). None = the plain
    /// VS RAISE policy applies (built over all hands, so a junk limp range
    /// mostly folds). Defaulted so older profiles keep loading.
    #[serde(default)]
    pub limp_defense: Option<BucketPolicy>,
    /// Explicit assumptions for responses not covered by measured HUD rates.
    #[serde(default)]
    pub response: Option<ProfileResponse>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProfileResponse {
    /// Immutable experimental inference version; absent retains old saved behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contextual_reraise: Option<String>,
    /// Defense conditioned on first-in limps, separately from over-limps.
    #[serde(default)]
    pub limp_unopened: Option<BucketPolicy>,
    /// Faced TO amount / stack at which responses are learned, not forced.
    /// None retains fully fixed legacy behavior.
    #[serde(default)]
    pub adaptive_from: Option<f64>,
    /// Generation inputs for the editor; metadata, not an additional rule.
    #[serde(default)]
    pub source_stats: Option<HudStats>,
    /// Learned cold response to a re-raise, distinct from previously entered hands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cold_reraise: Option<BucketPolicy>,
    /// A prior raiser facing a 4-bet or later raise. Absent keeps the exact
    /// VS 3-BET+ policy, including any hand edits and measured corrections.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vs_4bet: Option<BucketPolicy>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limp_contexts: Vec<LimpContextPolicy>,
    /// Measured corrections of the answers to a raise, by raiser's seat and
    /// size faced; they act on top of the policies above, edits included.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub raise_tilts: dataset::RaiseTilts,
    /// What a call costs in the raises an answer above is about, as a share of
    /// the pot with the call in it, by situation. An answer listed here moves
    /// with the price (price.rs); one that is not is the same for every size,
    /// as in profiles from before the prices.
    #[serde(default, skip_serializing_if = "Prices::is_empty")]
    pub usual_prices: Prices,
    /// Hand classes the user painted in the editor, by situation: they do what
    /// was painted at every price.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub painted_hands: std::collections::BTreeMap<String, Vec<u8>>,
}

impl ProfileResponse {
    /// Validate the optional extension without tightening the file format
    /// for players saved before the separate response existed.
    pub fn validate_vs_4bet(&self) -> Result<(), String> {
        if let Some(policy) = &self.vs_4bet {
            policy
                .validate_for_lock()
                .map_err(|e| format!("vs_4bet: {e}"))?;
        }
        if let Some(stats) = &self.source_stats {
            validate_fold_to_4bet(stats.fold_to_4bet)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LimpContextPolicy {
    /// 1, 2, or 3 (three or more limpers).
    pub limpers: u8,
    pub free_check: bool,
    pub policy: BucketPolicy,
}

#[derive(Debug, Clone, Serialize)]
pub struct PAction {
    /// "fold" | "check" | "call" | "raise" | "jam"
    pub kind: String,
    /// TO-amount in bb (raises/jams; call amount for calls).
    pub to: f64,
    pub label: String,
}

pub struct PNode {
    pub kind: u8,
    pub actor: u8,
    pub actions: Vec<PAction>,
    pub child_start: u32,
    pub pot: f64,
    pub invested: Vec<f64>,
    pub live: u32,
    pub winner: u8,
    /// pot_share: per-seat realization weight (1.0 under "raw").
    pub r: Vec<f32>,
    /// action nodes: offset into the regret/strategy arenas.
    pub data_off: usize,
    /// Preflop aggressor when this node is reached (255 = limped/unopened).
    pub aggressor: u8,
    /// POT_SHARE terminals: postflop acting order per seat in [-0.5, +0.5]
    /// (empty elsewhere). Feeds the calibrated realization model.
    pub posf: Vec<f32>,
    /// Situation bucket (action nodes; see BUCKET_*).
    pub bucket: u8,
    /// Exact prior raise depth and ever-raised seats, rebuilt from the action history.
    pub raises: u8,
    pub raised: u32,
    /// Action nodes: how the actor came in, its calls and raises so far
    /// (`price::step`, four bits each, the latest lowest). 0 = nothing by choice.
    pub line: u32,
    /// The same with all it faced each time, as one number (`past`).
    pub past: u64,
    /// Action nodes facing a raise: what the call costs (`price::of_call`).
    pub price: f32,
    /// POT_SHARE terminals with side pots: (amount in bb, eligible live-seat
    /// mask) per pot, main pot first, summing to `pot`. Empty when the
    /// terminal has a single pot (always the case with equal stacks).
    pub side_pots: Vec<(f64, u32)>,
}

struct BuildState {
    invested: Vec<f64>,
    folded: u32,
    allin: u32,
    needs: u32,
    to_call: f64,
    last_raise: f64,
    raises: u8,
    raised: u32,
    /// Every seat's calls and raises so far (`PNode::line`, `PNode::past`; the
    /// second is filled in by `build` alone).
    lines: Vec<u32>,
    pasts: Vec<u64>,
    limpers: u8,
    callers: u8,
    /// What the callers of the current raise have put in between them (bb;
    /// a call all-in for less counts for what it is). Back to 0 at a raise.
    call_money: f64,
    next_seat: usize,
    /// Last raiser/jammer so far (255 = nobody — limped or unopened pot).
    aggressor: u8,
    /// The TO amount each seat faced when it last acted (-1 = has not acted).
    /// An all-in for less than a full raise does not reopen raising for a
    /// seat that already acted, unless the raises since add up to a full one.
    acted: Vec<f64>,
}

/// Situation buckets for player profiles (stored per action node).
pub const BUCKET_UNOPENED: u8 = 0;
pub const BUCKET_VS_LIMPS: u8 = 1;
pub const BUCKET_VS_RAISE: u8 = 2;
pub const BUCKET_SQUEEZE: u8 = 3;
/// Facing any re-raise. Cold entry and a prior raiser facing a 4-bet+ can
/// have their own responses without changing the five saved bucket slots.
pub const BUCKET_VS_3BET: u8 = 4;
pub const NUM_BUCKETS: usize = 5;

impl PNode {
    fn raised_vs_4bet(&self) -> bool {
        self.raises >= 3 && self.raised & (1 << self.actor) != 0
    }
}

/// A profile covering every bucket forces the seat's play everywhere —
/// such a seat never needs solved averages.
fn fully_ruled(p: &Option<SeatProfile>) -> bool {
    p.as_ref()
        .map(|prof| {
            prof.response
                .as_ref()
                .and_then(|r| r.adaptive_from)
                .is_none()
                && (0..NUM_BUCKETS).all(|b| prof.buckets.get(b).is_some_and(|x| x.is_some()))
        })
        .unwrap_or(false)
}

pub(crate) fn validate_profiles(profiles: &[Option<SeatProfile>]) -> Result<(), String> {
    for p in profiles.iter().flatten() {
        if p.buckets.len() != NUM_BUCKETS {
            return Err(format!("profiles need {NUM_BUCKETS} buckets"));
        }
        let shaped = |b: &BucketPolicy| {
            b.valid_sizing()
                && b.call.len() == NUM_CLASSES
                && b.raise.len() == NUM_CLASSES
                && b.jam.len() == NUM_CLASSES
                && b.call
                    .iter()
                    .chain(&b.raise)
                    .chain(&b.jam)
                    .all(|v| v.is_finite() && *v >= 0.0)
        };
        if p.response
            .as_ref()
            .and_then(|r| r.adaptive_from)
            .is_some_and(|f| !f.is_finite() || f <= 0.0 || f > 1.0)
        {
            return Err("adaptive_from must be a finite stack fraction in (0, 1]".into());
        }
        if let Some(response) = &p.response {
            response.validate_vs_4bet()?;
            if let Some(version) = &response.contextual_reraise {
                contextual::validate_version(version)?;
            }
            if !dataset::valid_tilts(&response.raise_tilts) {
                return Err("invalid raise tilts".into());
            }
            if !response.usual_prices.valid() {
                return Err("invalid usual prices".into());
            }
            if response
                .painted_hands
                .iter()
                .any(|(key, hands)| !Prices::known(key) || hands.iter().any(|&h| h >= 169))
            {
                return Err("invalid painted hands".into());
            }
            let mut contexts = std::collections::HashSet::new();
            for c in &response.limp_contexts {
                if !(1..=3).contains(&c.limpers)
                    || !contexts.insert((c.limpers, c.free_check))
                    || !shaped(&c.policy)
                {
                    return Err("invalid limp context policy".into());
                }
            }
        }
        for b in p
            .buckets
            .iter()
            .flatten()
            .chain(p.limp_defense.iter())
            .chain(p.response.iter().filter_map(|r| r.limp_unopened.as_ref()))
            .chain(p.response.iter().filter_map(|r| r.cold_reraise.as_ref()))
        {
            if !shaped(b) {
                return Err("bucket policies need 169-class vectors".into());
            }
        }
        if let Some(bands) = &p.vs_raise_bands {
            if bands.is_empty() {
                return Err("vs_raise_bands must not be empty (omit it instead)".into());
            }
            let mut prev = f64::NEG_INFINITY;
            for (max_to, pol) in bands {
                if !max_to.is_finite() || *max_to <= 0.0 {
                    return Err(format!(
                        "vs_raise_bands thresholds must be finite bb amounts > 0, got {max_to}"
                    ));
                }
                if *max_to <= prev {
                    return Err(format!(
                        "vs_raise_bands thresholds must be strictly ascending, got {max_to} after {prev}"
                    ));
                }
                prev = *max_to;
                if !shaped(pol) {
                    return Err("vs_raise_bands policies need 169-class vectors".into());
                }
            }
        }
    }
    Ok(())
}

/// The M5-calibrated realization model: R = clip(dot(features)), fitted
/// from this engine's own postflop solves (m5_spots/fit_phase_c.py). All
/// features are evaluable at a POT_SHARE terminal. NOTE: r_obs was measured
/// as net-of-rake EV over GROSS pot, so this R already embeds the postflop
/// rake drain — calibrated terminals must use the gross pot and skip the
/// separate rake deduction (else rake is charged twice).
#[derive(Debug, Clone)]
pub struct RealizationFit {
    spr_edges: Vec<f64>,
    /// Measured per-class realization (v4: role-standardized at a fixed
    /// facing/init reference mix, equity-curve-shrunk, domination-chained —
    /// see the fitter docstring for why raw in-context means invert ladders).
    class_base: Vec<f32>,
    c0: f32,
    b_pos: f32,
    b_spr: Vec<f32>,
    b_range_eq: f32,
    b_init: f32,
    mult_clip: (f32, f32),
    clip: (f32, f32),
}

impl RealizationFit {
    pub fn load(path: &str) -> Result<RealizationFit, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        let v: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
        if v.get("version").and_then(|x| x.as_i64()) != Some(5) {
            return Err(format!("{path}: expected fit table version 5"));
        }
        let ctx = v.get("ctx").ok_or("missing ctx")?;
        let g = |name: &str| -> Result<f32, String> {
            ctx.get(name)
                .and_then(|x| x.as_f64())
                .map(|x| x as f32)
                .ok_or_else(|| format!("missing ctx coef {name}"))
        };
        let spr_edges: Vec<f64> = v
            .get("spr_edges")
            .and_then(|x| x.as_array())
            .ok_or("missing spr_edges")?
            .iter()
            .filter_map(|x| x.as_f64())
            .collect();
        let nb = spr_edges.len() + 1;
        let class_base: Vec<f32> = v
            .get("class_base")
            .and_then(|x| x.as_array())
            .ok_or("missing class_base")?
            .iter()
            .filter_map(|x| x.as_f64().map(|f| f as f32))
            .collect();
        if class_base.len() != NUM_CLASSES {
            return Err("class_base must have 169 entries".into());
        }
        let pair = |key: &str, dflt: (f32, f32)| -> Result<(f32, f32), String> {
            match v.get(key) {
                None => Ok(dflt),
                Some(x) => {
                    // Err (not panic) on a malformed array so the caller's
                    // calibrated->static fallback still works.
                    let a = x
                        .as_array()
                        .filter(|a| a.len() == 2)
                        .ok_or_else(|| format!("{path}: {key} must be a 2-element array"))?;
                    Ok((
                        a[0].as_f64().unwrap_or(dflt.0 as f64) as f32,
                        a[1].as_f64().unwrap_or(dflt.1 as f64) as f32,
                    ))
                }
            }
        };
        Ok(RealizationFit {
            c0: g("c0")?,
            b_pos: g("pos")?,
            b_spr: (0..nb)
                .map(|i| g(&format!("spr{i}")))
                .collect::<Result<_, _>>()?,
            b_range_eq: g("range_eq")?,
            b_init: g("initiative")?,
            class_base,
            mult_clip: pair("mult_clip", (0.8, 1.25))?,
            clip: pair("clip", (0.2, 2.5))?,
            spr_edges,
        })
    }

    /// The fit REALIZATION_FIT names, else the shipped one.
    pub fn load_default() -> Result<RealizationFit, String> {
        if let Ok(p) = std::env::var("REALIZATION_FIT") {
            return Self::load(&p);
        }
        Self::load(&crate::files::shipped("cache/realization_fit.json").to_string_lossy())
    }

    fn spr_bucket(&self, spr: f64) -> usize {
        for (i, e) in self.spr_edges.iter().enumerate() {
            if spr < *e {
                return i;
            }
        }
        self.spr_edges.len()
    }

    /// Class-independent context multiplier for one seat at a terminal.
    /// KEPT FOR ANALYSIS ONLY — see the engine note: initiative/range-eq
    /// are equilibrium correlates and must not feed back into optimization
    /// (the solver learns to buy the aggressor premium).
    pub fn seat_mult(&self, pos_frac: f32, spr: f64, range_eq: f32, init: f32) -> f32 {
        let m = self.c0
            + self.b_pos * pos_frac
            + self.b_spr[self.spr_bucket(spr)]
            + self.b_range_eq * (range_eq - 0.5)
            + self.b_init * init;
        m.clamp(self.mult_clip.0, self.mult_clip.1)
    }

    /// Full R for class k given a seat multiplier (analysis path).
    pub fn eval(&self, seat_mult: f32, k: usize) -> f32 {
        (self.class_base[k] * seat_mult).clamp(self.clip.0, self.clip.1)
    }

    /// Engine path: measured class base x an externally supplied (causally
    /// sane) positional weight, clipped.
    pub fn class_r(&self, k: usize, pos_weight: f64) -> f64 {
        (self.class_base[k] as f64 * pos_weight).clamp(self.clip.0 as f64, self.clip.1 as f64)
    }

    /// Pairwise relative scores, not a recovered rake-free postflop solve.
    /// Opposite orientations are complements, so every matched pair divides
    /// one pot. A common scale (including a common rake drain) cancels.
    pub fn balanced_share(&self, eq: f32, hero: usize, villain: usize, oop: bool) -> f32 {
        let eq = if hero == villain { 0.5 } else { eq };
        if !oop {
            return 1.0 - self.balanced_share(1.0 - eq, villain, hero, true);
        }
        let a = eq as f64 * self.class_base[hero] as f64 * 0.92;
        let b = (1.0 - eq as f64) * self.class_base[villain] as f64 * 1.08;
        (a / (a + b).max(1e-12)) as f32
    }

    /// Measured per-class realization (169 entries) — the GPU engine uploads
    /// this table and applies `class_r` on-device.
    pub fn class_base(&self) -> &[f32] {
        &self.class_base
    }

    /// (lo, hi) clip applied to the final R.
    pub fn clip(&self) -> (f32, f32) {
        self.clip
    }
}

/// Cold-facing-a-3-bet policy: continue only with the hands the player
/// would 3-bet a single raise with (the VS RAISE raising + jamming slice),
/// and among those split raise vs call the way his VS 3-BET+ policy does.
fn cold_vs_3bet_policy(vs_raise: &BucketPolicy, vs_3bet: &BucketPolicy) -> BucketPolicy {
    let mut out = BucketPolicy {
        raise_multiples: Vec::new(),
        raise_sizes: Vec::new(),
        call: vec![0.0; NUM_CLASSES],
        raise: vec![0.0; NUM_CLASSES],
        jam: vec![0.0; NUM_CLASSES],
        raise_size: vs_3bet.raise_size.clone(),
    };
    for h in 0..NUM_CLASSES {
        let g = |v: &Vec<f32>| v.get(h).copied().unwrap_or(0.0).max(0.0);
        let entered = (g(&vs_raise.raise) + g(&vs_raise.jam)).min(1.0);
        let (c3, r3, j3) = (g(&vs_3bet.call), g(&vs_3bet.raise), g(&vs_3bet.jam));
        let tot = c3 + r3 + j3;
        let (rs, js) = if tot > 1e-9 {
            (r3 / tot, j3 / tot)
        } else {
            (0.0, 0.0)
        };
        out.raise[h] = entered * rs;
        out.jam[h] = entered * js;
        out.call[h] = entered * (1.0 - rs - js).max(0.0);
    }
    out
}

fn bucket_of(st: &BuildState) -> u8 {
    match (st.raises, st.limpers, st.callers) {
        (0, 0, _) => BUCKET_UNOPENED,
        (0, _, _) => BUCKET_VS_LIMPS,
        (1, _, 0) => BUCKET_VS_RAISE,
        (1, _, _) => BUCKET_SQUEEZE,
        _ => BUCKET_VS_3BET,
    }
}

/// Shared-write arena for the parallel traversal. Writes are lock-free and
/// sound because concurrently-processed subtrees are disjoint: every action
/// node belongs to exactly one subtree of the parallel fan-out, so its
/// regret/strategy block is touched by exactly one thread, and reads never
/// cross into a sibling's subtree during the parallel section.
pub(crate) struct Arena(Box<[UnsafeCell<f32>]>);
unsafe impl Sync for Arena {}
impl Arena {
    fn new(n: usize) -> Self {
        let zeros = Box::into_raw(vec![0f32; n].into_boxed_slice());
        // SAFETY: a cell is laid out as the number in it
        Arena(unsafe { Box::from_raw(zeros as *mut [UnsafeCell<f32>]) })
    }
    /// `len` numbers from `at` on. During a parallel section a thread takes
    /// its own block this way: a reference to the whole would claim what the
    /// other threads write.
    #[inline]
    unsafe fn part(&self, at: usize, len: usize) -> &[f32] {
        let cells = &self.0[at..][..len];
        std::slice::from_raw_parts(UnsafeCell::raw_get(cells.as_ptr()), len)
    }
    #[allow(clippy::mut_from_ref)]
    #[inline]
    unsafe fn part_mut(&self, at: usize, len: usize) -> &mut [f32] {
        let cells = &self.0[at..][..len];
        std::slice::from_raw_parts_mut(UnsafeCell::raw_get(cells.as_ptr()), len)
    }
    #[inline]
    unsafe fn slice(&self) -> &[f32] {
        self.part(0, self.0.len())
    }
    #[allow(clippy::mut_from_ref)]
    #[inline]
    unsafe fn slice_mut(&self) -> &mut [f32] {
        self.part_mut(0, self.0.len())
    }
    #[inline]
    unsafe fn add(&self, i: usize, v: f32) {
        *self.0[i].get() += v;
    }
}

/// Fan subtrees across threads down to this depth; below it recursion is
/// sequential (tasks get too small to be worth scheduling).
const PAR_DEPTH: u32 = 7;
/// Why a question about values has no answer when a stop cut it short.
const STOPPED: &str = "stopped before the values were worked out";
/// Regret-based pruning (Brown & Sandholm lineage): zero-mass actions'
/// subtrees are skipped. The traverser's own dead actions still get a full
/// refresh pass every PRUNE_REFRESH iterations so they can revive (DCFR's
/// beta=0 decays their negative regrets toward zero in the meantime).
const PRUNE_REFRESH: u32 = 8;
const PRUNE_WARMUP: u32 = 32;
/// A subtree of fewer nodes is not worth another thread's time.
const TASK_NODES: usize = 50;
/// The least and the most nodes of a subtree whose pots are worked out
/// together (`look_ahead`). In a small one more of the rows of eight stay half
/// empty, a large one keeps the other threads waiting and takes 2 KB a pot.
const LOOK_AHEAD: std::ops::RangeInclusive<usize> = 512..=4096;

/// One seat's way through the tree.
#[derive(Clone, Copy)]
struct Pass<'a> {
    /// The traverser.
    p: usize,
    /// See `traverse`.
    mode: u8,
    /// The nodes of a subtree to look ahead in at once.
    ahead: usize,
    /// The pots below that are worked out already.
    pots: Option<&'a Arc<Pots>>,
}

impl Pass<'_> {
    /// Whether the traverser takes its best action, where it is `free` to.
    fn best(&self, free: bool) -> bool {
        self.mode == 2 || (self.mode == 3 && free)
    }
}

/// What a traversal needs at one node, kept for the next one.
#[derive(Default)]
struct Buffers {
    /// The strategy (`actions x 169`) and the actions left out.
    sigma: Vec<f32>,
    skipped: Vec<bool>,
    /// The actions' values.
    vals: Vec<f32>,
    /// The actor's reach on arrival.
    saved: Vec<f32>,
}

/// The actor's reach after action `a`.
fn scale(reach: &mut [f32], before: &[f32], sigma: &[f32], a: usize) {
    let sigma = &sigma[a * NUM_CLASSES..][..NUM_CLASSES];
    for ((r, before), s) in reach.iter_mut().zip(before).zip(sigma) {
        *r = before * s;
    }
}

/// The ranges of `seats`, each divided by its weight, one after the other.
/// Empty ones are left out.
fn normalized<'a>(
    reaches: &[Vec<f32>],
    seats: u32,
    dists: &'a mut [[f32; NUM_CLASSES]; MAX_SEATS],
) -> &'a [[f32; NUM_CLASSES]] {
    let mut many = 0;
    for (_, reach) in reaches
        .iter()
        .enumerate()
        .filter(|(q, _)| seats & (1 << q) != 0)
    {
        let s = reach_mass(reach);
        if s > 0.0 {
            for (d, &x) in dists[many].iter_mut().zip(reach) {
                *d = x / s;
            }
            many += 1;
        }
    }
    &dists[..many]
}

/// The hero's pre-hero arena blocks (regrets + strategy sums) and the table's
/// iteration count, taken on hero entry so that leaving hero mode — or
/// switching to another hero — puts the seat back on its SOLVED table
/// strategy instead of the max-exploit line it learned while hero.
#[derive(Clone)]
pub(crate) struct HeroBackup {
    pub(crate) seat: usize,
    pub(crate) iteration: u32,
    pub(crate) regrets: Vec<f32>,
    pub(crate) sums: Vec<f32>,
}

pub struct PreflopSolver {
    pub cfg: PreflopConfig,
    pub eq: Arc<EquityTable>,
    pub nodes: Vec<PNode>,
    children: Vec<u32>,
    pub n: usize,
    regrets: Arena,
    strat_sum: Arena,
    arena_len: usize,
    pub iteration: u32,
    /// The point locks changed since the last solve: see
    /// `restart_after_locks`.
    pub(crate) locks_moved: bool,
    /// The same for the TABLE while hero mode is on, where `locks_moved` is
    /// about the hero's own solve: leaving hero mode puts it back.
    pub(crate) table_locks_moved: bool,
    /// Regret-based pruning of zero-mass action subtrees (PREFLOP_PRUNE=0
    /// disables; tests that mirror traversals bit-for-bit turn it off, and
    /// so does the learned realization unless PREFLOP_PRUNE is set: see
    /// install_leaf_net).
    pub prune: bool,
    /// Loaded for calibrated or balanced; fallbacks preserve each model's semantics.
    pub fit: Option<Arc<RealizationFit>>,
    /// Frozen seats play their current average strategy and stop adapting.
    pub seat_frozen: Vec<bool>,
    /// Ruled seats play their profile in covered buckets.
    pub seat_profiles: Vec<Option<SeatProfile>>,
    /// Hero seat while hero mode is on. The hero is exempt from its own
    /// seat profile (a fully-ruled hero could never learn an exploit).
    pub hero: Option<usize>,
    /// Frozen flags as they were before hero mode, restored on exit.
    pre_hero_frozen: Option<Vec<bool>>,
    /// The hero's pre-hero arena blocks, taken on hero entry and restored
    /// on hero exit / hero switch (see `set_hero`).
    hero_backup: Option<HeroBackup>,
    /// Spot-specific locks: node -> exact sigma (na x 169).
    point_locks: std::collections::HashMap<u32, Vec<f32>>,
    point_edits: locks::PointEdits,
    /// Non-empty when "calibrated" was requested but the fit could not be
    /// loaded and the engine priced leaves with the static model instead —
    /// surfaced through /api/preflop/status so the downgrade is never silent.
    pub realization_note: String,
    pub(crate) multiway: Option<Arc<multiway::CoupledDeck>>,
    /// Jointly dealt 3-way showdown table (three_way_table_v1): replaces the
    /// coupled model in pots with exactly three seats.
    pub(crate) three_way: Option<Arc<three_way::ThreeWayTable>>,
    /// What each seat gains when a given seat wins the pot, in a game with a
    /// side game.
    pub(crate) side: Option<Arc<Gains>>,
    /// Per-terminal prize changes when the game has ICM payouts, or chips
    /// and side-game money when it has a side game.
    pub(crate) icm: Option<Arc<icm::IcmTables>>,
    /// The prize for winning with 7-2, in a seven-deuce game. It is paid on
    /// top of the chip values, so such a game has no `side` and no `icm`.
    pub(crate) seven_deuce: Option<Arc<seven_deuce::SevenDeuce>>,
    /// Cooperative stop for long traversals: checked at the parallel
    /// fan-out nodes (depth < PAR_DEPTH), so a stop request aborts a pass
    /// within a fraction of an iteration instead of after a whole one.
    /// Once observed, the rest of that pass writes nothing (see `traverse`).
    stop_flag: Option<Arc<AtomicBool>>,
    /// While a chart's EVs are worked out (`chart_evs`): says when something else
    /// waits for the game. True stops the work like the stop flag does.
    ev_waiter: Option<fn() -> bool>,
    /// Reuses inference across identical contexts without a 169-vector per node.
    /// Hard cap is 16,384 entries (33 MB vector payload); overflow stays correct
    /// by computing an uncached prediction. Old profiles allocate no entries.
    contextual_cache:
        std::sync::RwLock<std::collections::HashMap<ContextualKey, Arc<BucketPolicy>>>,
    /// "Trust the read" in hero mode (see rnr.rs); None = plain hero mode.
    pub(crate) trust: Option<f32>,
    /// The free types' arenas while the dial is active.
    pub(crate) pf_free: Option<Box<rnr::PfFree>>,
    /// Bumped when a new trust level restarts the hero's average (the GPU
    /// engine follows it).
    pub(crate) trust_epoch: u32,
    /// The learned flop correction under realization "leafnet".
    pub(crate) leaf: Option<Box<leaf_model::LeafState>>,
    /// The three-player leaf net's state (leaf3.rs); None unless the game
    /// names a net (`leaf_net_3p`) or the research switch LEAF_NET_3P does.
    pub(crate) leaf3: Option<Box<leaf3::Leaf3State>>,
    /// Pairwise balanced-model shares, filled on first use (see balanced_tables).
    balanced_cache: std::sync::OnceLock<Arc<BalancedTables>>,
    /// The orders in which player models hold on to their hands (price.rs).
    ranks: price::Ranks,
}

/// The balanced model's pairwise shares for every class pair: the
/// symmetrized raw equity, and the relative share for hero out of position
/// and in position. Exactly the values chip_terminal_value used to compute
/// pair by pair, kept by opponent class, `[j * 169 + h]`, as the terminal
/// pricing reads them (pairwise.rs).
pub(crate) struct BalancedTables {
    pub raw_t: Vec<f32>,
    pub rel_t: [Vec<f32>; 2],
}

#[derive(PartialEq, Eq, Hash)]
struct ContextualKey {
    seat: u8,
    entry: contextual::Entry,
    depth: bool,
    pot: u64,
    invested: u64,
    faced: u64,
    stack: u64,
}

impl PreflopSolver {
    pub(super) fn balanced_raw_equity(&self, h: usize, j: usize) -> f32 {
        // Sampling noise must not create/destroy chips, including identical classes.
        if h == j {
            0.5
        } else {
            0.5 * (self.eq.eq(h, j) + (1.0 - self.eq.eq(j, h)))
        }
    }
    /// The balanced pairwise tables, computed once per solver.
    pub(crate) fn balanced_tables(&self) -> &BalancedTables {
        self.balanced_cache.get_or_init(|| {
            let mut raw = vec![0f32; NUM_CLASSES * NUM_CLASSES];
            let mut rel = [raw.clone(), raw.clone()];
            for h in 0..NUM_CLASSES {
                for j in 0..NUM_CLASSES {
                    let eq = self.balanced_raw_equity(h, j);
                    raw[h * NUM_CLASSES + j] = eq;
                    for (side, oop) in [(0, true), (1, false)] {
                        rel[side][h * NUM_CLASSES + j] = self
                            .fit
                            .as_ref()
                            .map_or(eq, |f| f.balanced_share(eq, h, j, oop));
                    }
                }
            }
            let raw_t = pairwise::transposed(&raw);
            let rel_t = [pairwise::transposed(&rel[0]), pairwise::transposed(&rel[1])];
            Arc::new(BalancedTables { raw_t, rel_t })
        })
    }
    /// Heads-up flop leaf values under this solver's realization model, for
    /// scoring the model against solved flops (datagen go/no-go). `ranges[0]`
    /// is out of position. Both players have put `pot / 2` in and have
    /// `behind` left; ranges are per-class frequencies (0..1), as in datagen
    /// examples. Returns each class's value as a fraction of the pot
    /// (pot-share convention, as in datagen examples) per player, out of
    /// position first. Only for a plain two-seat game without ICM.
    pub fn hu_leaf_values(
        &mut self,
        ranges: [&[f32]; 2],
        pot: f64,
        behind: f64,
        rake_pct: f64,
        rake_cap: f64,
    ) -> Result<[Vec<f32>; 2], String> {
        if self.n != 2 || self.pays_beyond_chips() {
            return Err("hu_leaf_values needs a plain two-seat game".into());
        }
        let saved = (
            self.cfg.stack,
            self.cfg.stacks.take(),
            self.cfg.rake_pct,
            self.cfg.rake_cap,
        );
        // both players are given the same chips: no big blind ante here
        let bb_ante = std::mem::take(&mut self.cfg.bb_ante);
        self.cfg.stack = pot / 2.0 + behind - self.cfg.ante;
        self.cfg.rake_pct = rake_pct;
        self.cfg.rake_cap = rake_cap;
        let order = self.postflop_order();
        let (oop, ip) = (order[0], order[1]);
        let live = 0b11u32;
        let invested = vec![pot / 2.0; 2];
        let node = PNode {
            kind: KIND_POT_SHARE,
            actor: 0,
            actions: Vec::new(),
            child_start: 0,
            pot,
            r: self.realization_weights(live, &invested, pot),
            invested,
            live,
            winner: 0,
            data_off: 0,
            aggressor: 255,
            posf: self.pos_fracs(live),
            bucket: 0,
            raises: 0,
            raised: 0,
            line: 0,
            past: 0,
            price: 0.0,
            side_pots: Vec::new(),
        };
        let mut reaches = vec![Vec::new(), Vec::new()];
        for (seat, range) in [(oop, ranges[0]), (ip, ranges[1])] {
            // range weights are per-class frequencies; reaches are combo mass
            let mass: f32 = range
                .iter()
                .enumerate()
                .map(|(k, w)| w * class_prob(k))
                .sum();
            if range.len() != NUM_CLASSES
                || mass.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater)
            {
                (
                    self.cfg.stack,
                    self.cfg.stacks,
                    self.cfg.rake_pct,
                    self.cfg.rake_cap,
                ) = saved;
                self.cfg.bb_ante = bb_ante;
                return Err("each range needs 169 weights with positive mass".into());
            }
            reaches[seat] = range
                .iter()
                .enumerate()
                .map(|(k, w)| w * class_prob(k) / mass)
                .collect();
        }
        self.nodes.push(node);
        let idx = self.nodes.len() - 1;
        let mut out = [vec![0f32; NUM_CLASSES], vec![0f32; NUM_CLASSES]];
        for (k, seat) in [oop, ip].into_iter().enumerate() {
            let mut v = [0f32; NUM_CLASSES];
            self.terminal_value(idx, seat, &reaches, &mut v);
            for h in 0..NUM_CLASSES {
                out[k][h] = ((v[h] as f64 + pot / 2.0) / pot) as f32;
            }
        }
        self.nodes.pop();
        self.cfg.bb_ante = bb_ante;
        (
            self.cfg.stack,
            self.cfg.stacks,
            self.cfg.rake_pct,
            self.cfg.rake_cap,
        ) = saved;
        Ok(out)
    }

    pub fn new(cfg: PreflopConfig, eq: Arc<EquityTable>) -> Result<Self, String> {
        let mut realization_note = String::new();
        let fit = if cfg.realization == "calibrated" || balanced_family(&cfg.realization) {
            match RealizationFit::load_default() {
                Ok(f) => Some(Arc::new(f)),
                Err(e) => {
                    realization_note =
                        format!("realization fit unavailable ({e}) — balanced uses raw equity; legacy calibrated uses positional values");
                    eprintln!("{realization_note}");
                    None
                }
            }
        } else {
            None
        };
        let n = validate(&cfg)?;
        // size pre-check with full numbers (build() re-guards as a backstop)
        let est = estimate_tree(&cfg)?;
        let mb = est.arena_len as f64 * 8.0 / 1e6;
        let (lim_n, lim_mb) = (limit_nodes(), limit_arena_mb());
        if est.truncated || est.nodes > lim_n || mb > lim_mb {
            // name the limit that was actually hit and how to raise it
            let which = if est.truncated || est.nodes > lim_n {
                format!(
                    "{}{} nodes exceeds the {lim_n}-node limit (env PREFLOP_MAX_NODES raises it)",
                    if est.truncated { ">" } else { "~" },
                    est.nodes
                )
            } else {
                format!(
                    "its solver tables need {mb:.0} MB of RAM and this computer can take \
                     {lim_mb:.0} MB right now (env PREFLOP_MAX_ARENA_MB raises it)"
                )
            };
            return Err(format!(
                "preflop tree too large: {which}. Trim open sizes, raise \
                 multipliers, the raise cap, or limps."
            ));
        }
        let side = cfg
            .side_game
            .as_ref()
            .and_then(|game| game.gains(n))
            .map(Arc::new);
        let mut s = PreflopSolver {
            cfg,
            side,
            eq,
            nodes: Vec::new(),
            children: Vec::new(),
            n,
            regrets: Arena::new(0),
            strat_sum: Arena::new(0),
            arena_len: 0,
            iteration: 0,
            locks_moved: false,
            table_locks_moved: false,
            prune: std::env::var("PREFLOP_PRUNE")
                .map(|v| v != "0")
                .unwrap_or(true),
            fit,
            seat_frozen: vec![false; n],
            seat_profiles: vec![None; n],
            hero: None,
            pre_hero_frozen: None,
            hero_backup: None,
            point_locks: std::collections::HashMap::new(),
            point_edits: Default::default(),
            realization_note,
            multiway: Some(multiway::CoupledDeck::shared()),
            three_way: None,
            icm: None,
            seven_deuce: None,
            stop_flag: None,
            ev_waiter: None,
            contextual_cache: Default::default(),
            trust: None,
            pf_free: None,
            trust_epoch: 0,
            leaf: None,
            leaf3: None,
            balanced_cache: Default::default(),
            ranks: Default::default(),
        };
        let init = root_state(&s.cfg, n);
        // limits sampled once — reading /proc/meminfo per action node costs
        // seconds on large builds
        s.build(init, lim_n, lim_mb)?;
        if let Some(icm) = s.cfg.icm.clone() {
            s.icm = Some(Arc::new(icm::IcmTables::build(&s, &icm)));
        } else if let Some(gains) = &s.side {
            s.icm = Some(Arc::new(icm::IcmTables::build_side(&s, gains)));
        }
        s.seven_deuce = seven_deuce::SevenDeuce::build(&s).map(Arc::new);
        if s.cfg.realization == "leafnet" {
            s.install_leaf_model()?;
            s.install_leaf3()?;
        }
        s.regrets = Arena::new(s.arena_len);
        s.strat_sum = Arena::new(s.arena_len);
        Ok(s)
    }

    /// Versioned payoff identity; old saves retain their original model.
    pub fn multiway_equity_model(&self) -> &'static str {
        if self.three_way.is_some() {
            three_way::MODEL
        } else if self.multiway.is_some() {
            multiway::MODEL
        } else {
            "legacy_product"
        }
    }

    /// Only change payoffs before learning. Saved arenas must never be resumed
    /// against a different terminal game.
    pub fn set_multiway_equity_model(&mut self, model: &str) -> Result<(), String> {
        if model != "legacy_product" && model != multiway::MODEL && model != three_way::MODEL {
            return Err(format!("unsupported multiway equity model: {model}"));
        }
        if model == self.multiway_equity_model() {
            return Ok(());
        }
        if self.iteration != 0 {
            return Err("rebuild the game before changing its multiway equity model".into());
        }
        if model == "legacy_product" {
            // the net's correction is added to the multiway model's check-down
            if self.cfg.leaf_net_3p.is_some() {
                return Err(
                    "a game with the three-player leaf net cannot use the legacy multiway model"
                        .into(),
                );
            }
            self.leaf3 = None;
        }
        self.multiway = if model == "legacy_product" {
            None
        } else {
            Some(multiway::CoupledDeck::shared())
        };
        self.three_way = if model == three_way::MODEL {
            Some(three_way::ThreeWayTable::shared())
        } else {
            None
        };
        Ok(())
    }

    /// three_way_table_v1 with a specific table (tests and research use
    /// coarse ones; the production table comes from the cache).
    pub fn set_three_way_table(
        &mut self,
        table: Arc<three_way::ThreeWayTable>,
    ) -> Result<(), String> {
        if self.iteration != 0 {
            return Err("rebuild the game before changing its multiway equity model".into());
        }
        self.multiway = Some(multiway::CoupledDeck::shared());
        self.three_way = Some(table);
        Ok(())
    }

    /// Showdown shares against normalized opponents in a pot with 3+ seats.
    fn multiway_shares<D: AsRef<[f32]>>(
        &self,
        model: &multiway::CoupledDeck,
        opponents: &[D],
    ) -> [f64; NUM_CLASSES] {
        match (&self.three_way, opponents) {
            (Some(table), [a, b]) => table.shares(a.as_ref(), b.as_ref()),
            _ => pots::at_hand(model, opponents).unwrap_or_else(|| {
                #[cfg(test)]
                look_ahead_tests::ALONE.set(look_ahead_tests::ALONE.get() + 1);
                model.equities_ref(opponents)
            }),
        }
    }

    /// Postflop acting order: seats with posts first (SB before BB by post
    /// size), then the rest in seat order (matches standard table layouts).
    /// Heads-up is the exception: the SB IS the button and acts LAST
    /// postflop, so the BB is OOP.
    pub fn postflop_order(&self) -> Vec<usize> {
        self.cfg.postflop_order()
    }

    fn live_count(&self, live: u32) -> usize {
        live.count_ones() as usize
    }

    /// Postflop acting order per live seat as a fraction in [-0.5, +0.5]
    /// (first to act = -0.5, last = +0.5; dead seats 0).
    fn pos_fracs(&self, live: u32) -> Vec<f32> {
        let mut out = vec![0f32; self.n];
        let order = self.postflop_order();
        let live_order: Vec<usize> = order
            .iter()
            .cloned()
            .filter(|&i| live & (1 << i) != 0)
            .collect();
        let m = live_order.len().max(1);
        for (rank, &seat) in live_order.iter().enumerate() {
            out[seat] = if m < 2 {
                0.0
            } else {
                (rank as f64 / (m - 1) as f64 - 0.5) as f32
            };
        }
        out
    }

    /// Whether terminals pay something other than chips alone: tournament
    /// prizes or a side game.
    pub(crate) fn pays_beyond_chips(&self) -> bool {
        self.icm.is_some() || self.seven_deuce.is_some()
    }

    /// Whether money moves besides the pot, to and from players who folded
    /// too: a game with a side game.
    pub(crate) fn has_side_game(&self) -> bool {
        self.side.is_some() || self.seven_deuce.is_some()
    }

    /// What a side game adds to a pot the seats in `live` play for (0
    /// without one): their average gain from winning it instead of losing it.
    pub(crate) fn side_pot_extra(&self, live: u32) -> f64 {
        self.side
            .as_ref()
            .map_or(0.0, |g| crate::side_game::extra_pot(g, live))
    }

    /// The pot at a flop as its players see it, side game included. The leaf
    /// nets are asked about this one: with the same extra for everyone the
    /// hand is a hand with that much more in the pot.
    pub(crate) fn felt_pot(&self, nd: &PNode) -> f64 {
        nd.pot + self.side_pot_extra(nd.live)
    }

    fn realization_weights(&self, live: u32, invested: &[f64], pot: f64) -> Vec<f32> {
        let mut r = vec![0f32; self.n];
        let spr = {
            let mut min_left = f64::MAX;
            for (i, &inv) in invested.iter().enumerate() {
                if live & (1 << i) != 0 {
                    min_left = min_left.min(self.cfg.left(i, inv));
                }
            }
            (min_left / pot).max(0.0)
        };
        let order = self.postflop_order();
        let live_order: Vec<usize> = order
            .iter()
            .cloned()
            .filter(|&i| live & (1 << i) != 0)
            .collect();
        let m = live_order.len().max(1);
        for (rank, &seat) in live_order.iter().enumerate() {
            let w = if self.cfg.realization == "raw" || spr <= 1e-9 || m < 2 {
                1.0
            } else {
                // positional skew: last to act (IP) over-realizes, first
                // under-realizes; grows with SPR, saturating at 8.
                let frac = rank as f64 / (m - 1) as f64 - 0.5; // -0.5 .. +0.5
                1.0 + 0.16 * frac * (spr.min(8.0) / 8.0)
            };
            r[seat] = w as f32;
        }
        r
    }

    fn next_actor(&self, st: &BuildState) -> Option<usize> {
        next_actor_of(&self.cfg, self.n, st)
    }

    fn build(&mut self, st: BuildState, lim_nodes: u64, lim_mb: f64) -> Result<u32, String> {
        let live = ((1u32 << self.n) - 1) & !st.folded;
        let pot = pot_of(&self.cfg, &st.invested);

        // fold-win terminal
        if self.live_count(live) == 1 {
            let winner = live.trailing_zeros() as u8;
            let idx = self.nodes.len() as u32;
            self.nodes.push(PNode {
                kind: KIND_FOLD_WIN,
                actor: winner,
                actions: Vec::new(),
                child_start: 0,
                pot,
                invested: st.invested.clone(),
                live,
                winner,
                r: Vec::new(),
                data_off: 0,
                aggressor: st.aggressor,
                posf: Vec::new(),
                bucket: 0,
                raises: st.raises,
                raised: st.raised,
                line: 0,
                past: 0,
                price: 0.0,
                side_pots: Vec::new(),
            });
            return Ok(idx);
        }

        // action closed -> flop / showdown terminal
        let Some(actor) = self.next_actor(&st) else {
            let idx = self.nodes.len() as u32;
            let (invested, pot, side_pots) = match settle_pots(&self.cfg, &st.invested, live) {
                Some((invested, side_pots)) => {
                    let pot = pot_of(&self.cfg, &invested);
                    (invested, pot, side_pots)
                }
                None => (st.invested.clone(), pot, Vec::new()),
            };
            // a side game makes the pot worth more to those who play for it
            let r = self.realization_weights(live, &invested, pot + self.side_pot_extra(live));
            self.nodes.push(PNode {
                kind: KIND_POT_SHARE,
                actor: 0,
                actions: Vec::new(),
                child_start: 0,
                pot,
                invested,
                live,
                winner: 0,
                r,
                data_off: 0,
                aggressor: st.aggressor,
                posf: self.pos_fracs(live),
                bucket: 0,
                raises: st.raises,
                raised: st.raised,
                line: 0,
                past: 0,
                price: 0.0,
                side_pots,
            });
            return Ok(idx);
        };

        // Transfer action ownership rather than cloning both Strings per
        // action. Trim Vec spare capacity to the old clone's exact length.
        let acts = legal_actions_of(&self.cfg, &st, actor)
            .into_boxed_slice()
            .into_vec();

        let idx = self.nodes.len() as u32;
        let na = acts.len();
        self.nodes.push(PNode {
            kind: KIND_ACTION,
            actor: actor as u8,
            actions: acts,
            child_start: 0,
            pot,
            invested: st.invested.clone(),
            live,
            winner: 0,
            r: Vec::new(),
            data_off: self.arena_len,
            aggressor: st.aggressor,
            posf: Vec::new(),
            bucket: bucket_of(&st),
            raises: st.raises,
            raised: st.raised,
            line: st.lines[actor],
            past: st.pasts[actor],
            price: price::of_call(&self.cfg, &st, actor) as f32,
            side_pots: Vec::new(),
        });
        self.arena_len += na * NUM_CLASSES;
        if self.nodes.len() as u64 > lim_nodes || (self.arena_len as f64 * 8.0 / 1e6) > lim_mb {
            return Err("preflop tree too large; reduce sizes/raise cap or limps".into());
        }

        let mut kids: Vec<u32> = Vec::with_capacity(na);
        for a in 0..na {
            // This borrow ends before recursive build can reallocate nodes.
            let mut ns = next_state_of(
                &self.cfg,
                self.n,
                &st,
                actor,
                &self.nodes[idx as usize].actions[a],
            );
            ns.pasts[actor] = self.past(idx as usize, a);
            kids.push(self.build(ns, lim_nodes, lim_mb)?);
        }
        let cs = self.children.len() as u32;
        self.children.extend(kids);
        self.nodes[idx as usize].child_start = cs;
        Ok(idx)
    }

    // ----- strategies -----

    fn current_strategy(&self, node: usize, sigma: &mut [f32]) {
        let nd = &self.nodes[node];
        // SAFETY: read-only view; concurrent writers only touch other subtrees
        let regrets = unsafe { self.regrets.part(nd.data_off, sigma.len()) };
        for (s, r) in sigma.iter_mut().zip(regrets) {
            *s = r.max(0.0);
        }
        normalize_actions(sigma);
    }

    /// Exact sigma a node is forced to (point lock or seat profile), if any.
    /// The hero is exempt from its own PROFILE (not from point locks): hero
    /// mode computes the seat's free max-exploit line.
    pub(crate) fn forced_sigma(&self, node: usize) -> Option<Vec<f32>> {
        if let Some(l) = self.point_locks.get(&(node as u32)) {
            return Some(l.clone());
        }
        self.profile_sigma(node)
    }

    /// What the acting seat's profile plays at a node it covers.
    fn profile_sigma(&self, node: usize) -> Option<Vec<f32>> {
        let nd = &self.nodes[node];
        if self.hero == Some(nd.actor as usize) {
            return None;
        }
        if let Some(prof) = &self.seat_profiles[nd.actor as usize] {
            if nd.bucket == BUCKET_VS_LIMPS {
                let free = nd.actions.iter().any(|a| a.kind == "check");
                let limpers = (0..self.n)
                    .filter(|&i| {
                        i != nd.actor as usize
                            && nd.invested[i] > self.cfg.posts[i] + self.cfg.ante_of(i) + 1e-9
                    })
                    .count()
                    .clamp(1, 3) as u8;
                if let Some(c) = prof.response.as_ref().and_then(|r| {
                    r.limp_contexts
                        .iter()
                        .find(|c| c.free_check == free && c.limpers == limpers)
                }) {
                    return Some(self.policy_sigma(node, &c.policy));
                }
            }
            if nd.bucket >= BUCKET_VS_RAISE
                && prof
                    .response
                    .as_ref()
                    .and_then(|r| r.adaptive_from)
                    .is_some_and(|f| {
                        self.faced_to(node) + 1e-9 >= self.cfg.stack_of(nd.actor as usize) * f
                    })
            {
                return None;
            }
            if nd.bucket == BUCKET_VS_3BET {
                if let Some(version) = prof
                    .response
                    .as_ref()
                    .and_then(|r| r.contextual_reraise.as_deref())
                {
                    if let Some(policy) = self.contextual_policy(node, version) {
                        let sizing = if self.is_cold(nd) {
                            prof.response
                                .as_ref()
                                .and_then(|r| r.cold_reraise.as_ref())
                                .or_else(|| prof.buckets[BUCKET_VS_3BET as usize].as_ref())
                        } else {
                            prof.buckets[BUCKET_VS_3BET as usize].as_ref()
                        };
                        return Some(self.policy_sigma_with_sizes(
                            node,
                            &policy,
                            sizing.unwrap_or(&policy),
                        ));
                    }
                }
                // Only prior raisers use this range. Cold seats and players
                // who only called never entered through a raising range.
                if nd.raised_vs_4bet() {
                    if let Some(pol) = prof.response.as_ref().and_then(|r| r.vs_4bet.as_ref()) {
                        return Some(self.raise_sigma(node, prof, "vs_4bet", None, pol));
                    }
                }
            }
            // A seat that LIMPED (or called) and now faces a raise plays its
            // limp-defence policy — built over its limp range at the
            // after-limping continue rate — not the cold VS RAISE policy.
            if (nd.bucket == BUCKET_VS_RAISE || nd.bucket == BUCKET_SQUEEZE) && !self.is_cold(nd) {
                let ld = prof
                    .response
                    .as_ref()
                    .and_then(|r| r.limp_unopened.as_ref())
                    .filter(|_| self.first_in(nd))
                    .or(prof.limp_defense.as_ref());
                if let Some(ld) = ld {
                    return Some(self.raise_sigma(node, prof, "limp_defense", None, ld));
                }
            }
            // Size-banded VS_RAISE response: facing a single raise, the band
            // covering the CURRENT faced TO-amount supersedes the single
            // bucket policy (real pools tighten vs big opens; a size-blind
            // policy overvalues large hero sizes in max-exploit studies).
            // Within the band it moves with the price and the raiser's seat.
            // Squeeze and re-raise buckets keep their single policies.
            if nd.bucket == BUCKET_VS_RAISE {
                if let Some(bands) = prof.vs_raise_bands.as_ref().filter(|b| !b.is_empty()) {
                    let faced = self.faced_to(node);
                    let k = bands
                        .iter()
                        .position(|(max_to, _)| faced <= *max_to + 1e-9)
                        .unwrap_or(bands.len() - 1);
                    let (max_to, pol) = &bands[k];
                    let band = Some((k, *max_to));
                    return Some(self.raise_sigma(node, prof, "raise", band, pol));
                }
            }
            if let Some(pol) = prof
                .buckets
                .get(nd.bucket as usize)
                .and_then(|b| b.as_ref())
            {
                // VS 3-BET+ is written for a player who RAISED and now faces a
                // re-raise ("1 - fold-to-3bet" of the hands he raised with).
                // A seat that has not put a chip in yet and faces a raise plus
                // a re-raise COLD must first have entered: gate the policy by
                // the hands he would 3-bet a single raise with. Applying the
                // flat continue rate to his whole starting range made a 40/30
                // player cold-call 3-bets with 70% of all hands.
                if nd.bucket == BUCKET_VS_3BET && self.is_cold(nd) {
                    if let Some(p) = prof.response.as_ref().and_then(|r| r.cold_reraise.as_ref()) {
                        return Some(self.raise_sigma(node, prof, "cold_reraise", None, p));
                    }
                    if let Some(vr) = prof
                        .buckets
                        .get(BUCKET_VS_RAISE as usize)
                        .and_then(|b| b.as_ref())
                    {
                        return Some(self.policy_sigma(node, &cold_vs_3bet_policy(vr, pol)));
                    }
                }
                let key = match nd.bucket {
                    BUCKET_VS_RAISE => "raise",
                    BUCKET_SQUEEZE => "squeeze",
                    BUCKET_VS_3BET => "reraise",
                    _ => "",
                };
                return Some(self.raise_sigma(node, prof, key, None, pol));
            }
        }
        None
    }

    /// `policy_sigma` for an answer to a raise: a profile that measured how the
    /// answer moves with the raiser's seat and the size plays the moved policy,
    /// any other one moves with what the call costs. `band`: which size band of
    /// the profile the policy is, and its bound.
    fn raise_sigma(
        &self,
        node: usize,
        prof: &SeatProfile,
        key: &str,
        band: Option<(usize, f64)>,
        pol: &BucketPolicy,
    ) -> Vec<f32> {
        if let Some((table, spot)) = self.raise_tilt(node, prof, key) {
            return self.policy_sigma(node, &dataset::tilt(pol, table, &spot));
        }
        match self.at_price(node, prof, key, band, pol) {
            Some(moved) => self.policy_sigma(node, &moved.policy),
            None => self.policy_sigma(node, pol),
        }
    }

    fn raise_tilt<'a>(
        &self,
        node: usize,
        prof: &'a SeatProfile,
        key: &str,
    ) -> Option<(&'a [f32], dataset::RaiseSpot)> {
        let table = prof.response.as_ref()?.raise_tilts.get(key)?;
        let nd = &self.nodes[node];
        let (seat, raiser) = (nd.actor as usize, nd.aggressor as usize);
        if raiser >= self.n {
            return None;
        }
        let spot = dataset::RaiseSpot {
            heads_up: self.n == 2,
            role: dataset::DatasetModel::role_of(&self.cfg, seat),
            raiser: dataset::DatasetModel::role_of(&self.cfg, raiser),
            faced: self.faced_to(node).min(self.cfg.stack_of(seat)),
            effective: self.plays_for(node),
        };
        Some((table, spot))
    }

    /// The smaller of the actor's stack and the biggest other live one.
    fn plays_for(&self, node: usize) -> f64 {
        let nd = &self.nodes[node];
        let covers = (0..self.n)
            .filter(|&i| i != nd.actor as usize && nd.live & (1 << i) != 0)
            .map(|i| self.cfg.stack_of(i))
            .fold(0.0, f64::max);
        self.cfg.stack_of(nd.actor as usize).min(covers)
    }

    /// Whether the actor's first chips went in with nobody else in: a limper who
    /// is raised plays another range than one who limped behind.
    fn first_in(&self, nd: &PNode) -> bool {
        matches!(price::steps(nd.line).next(), Some((BUCKET_UNOPENED, _)))
    }

    /// The actor has put nothing in voluntarily yet (blind/ante only).
    fn is_cold(&self, nd: &PNode) -> bool {
        let a = nd.actor as usize;
        nd.invested[a] <= self.cfg.posts[a] + self.cfg.ante_of(a) + 1e-9
    }

    /// TO-amount (bb) the actor at `node` must call: the call action carries
    /// the build state's `to_call` verbatim. Fallback (a menu with no call
    /// can't occur at a VS_RAISE node, but stay total): the biggest live
    /// investment is the raiser's TO plus the dead ante.
    fn faced_to(&self, node: usize) -> f64 {
        let nd = &self.nodes[node];
        nd.actions
            .iter()
            .find(|a| a.kind == "call")
            .map(|a| a.to)
            .unwrap_or_else(|| {
                // the big blind's own ante is not part of what anyone bet
                (0..self.n)
                    .map(|i| nd.invested[i] - self.cfg.bb_extra(i))
                    .fold(0.0, f64::max)
                    - self.cfg.ante
            })
    }

    pub fn contextual_input(&self, node: usize) -> Option<contextual::ContextualInput> {
        let nd = self.nodes.get(node)?;
        if nd.kind != KIND_ACTION || nd.bucket != BUCKET_VS_3BET {
            return None;
        }
        Some(contextual::ContextualInput {
            entry: if nd.raised & (1 << nd.actor) != 0 {
                contextual::Entry::Raised
            } else if self.is_cold(nd) {
                contextual::Entry::Cold
            } else {
                contextual::Entry::Called
            },
            raises: nd.raises,
            pot: nd.pot,
            invested: nd.invested[nd.actor as usize] - self.cfg.ante_of(nd.actor as usize),
            to_call: self.faced_to(node),
        })
    }

    fn contextual_policy(&self, node: usize, version: &str) -> Option<Arc<BucketPolicy>> {
        // No note allocation on the traversal path, including unsupported games.
        if version != contextual::MODEL_ID || !contextual::is_supported(&self.cfg) {
            return None;
        }
        let input = self.contextual_input(node)?;
        let seat = self.nodes[node].actor;
        let key = ContextualKey {
            seat,
            entry: input.entry,
            depth: input.raises >= 3,
            pot: input.pot.to_bits(),
            invested: input.invested.to_bits(),
            faced: input.to_call.to_bits(),
            stack: self.cfg.stack_of(seat as usize).to_bits(),
        };
        if let Some(policy) = self.contextual_cache.read().unwrap().get(&key) {
            return Some(policy.clone());
        }
        let policy = Arc::new(
            contextual::predict(version, &self.cfg, seat as usize, &input)
                .ok()?
                .policy?,
        );
        let mut cache = self.contextual_cache.write().unwrap();
        if cache.len() < 16_384 {
            cache.entry(key).or_insert_with(|| policy.clone());
        }
        Some(policy)
    }

    /// Diagnostic count; profiles absent/outside source support consume no cache.
    pub fn contextual_cache_entries(&self) -> usize {
        self.contextual_cache.read().unwrap().len()
    }

    pub fn contextual_status(&self, node: usize) -> Option<contextual::ContextualStatus> {
        let nd = self.nodes.get(node)?;
        let profile = self.seat_profiles.get(nd.actor as usize)?.as_ref()?;
        let response = profile.response.as_ref()?;
        let version = response.contextual_reraise.as_ref()?;
        let context = self.contextual_input(node)?;
        let remaining = self.cfg.stack_of(nd.actor as usize) - context.invested;
        let call = (context.to_call - context.invested).min(remaining);
        let nominal_price = Some(call / (context.pot + call));
        let override_note = if self.point_locks.contains_key(&(node as u32)) {
            Some("Point lock takes precedence over the contextual model.".into())
        } else if self.hero == Some(nd.actor as usize) {
            Some(
                "Hero mode learns its response instead of using its contextual opponent model."
                    .into(),
            )
        } else if response
            .adaptive_from
            .is_some_and(|f| context.to_call + 1e-9 >= self.cfg.stack_of(nd.actor as usize) * f)
        {
            Some(format!("Adaptive response: faced amount is at least {:.0}% of stack; the solver learns this response instead of forcing the contextual model.",response.adaptive_from.unwrap()*100.0))
        } else {
            contextual::support_note(&self.cfg)
        };
        if let Some(note) = override_note {
            return Some(contextual::ContextualStatus {
                version: version.clone(),
                active: false,
                context,
                nominal_price,
                note,
            });
        }
        let prediction = contextual::predict(version, &self.cfg, nd.actor as usize, &context);
        let (active,note) = match prediction {
            Ok(p) => (p.policy.is_some(),p.note),
            Err(e) => (false,format!("Contextual prediction unavailable ({e}); using the saved non-contextual policy.")),
        };
        Some(contextual::ContextualStatus {
            version: version.clone(),
            active,
            context,
            nominal_price,
            note,
        })
    }

    /// Compile a bucket policy into this node's concrete action menu.
    fn policy_sigma(&self, node: usize, pol: &BucketPolicy) -> Vec<f32> {
        self.policy_sigma_with_sizes(node, pol, pol)
    }

    fn policy_sigma_with_sizes(
        &self,
        node: usize,
        pol: &BucketPolicy,
        sizing: &BucketPolicy,
    ) -> Vec<f32> {
        let nd = &self.nodes[node];
        let na = nd.actions.len();
        let (mut i_fold, mut i_pass, mut i_jam) = (None, None, None);
        let mut raises: Vec<(f64, usize)> = Vec::new();
        for (i, a) in nd.actions.iter().enumerate() {
            match a.kind.as_str() {
                "fold" => i_fold = Some(i),
                "check" | "call" => i_pass = Some(i),
                "raise" => raises.push((a.to, i)),
                _ => i_jam = Some(i),
            }
        }
        raises.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        let i_raise = if raises.is_empty() {
            None
        } else if sizing.raise_size == "min" {
            Some(raises[0].1)
        } else {
            Some(raises[raises.len() - 1].1)
        };
        let mut raise_weights = vec![0.0f64; na];
        let multiples = !sizing.raise_multiples.is_empty();
        let samples = if multiples {
            &sizing.raise_multiples
        } else {
            &sizing.raise_sizes
        };
        if !raises.is_empty() && !samples.is_empty() {
            let previous = if multiples { self.faced_to(node) } else { 1.0 };
            for &(size, weight) in samples {
                let target = raises
                    .iter()
                    .min_by(|a, b| {
                        // Work in log space without multiplying potentially large
                        // finite amounts. Size samples never map directly to jams.
                        let distance = |to: f64| {
                            let ratio = (to / previous) / size;
                            if ratio.is_finite() && ratio > 0.0 {
                                ratio.ln().abs()
                            } else {
                                (to.ln() - size.ln() - previous.ln()).abs()
                            }
                        };
                        distance(a.0)
                            .total_cmp(&distance(b.0))
                            .then(a.0.total_cmp(&b.0))
                    })
                    .unwrap()
                    .1;
                raise_weights[target] += weight;
            }
            let total: f64 = raise_weights.iter().sum();
            for w in &mut raise_weights {
                *w /= total;
            }
        }
        let distributed_raise = raise_weights.iter().any(|w| *w > 0.0);
        let jam_t = i_jam.or(i_raise).or(i_pass).or(i_fold);
        let raise_t = i_raise.or(i_jam).or(i_pass).or(i_fold);
        let pass_t = i_pass.or(i_fold); // raise-or-fold spot: passive mass folds
        let fold_t = i_fold.or(i_pass); // free check: fold mass checks
        let mut sigma = vec![0f32; na * NUM_CLASSES];
        for h in 0..NUM_CLASSES {
            let mut r = pol.raise.get(h).copied().unwrap_or(0.0).max(0.0) as f64;
            let mut j = pol.jam.get(h).copied().unwrap_or(0.0).max(0.0) as f64;
            let mut c = pol.call.get(h).copied().unwrap_or(0.0).max(0.0) as f64;
            let sum = r + j + c;
            if sum > 1.0 {
                r /= sum;
                j /= sum;
                c /= sum;
            }
            let f = (1.0 - (r + j + c)).max(0.0);
            if distributed_raise {
                for a in 0..na {
                    sigma[a * NUM_CLASSES + h] += (r * raise_weights[a]) as f32;
                }
            }
            for (target, mass) in [
                (raise_t, if distributed_raise { 0.0 } else { r }),
                (jam_t, j),
                (pass_t, c),
                (fold_t, f),
            ] {
                if let Some(a) = target {
                    if mass > 0.0 {
                        sigma[a * NUM_CLASSES + h] += mass as f32;
                    }
                }
            }
            let tot: f64 = (0..na).map(|a| sigma[a * NUM_CLASSES + h] as f64).sum();
            if tot > 1e-9 {
                for a in 0..na {
                    sigma[a * NUM_CLASSES + h] = (sigma[a * NUM_CLASSES + h] as f64 / tot) as f32;
                }
            } else {
                let a = i_fold.or(i_pass).unwrap_or(0);
                sigma[a * NUM_CLASSES + h] = 1.0;
            }
        }
        sigma
    }

    /// True when any seat is frozen/ruled or a point lock exists.
    pub fn has_overrides(&self) -> bool {
        !self.point_locks.is_empty()
            || self.seat_frozen.iter().any(|&f| f)
            || self.seat_profiles.iter().any(|p| p.is_some())
    }

    /// Whether the strategies are the game's own: nobody's input shaped them,
    /// not even a lock that was taken off and not solved without since.
    pub fn is_plain_solve(&self) -> bool {
        !self.has_overrides() && self.hero.is_none() && !self.locks_moved()
    }

    /// Adaptive profiles converge within their fixed ordinary-action rules,
    /// and a seat with a point lock within its lock: what the lock costs it is
    /// not something the solve can win back, and counted as a gap it would keep
    /// every such solve from its target. Legacy fixed/frozen seats still report
    /// unrestricted bleed.
    pub(crate) fn constrained_br(&self, p: usize) -> bool {
        let locked = |n: &u32| self.nodes[*n as usize].actor as usize == p;
        let adaptive = || {
            self.hero != Some(p)
                && self.seat_profiles[p]
                    .as_ref()
                    .and_then(|p| p.response.as_ref())
                    .and_then(|r| r.adaptive_from)
                    .is_some()
        };
        !self.seat_frozen[p]
            && (adaptive() || (!self.seat_static(p) && self.point_locks.keys().any(locked)))
    }

    /// Seats with learning decisions, including adaptive profile responses.
    pub fn live_seats(&self) -> Vec<bool> {
        if let Some(live) = self.rnr_live() {
            return live;
        }
        (0..self.n)
            .map(|i| {
                !self.seat_frozen[i]
                    && (self.hero == Some(i) || !fully_ruled(&self.seat_profiles[i]))
            })
            .collect()
    }

    /// Explicit table freezes, excluding the temporary HERO mask.
    pub fn table_frozen(&self) -> &[bool] {
        self.pre_hero_frozen.as_deref().unwrap_or(&self.seat_frozen)
    }

    /// Apply the table model: which seats are frozen, which play profiles.
    pub fn set_table(
        &mut self,
        frozen: Vec<bool>,
        profiles: Vec<Option<SeatProfile>>,
    ) -> Result<(), String> {
        self.set_table_impl(frozen, profiles, true)
    }

    /// `set_table` that KEEPS the learned strategy sums: for evaluating a
    /// strategy solved against one table against another (cross-exploit
    /// studies). Not for RE-SOLVE, which must start fresh (see below).
    pub fn set_table_keep(
        &mut self,
        frozen: Vec<bool>,
        profiles: Vec<Option<SeatProfile>>,
    ) -> Result<(), String> {
        self.set_table_impl(frozen, profiles, false)
    }

    fn set_table_impl(
        &mut self,
        frozen: Vec<bool>,
        profiles: Vec<Option<SeatProfile>>,
        reset: bool,
    ) -> Result<(), String> {
        if frozen.len() != self.n || profiles.len() != self.n {
            return Err("frozen/profiles must have one entry per seat".into());
        }
        validate_profiles(&profiles)?;
        // The TABLE's own frozen flags and iteration count. While hero mode
        // is on, `seat_frozen` holds the hero-induced mask (everyone but the
        // hero) and `iteration` counts the hero's exploit iterations; the
        // table's flags live in `pre_hero_frozen` and its count in the hero
        // backup. Compare against THOSE, or every tendencies-only re-send
        // made in hero mode (SAVE GAME, SOLVE, a no-op APPLY) reads as a
        // changed table and wipes the whole solve.
        let table_frozen = self.table_frozen().to_vec();
        let held: Vec<usize> = (0..self.n)
            .filter(|&i| frozen[i] && !table_frozen[i])
            .collect();
        // Freezing a seat pins it to its CURRENT average strategy. A seat that
        // a profile ruled never accumulated strategy mass at its forced nodes
        // (forced nodes are not learned), so "Frozen (as solved)" used to pin
        // such a seat to average_strategy's uniform fallback — silently, and
        // every other seat then exploited a random opponent. Validate every
        // seat BEFORE anything changes so a rejected call leaves the game, a
        // hero's solve included, as it was; a seat with no mass anywhere and no
        // forced node to pin (never solved as a live seat) is refused, as before.
        for &i in &held {
            let plays = fully_ruled(&profiles[i]) || self.table_plays(i);
            if !plays && !self.seat_has_average(i) {
                return Err(format!(
                    "solve first — seat {} has no solved strategy to freeze (freezing it now would pin a uniform random strategy)",
                    self.cfg.positions[i]
                ));
            }
        }
        // Re-applying an UNCHANGED table must not throw work away; a CHANGED
        // one must: without a reset, RE-SOLVE inherits the old table's
        // strategy-sum mass and the displayed averages barely move (DCFR's
        // old weight only decays as (T/(T+k))^2 — from iter 1000, 200 fresh
        // iterations still show 64% of the old strategy). Postflop tendencies
        // ride along for export only — they never touch the preflop solve —
        // and the profile name is cosmetic, so both are compared stripped.
        let strip = |ps: &[Option<SeatProfile>]| -> Vec<Option<SeatProfile>> {
            ps.iter()
                .map(|p| {
                    p.as_ref().map(|p| {
                        let mut q = p.clone();
                        q.name.clear();
                        q.postflop = None;
                        if let Some(r) = &mut q.response {
                            r.source_stats = None;
                        }
                        q
                    })
                })
                .collect()
        };
        let same = frozen == table_frozen
            && serde_json::to_string(&strip(&profiles)).ok()
                == serde_json::to_string(&strip(&self.seat_profiles)).ok();
        if same {
            // Unchanged table: hero mode (if any) and every arena stay as
            // they are; only the profile copies are refreshed so saves and
            // exports carry the edited tendencies / names.
            self.seat_profiles = profiles;
            return Ok(());
        }
        // The hero's own seat is held as the table has it, not at its best
        // reply (or, right after HERO was set, at nothing). Only where the
        // table has no play for it, its best reply stays: when every other
        // seat follows a profile HERO needs no solve before it, and its own
        // is then the one there is.
        if let Some(h) = self.hero.filter(|h| held.contains(h)) {
            if self.table_plays(h) {
                self.set_hero(None)?;
            }
        }
        let who: Vec<bool> = (0..self.n).map(|i| held.contains(&i)).collect();
        self.settle_averages(&who);
        for &i in &held {
            if self.seat_profiles[i].is_some() {
                self.pin_forced_nodes(i);
            }
        }
        // A changed table supersedes hero mode. It is left WITHOUT restoring
        // the hero's pre-hero blocks: everything resets below anyway.
        self.hero = None;
        self.pre_hero_frozen = None;
        self.hero_backup = None;
        self.seat_frozen = frozen;
        self.seat_profiles = profiles;
        if reset {
            self.reset_learning();
        } else {
            self.locks_moved |= std::mem::take(&mut self.table_locks_moved);
            self.leaf_mark_moved();
        }
        Ok(())
    }

    /// Snapshot both arenas (regrets, strategy sums) — debugging and
    /// GPU-equivalence tooling.
    pub fn arena_snapshot(&self) -> (Vec<f32>, Vec<f32>) {
        // SAFETY: &self with no traversal running (callers hold the solver)
        unsafe {
            (
                self.regrets.slice().to_vec(),
                self.strat_sum.slice().to_vec(),
            )
        }
    }

    /// Wipe the learning state so a changed table converges fresh. Frozen
    /// seats keep their strategy sums — that average IS their play.
    fn reset_learning(&mut self) {
        // SAFETY: &mut self — no traversal is running
        unsafe {
            for r in self.regrets.slice_mut().iter_mut() {
                *r = 0.0;
            }
            let ss = self.strat_sum.slice_mut();
            for node in &self.nodes {
                if node.kind != KIND_ACTION || self.seat_frozen[node.actor as usize] {
                    continue;
                }
                let len = node.actions.len() * NUM_CLASSES;
                for v in &mut ss[node.data_off..node.data_off + len] {
                    *v = 0.0;
                }
            }
        }
        self.iteration = 0;
        self.locks_moved = false;
        self.table_locks_moved = false;
        self.leaf_reset();
    }

    /// Have the point locks changed since the last solve?
    pub fn locks_moved(&self) -> bool {
        self.locks_moved
    }

    /// The change of the point locks needs no restart: the solve goes on as
    /// it is.
    pub fn accept_locks(&mut self) {
        self.locks_moved = false;
    }

    /// A solve consumed the restart flag but could not publish an answer.
    /// Retain the pending edit through a save/load and the next solve.
    pub fn defer_lock_check(&mut self) {
        self.locks_moved = true;
    }

    /// Go on after the point locks changed, as `Solver::restart_after_locks`
    /// does after the flop: what was learned is a good start for the new
    /// game, but the averages answer the old one, and the new answer would
    /// have to outweigh every round of it. So they count as `WARM_CLOCK`
    /// rounds from here on, the discount clock with them. Frozen seats keep
    /// their sums: that average IS their play (see `reset_learning`).
    ///
    /// Leaves a solve alone that is too young to have much to outweigh, or
    /// whose locks did not change. Otherwise returns what the averages were
    /// scaled by, for a card that holds them too (`PreflopGpu::scale_averages`).
    pub fn restart_after_locks(&mut self) -> Option<f32> {
        if !std::mem::take(&mut self.locks_moved) || self.iteration <= WARM_CLOCK {
            return None;
        }
        let keep = WARM_CLOCK as f32 / self.iteration as f32;
        // SAFETY: &mut self, no traversal is running
        let sums = unsafe { self.strat_sum.slice_mut() };
        for node in &self.nodes {
            if node.kind != KIND_ACTION || self.seat_frozen[node.actor as usize] {
                continue;
            }
            let len = node.actions.len() * NUM_CLASSES;
            for v in &mut sums[node.data_off..node.data_off + len] {
                *v *= keep;
            }
        }
        // the trust dial's free types learn beside their frozen seats
        if let Some(free) = self.pf_free.as_ref() {
            // SAFETY: &mut self, no traversal is running
            let sums = unsafe { free.strat.slice_mut() };
            sums.iter_mut().for_each(|v| *v *= keep);
        }
        self.iteration = WARM_CLOCK;
        // round numbers come round again: none of them names these averages
        self.leaf_mark_moved();
        Some(keep)
    }

    /// Freeze everyone but `seat` (hero max-exploit mode). Entering hero
    /// mode backs up the hero's own arena blocks and resets its learning so
    /// the exploit chart converges fresh instead of blending into the old
    /// equilibrium average, and exempts the hero from its own seat profile
    /// (a fully-ruled hero could never learn — the "exploit" would be the
    /// profile itself). Leaving hero mode — or switching to another hero —
    /// restores the previous hero's pre-hero blocks and the table's
    /// iteration count, so that seat is frozen (or solved on) at its SOLVED
    /// table strategy, never at the max-exploit line it learned as hero;
    /// leaving also restores the frozen flags the table had before. A seat
    /// the TABLE froze (pinned "as solved") is refused as hero unless fully
    /// ruled — the entry reset would wipe the pinned average.
    pub fn set_hero(&mut self, seat: Option<usize>) -> Result<(), String> {
        match seat {
            Some(h) if h >= self.n => Err("no such seat".into()),
            // already the hero: nothing to redo (a no-op re-apply must not
            // zero the exploit solve again)
            Some(h) if self.hero == Some(h) => Ok(()),
            Some(h) => {
                // Check the TABLE's flags (pre_hero_frozen while hero mode is
                // active — every villain is hero-frozen, and switching hero
                // must stay legal). A fully-ruled seat is exempt, as in
                // set_table: its profile forces every node.
                let table_frozen = self.table_frozen();
                if self.seat_profiles.iter().enumerate().any(|(i, p)| {
                    i != h
                        && !table_frozen[i]
                        && p.as_ref()
                            .and_then(|p| p.response.as_ref())
                            .and_then(|r| r.adaptive_from)
                            .is_some()
                }) {
                    return Err("adaptive profiles need joint solving: leave HERO off and set your target seat to Solver".into());
                }
                if table_frozen[h] && !fully_ruled(&self.seat_profiles[h]) {
                    return Err(format!(
                        "seat {} is frozen — unfreeze it before making it hero; hero mode would discard its pinned average",
                        self.cfg.positions[h]
                    ));
                }
                // freezing an unsolved, unmodeled seat = uniform random play.
                // The TABLE's iteration count is what matters: in hero mode
                // `iteration` counts the hero's exploit iterations.
                let table_iter = self
                    .hero_backup
                    .as_ref()
                    .map(|b| b.iteration)
                    .unwrap_or(self.iteration);
                if table_iter == 0 {
                    for i in 0..self.n {
                        if i != h && !table_frozen[i] && !fully_ruled(&self.seat_profiles[i]) {
                            return Err("solve the table first — hero mode freezes the other seats at their CURRENT strategies, which are uniform random before a solve".into());
                        }
                    }
                }
                if self.hero.is_none() {
                    self.pre_hero_frozen = Some(self.seat_frozen.clone());
                    // the table has not been solved with these locks yet
                    self.table_locks_moved = self.locks_moved;
                } else {
                    // hero switch: the outgoing hero goes back on its solved
                    // table strategy before it is frozen for the new hero
                    self.restore_hero_backup();
                }
                self.hero_backup = Some(self.snapshot_seat(h, table_iter));
                self.seat_frozen = (0..self.n).map(|i| i != h).collect();
                self.settle_averages(&self.seat_frozen.clone());
                self.hero = Some(h);
                self.zero_seat_blocks(h);
                self.iteration = 0;
                self.locks_moved = false;
                self.leaf_mark_moved();
                Ok(())
            }
            None => {
                if self.hero.is_some() {
                    // back on the solved table strategy and the table's
                    // iteration count, so RE-SOLVE continues the equilibrium
                    // rather than the exploit line
                    self.restore_hero_backup();
                    self.seat_frozen = self
                        .pre_hero_frozen
                        .take()
                        .unwrap_or_else(|| vec![false; self.n]);
                    self.hero = None;
                    // locks bind the table too: it still has to answer the
                    // ones that changed since its own last solve
                    self.locks_moved = std::mem::take(&mut self.table_locks_moved);
                    self.leaf_mark_moved();
                }
                Ok(())
            }
        }
    }

    /// True when the seat's strategy sums hold ANY mass — it has been solved
    /// as a live seat at some node. All-zero sums mean average_strategy would
    /// fall back to uniform everywhere.
    fn seat_has_average(&self, seat: usize) -> bool {
        // SAFETY: &self with no traversal running (callers hold the solver)
        unsafe {
            let ss = self.strat_sum.slice();
            self.seat_blocks(seat)
                .iter()
                .any(|&(off, len)| ss[off..off + len].iter().any(|v| *v > 0.0))
        }
    }

    /// True when `pin_forced_nodes(seat)` would write at least one forced sigma
    /// into the seat's strategy sums (read-only check for atomic validation).
    fn seat_has_forced_node(&self, seat: usize) -> bool {
        (0..self.nodes.len()).any(|i| {
            self.nodes[i].kind == KIND_ACTION
                && self.nodes[i].actor as usize == seat
                && self.forced_sigma(i).is_some()
        })
    }

    /// Whether the table gives a seat a play of its own: what it learned as a
    /// live seat, or spots its profile rules. What a hero learned as hero does
    /// not count.
    fn table_plays(&mut self, seat: usize) -> bool {
        // (a hero is exempt from its own profile, the table's seat is not)
        let hero = self.hero.take();
        let learned = match &self.hero_backup {
            Some(b) if hero == Some(seat) => b.sums.iter().any(|v| *v > 0.0),
            _ => self.seat_has_average(seat),
        };
        let plays =
            learned || (self.seat_profiles[seat].is_some() && self.seat_has_forced_node(seat));
        self.hero = hero;
        plays
    }

    /// Before a ruled seat is frozen "as solved": copy the forced sigma into
    /// the strategy sums of every node the profile (or a point lock) forces
    /// and that never accumulated mass, so the pin reproduces what the seat
    /// actually played there instead of average_strategy's uniform fallback.
    fn pin_forced_nodes(&mut self, seat: usize) {
        let nodes: Vec<usize> = (0..self.nodes.len())
            .filter(|&i| self.nodes[i].kind == KIND_ACTION && self.nodes[i].actor as usize == seat)
            .collect();
        for node in nodes {
            let Some(sig) = self.forced_sigma(node) else {
                continue;
            };
            let (off, len) = (
                self.nodes[node].data_off,
                self.nodes[node].actions.len() * NUM_CLASSES,
            );
            if sig.len() != len {
                continue;
            }
            // SAFETY: &mut self — no traversal is running
            unsafe {
                let ss = self.strat_sum.slice_mut();
                if ss[off..off + len].iter().all(|v| *v <= 0.0) {
                    ss[off..off + len].copy_from_slice(&sig);
                }
            }
        }
    }

    /// (data_off, len) of every action-node block owned by `seat`.
    pub(crate) fn seat_blocks(&self, seat: usize) -> Vec<(usize, usize)> {
        self.nodes
            .iter()
            .filter(|nd| nd.kind == KIND_ACTION && nd.actor as usize == seat)
            .map(|nd| (nd.data_off, nd.actions.len() * NUM_CLASSES))
            .collect()
    }

    fn snapshot_seat(&self, seat: usize, iteration: u32) -> HeroBackup {
        let blocks = self.seat_blocks(seat);
        let total: usize = blocks.iter().map(|b| b.1).sum();
        let (mut regrets, mut sums) = (Vec::with_capacity(total), Vec::with_capacity(total));
        // SAFETY: &self with no traversal running (callers hold the solver)
        unsafe {
            let rs = self.regrets.slice();
            let ss = self.strat_sum.slice();
            for &(off, len) in &blocks {
                regrets.extend_from_slice(&rs[off..off + len]);
                sums.extend_from_slice(&ss[off..off + len]);
            }
        }
        HeroBackup {
            seat,
            iteration,
            regrets,
            sums,
        }
    }

    /// Restore the backed-up hero blocks (if any) into the arenas and the
    /// table's iteration count. A hero-mode game saved before backups
    /// existed carries none: its hero keeps whatever its blocks hold.
    fn restore_hero_backup(&mut self) {
        let Some(b) = self.hero_backup.take() else {
            return;
        };
        let blocks = self.seat_blocks(b.seat);
        let total: usize = blocks.iter().map(|x| x.1).sum();
        if b.regrets.len() != total || b.sums.len() != total {
            return; // shape mismatch (foreign save): leave the arenas alone
        }
        let mut pos = 0usize;
        // SAFETY: &mut self — no traversal is running
        unsafe {
            let rs = self.regrets.slice_mut();
            let ss = self.strat_sum.slice_mut();
            for &(off, len) in &blocks {
                rs[off..off + len].copy_from_slice(&b.regrets[pos..pos + len]);
                ss[off..off + len].copy_from_slice(&b.sums[pos..pos + len]);
                pos += len;
            }
        }
        self.iteration = b.iteration;
    }

    fn zero_seat_blocks(&mut self, seat: usize) {
        let blocks = self.seat_blocks(seat);
        // SAFETY: &mut self — no traversal is running
        unsafe {
            let rs = self.regrets.slice_mut();
            let ss = self.strat_sum.slice_mut();
            for &(off, len) in &blocks {
                rs[off..off + len].iter_mut().for_each(|v| *v = 0.0);
                ss[off..off + len].iter_mut().for_each(|v| *v = 0.0);
            }
        }
    }

    pub(crate) fn hero_backup_meta(&self) -> Option<(usize, u32)> {
        self.hero_backup.as_ref().map(|b| (b.seat, b.iteration))
    }

    pub(crate) fn set_hero_backup(&mut self, b: Option<HeroBackup>) {
        self.hero_backup = b;
    }

    fn node_at(&self, path: &[usize]) -> Result<usize, String> {
        let mut node = 0usize;
        for &a in path {
            let nd = &self.nodes[node];
            if nd.kind != KIND_ACTION || a >= nd.actions.len() {
                return Err("bad path".into());
            }
            node = self.child(node, a);
        }
        Ok(node)
    }

    /// A point lock was set, changed or removed: the next solve weighs it
    /// (in hero mode the hero's now, the table's after it), and the flop
    /// values belong to the play before it.
    fn note_locks_moved(&mut self) {
        self.locks_moved = true;
        self.table_locks_moved = self.hero.is_some();
        self.leaf_mark_moved();
    }

    /// The active point-lock sigma at `path`, if any.
    pub fn point_lock(&self, path: &[usize]) -> Result<Option<&[f32]>, String> {
        let node = self.node_at(path)?;
        Ok(self.point_locks.get(&(node as u32)).map(Vec::as_slice))
    }

    /// Spot-specific lock at the node a path leads to. `policy` None freezes
    /// the node exactly as currently solved.
    pub fn lock_point(
        &mut self,
        path: &[usize],
        policy: Option<BucketPolicy>,
    ) -> Result<(), String> {
        let node = self.node_at(path)?;
        if self.nodes[node].kind != KIND_ACTION {
            return Err("only action nodes can be locked".into());
        }
        let sigma = match policy {
            Some(pol) => {
                pol.validate_for_lock()?;
                self.policy_sigma(node, &pol)
            }
            None => {
                let (_, reaches) = self.walk(path)?;
                self.check_lock_source(node, &reaches)?;
                self.settled_average(node)
            }
        };
        self.set_point_lock(node as u32, sigma, Vec::new())
    }

    /// Spot-specific lock with explicit per-action, per-class weights
    /// (`na * 169`, action-major as `PreflopNodeView::strategy`). Lets each
    /// hand class carry its own mix across individual raise sizes. Works at
    /// any iteration, including 0.
    pub fn lock_point_strategy(
        &mut self,
        path: &[usize],
        strategy: Vec<f32>,
    ) -> Result<(), String> {
        let node = self.node_at(path)?;
        if self.nodes[node].kind != KIND_ACTION {
            return Err("only action nodes can be locked".into());
        }
        let na = self.nodes[node].actions.len();
        let expected = na * NUM_CLASSES;
        if strategy.len() != expected {
            return Err(format!(
                "strategy has {} entries, expected {na} actions x {NUM_CLASSES} classes = {expected}",
                strategy.len()
            ));
        }
        if let Some(v) = strategy.iter().find(|v| !v.is_finite() || **v < 0.0) {
            return Err(format!(
                "strategy frequency must be finite and >= 0, got {v}"
            ));
        }
        let mut sigma = vec![0f32; expected];
        for h in 0..NUM_CLASSES {
            let sum: f64 = (0..na).map(|a| strategy[a * NUM_CLASSES + h] as f64).sum();
            if !sum.is_finite() || sum > 1e9 || sum <= 1e-9 {
                return Err(format!(
                    "strategy for {} must sum to a positive finite weight <= 1e9, got {sum}",
                    equity::class_label(h)
                ));
            }
            for a in 0..na {
                let v = strategy[a * NUM_CLASSES + h];
                sigma[a * NUM_CLASSES + h] = if v == 0.0 {
                    0.0
                } else {
                    (v as f64 / sum) as f32
                };
            }
        }
        self.set_point_lock(node as u32, sigma, Vec::new())
    }

    pub fn unlock_point(&mut self, path: &[usize]) -> Result<bool, String> {
        let node = self.node_at(path)? as u32;
        Ok(self.remove_point_locks(&[node]) != 0)
    }

    /// Remove every active point lock; returns how many were cleared.
    pub fn clear_point_locks(&mut self) -> usize {
        let nodes: Vec<_> = self.point_locks.keys().copied().collect();
        self.remove_point_locks(&nodes)
    }

    /// None means this class would get the uniform fallback when displayed.
    fn strategy_mass(nd: &PNode, sums: &[f32], h: usize) -> Option<f32> {
        let mut sum = 0f32;
        for a in 0..nd.actions.len() {
            sum += sums[nd.data_off + a * NUM_CLASSES + h];
        }
        (sum > 1e-12 && sum.is_finite()).then_some(sum)
    }

    pub fn average_strategy(&self, node: usize) -> Vec<f32> {
        if let Some(f) = self.forced_sigma(node) {
            return f;
        }
        let mut out = vec![0f32; self.nodes[node].actions.len() * NUM_CLASSES];
        self.average_strategy_into(node, &mut out);
        out
    }

    /// `average_strategy` where nothing forces the strategy.
    fn average_strategy_into(&self, node: usize, sigma: &mut [f32]) {
        let at = self.nodes[node].data_off;
        // SAFETY: read-only view; concurrent writers only touch other subtrees
        sigma.copy_from_slice(unsafe { self.strat_sum.part(at, sigma.len()) });
        normalize_actions(sigma);
    }

    // ----- traversal -----

    /// Rake on `pot` under the documented convention: cap > 0 caps, cap = 0
    /// means uncapped — same as the postflop engine (tree.rs) and the UI.
    fn rake_of(&self, pot: f64) -> f64 {
        let r = pot * self.cfg.rake_pct / 100.0;
        if self.cfg.rake_cap > 0.0 {
            r.min(self.cfg.rake_cap)
        } else {
            r
        }
    }

    /// Rake charged at a fold-win terminal: nothing under no-flop-no-drop
    /// unless the 3-bet rule is on and the line had a 3-bet or more;
    /// otherwise the rake on the MATCHED pot only — the winner's uncalled
    /// chips are returned before the pot is raked (as the postflop fold
    /// terminal and every cardroom do), never raked as if they were called.
    pub fn fold_win_rake(&self, nd: &PNode) -> f64 {
        if self.cfg.no_flop_no_drop && !(self.cfg.rake_threebet && nd.raises >= 2) {
            return 0.0;
        }
        let w = nd.winner as usize;
        // Compare what the seats bet: every seat holds the per-seat ante,
        // but only the big blind holds the big blind ante.
        let bet = |q: usize| nd.invested[q] - self.cfg.bb_extra(q);
        let matched = (0..nd.invested.len())
            .filter(|&q| q != w)
            .map(bet)
            .fold(0.0, f64::max);
        let own = if w < nd.invested.len() { bet(w) } else { 0.0 };
        let uncalled = (own - matched).max(0.0);
        self.rake_of(nd.pot - uncalled)
    }

    /// Terminal values for traverser p (per class), times the product of the
    /// other players' reach mass: chip deltas, or prize-equity changes in bb
    /// equivalents when the game has ICM payouts. With card removal the mass
    /// is each class's own (see removal.rs).
    fn terminal_value(&self, node: usize, p: usize, reaches: &[Vec<f32>], out: &mut [f32]) {
        #[cfg(test)]
        checkpoint_tests::observe_terminal();
        if let Some(tables) = &self.icm {
            // the others' reach mass: one number, or one per class with card removal
            let mut prob = [1f64; NUM_CLASSES];
            if self.others_reach(p, reaches, &mut prob) <= 0.0 {
                out.iter_mut().for_each(|v| *v = 0.0);
                return;
            }
            self.icm_terminal_value(tables, node, p, reaches, &prob, out);
            return;
        }
        self.chip_terminal_value(node, p, reaches, out);
        if let Some(game) = &self.seven_deuce {
            let mut prob = [1f64; NUM_CLASSES];
            if self.others_reach(p, reaches, &mut prob) > 0.0 {
                self.add_seven_deuce(game, node, p, reaches, &prob, out);
            }
        }
    }

    /// The reach mass of everyone but `p` (their product), per class of `p`
    /// into `prob`: one number, or one per class with card removal. Returns
    /// the plain product.
    fn others_reach(&self, p: usize, reaches: &[Vec<f32>], prob: &mut [f64; NUM_CLASSES]) -> f64 {
        if self.cfg.card_removal {
            return removal::reach_chances(p, reaches, prob);
        }
        let mut plain = 1f64;
        for (_, reach) in reaches.iter().enumerate().filter(|&(q, _)| q != p) {
            // (the very sum of `chip_terminal_value`: a prize terminal takes
            // what the seat has put in out of that value again)
            plain *= reach_mass(reach) as f64;
        }
        prob.fill(plain);
        plain
    }

    /// True where seat `p` has folded and its result is known without looking
    /// further: it has lost what it put in, and the chances of everything the
    /// others may still do add up to the chance of being here. Prize money and
    /// a side game still depend on who wins, so with them the hand is played
    /// out.
    fn settled(&self, nd: &PNode, p: usize) -> bool {
        !self.pays_beyond_chips() && nd.live & (1 << p) == 0
    }

    /// Terminal chip deltas for traverser p (per class), times the product of
    /// the other players' reach mass (with card removal: the mass left once
    /// the traverser's class holds its two cards, see removal.rs). For a seat
    /// that has folded, any node will do (`settled`).
    fn chip_terminal_value(&self, node: usize, p: usize, reaches: &[Vec<f32>], out: &mut [f32]) {
        if self.cfg.card_removal {
            self.removal_terminal_value(node, p, reaches, out);
            return;
        }
        self.plain_terminal_value(node, p, reaches, out);
    }

    /// The independent-class terminal value (no card removal).
    fn plain_terminal_value(&self, node: usize, p: usize, reaches: &[Vec<f32>], out: &mut [f32]) {
        let nd = &self.nodes[node];
        let mut prob = 1f64;
        for (q, reach_q) in reaches.iter().enumerate() {
            if q != p {
                prob *= reach_mass(reach_q) as f64;
            }
        }
        if prob <= 0.0 {
            out.iter_mut().for_each(|v| *v = 0.0);
            return;
        }
        let inv_p = nd.invested[p];
        if nd.live & (1 << p) == 0 {
            out.fill((prob * -inv_p) as f32);
            return;
        }
        match nd.kind {
            KIND_FOLD_WIN => {
                let rake = self.fold_win_rake(nd);
                let delta = if nd.winner as usize == p {
                    nd.pot - rake - inv_p
                } else {
                    -inv_p
                };
                out.iter_mut().for_each(|v| *v = (prob * delta) as f32);
            }
            KIND_POT_SHARE => {
                let rake = self.rake_of(nd.pot);
                let pot_eff = nd.pot - rake;
                if !nd.side_pots.is_empty() {
                    self.side_pot_value(nd, p, reaches, prob, out);
                    return;
                }
                let mut dists = [[0f32; NUM_CLASSES]; MAX_SEATS];
                let dists = normalized(reaches, nd.live & !(1 << p), &mut dists);
                if let (Some(model), true) = (&self.multiway, nd.live.count_ones() >= 3) {
                    let equities = self.multiway_shares(model, dists);
                    // a flop three players see: the three-player net's correction, when it is on
                    let corr = self.leaf3_correction(node, p);
                    for h in 0..NUM_CLASSES {
                        let learned = corr.map_or(0.0, |c| nd.pot * c[h] as f64);
                        out[h] = (prob * (pot_eff * equities[h] + learned - inv_p)) as f32;
                    }
                    return;
                }
                if balanced_family(&self.cfg.realization) && nd.live.count_ones() == 2 {
                    let corr = self.leaf_correction(node, p);
                    let w = nd.r[p];
                    let blend = ((w - 1.0).abs() / 0.08).min(1.0);
                    let dist = &dists[0];
                    let tables = self.balanced_tables();
                    let rel_t = &tables.rel_t[if w < 1.0 { 0 } else { 1 }];
                    // every class's two sums over the opponent's classes at once (pairwise.rs)
                    let (raw_shares, relative_shares) =
                        pairwise::shares(dist, &tables.raw_t, rel_t);
                    for h in 0..NUM_CLASSES {
                        let (raw_share, relative_share) = (raw_shares[h], relative_shares[h]);
                        let share = raw_share + blend * (relative_share - raw_share);
                        let learned = corr.map_or(0.0, |c| nd.pot * c[h] as f64);
                        out[h] = (prob * (pot_eff * share as f64 + learned - inv_p)) as f32;
                    }
                    return;
                }
                // the chance to beat every opponent, one by one
                let mut eqp = [1f64; NUM_CLASSES];
                for dist in dists {
                    let mut values = [0.0; NUM_CLASSES];
                    self.eq.eqs_vs_dist(dist, &mut values);
                    for (eqp, &v) in eqp.iter_mut().zip(&values) {
                        *eqp *= v as f64;
                    }
                }
                // spr at this terminal (0 = everyone effectively all-in:
                // no postflop play; no realization adjustment)
                let mut min_left = f64::MAX;
                for i in 0..self.n {
                    if nd.live & (1 << i) != 0 {
                        min_left = min_left.min(self.cfg.left(i, nd.invested[i]));
                    }
                }
                let spr = (min_left / nd.pot).max(0.0);
                // Calibrated R: HU flop terminals with chips behind, priced as
                // MEASURED per-class realization x the mild positional weight.
                // The fit's context multiplier (initiative, range equity) is
                // deliberately NOT applied: those are equilibrium correlates,
                // and feeding them back causally lets the solver BUY the
                // aggressor premium — validation showed 100% open rates. The
                // fit was measured as net-of-rake EV over GROSS pot, so use
                // the gross pot and skip the rake deduction (no double
                // charge). Multiway terminals keep the static heuristic (the
                // postflop engine that produced the data is HU-only).
                if let (Some(fit), 2, true) = (self.fit.as_ref(), nd.live.count_ones(), spr > 1e-9)
                {
                    let posw = nd.r[p] as f64; // static positional weight
                    for h in 0..NUM_CLASSES {
                        let r = fit.class_r(h, posw);
                        let share = nd.pot * eqp[h] * r;
                        out[h] = (prob * (share - inv_p)) as f32;
                    }
                    return;
                }
                let rp = nd.r[p] as f64;
                for h in 0..NUM_CLASSES {
                    let share = (pot_eff * eqp[h] * rp).min(pot_eff);
                    out[h] = (prob * (share - inv_p)) as f32;
                }
            }
            _ => unreachable!(),
        }
    }

    /// Payoff at a terminal with side pots. Expectation is linear in the
    /// pots, so each pot pays its amount times the chance of holding the best
    /// hand among the seats eligible for it, whatever happens to the others.
    /// Rake comes off the whole pot once, shared in proportion to pot size.
    /// A side-pot terminal always has a live all-in seat (zero SPR), so it is
    /// priced as showdown equity under every realization model.
    fn side_pot_value(
        &self,
        nd: &PNode,
        p: usize,
        reaches: &[Vec<f32>],
        prob: f64,
        out: &mut [f32],
    ) {
        let scale = if nd.pot > 0.0 {
            (nd.pot - self.rake_of(nd.pot)) / nd.pot
        } else {
            0.0
        };
        let mut won = [0f64; NUM_CLASSES];
        for &(amount, mask) in &nd.side_pots {
            if mask & (1 << p) == 0 {
                continue;
            }
            let mut dists = [[0f32; NUM_CLASSES]; MAX_SEATS];
            let opponents = normalized(reaches, mask & !(1 << p), &mut dists);
            let shares = self.showdown_shares(opponents);
            for h in 0..NUM_CLASSES {
                won[h] += amount * scale * shares[h];
            }
        }
        for h in 0..NUM_CLASSES {
            out[h] = (prob * (won[h] - nd.invested[p])) as f32;
        }
    }

    /// Each hero class's expected share of one pot against normalized
    /// opponent class distributions: the symmetrized pairwise table heads-up, the game's
    /// multiway model (coupled deck, or the legacy pairwise product) 3+ way.
    fn showdown_shares<D: AsRef<[f32]>>(&self, opponents: &[D]) -> [f64; NUM_CLASSES] {
        let mut out = [1.0f64; NUM_CLASSES];
        if opponents.is_empty() {
            return out;
        }
        if opponents.len() >= 2 {
            if let Some(model) = &self.multiway {
                return self.multiway_shares(model, opponents);
            }
        }
        if let [dist] = opponents {
            // Symmetrized so a two-way pot pays out exactly what is in it
            // despite sampling noise in the equity table.
            return pairwise::share_f64(dist.as_ref(), &self.balanced_tables().raw_t);
        }
        let mut values = [0.0f32; NUM_CLASSES];
        for dist in opponents {
            self.eq.eqs_vs_dist(dist.as_ref(), &mut values);
            for h in 0..NUM_CLASSES {
                out[h] *= values[h] as f64;
            }
        }
        out
    }

    /// CFR traversal for traverser `p`. `mode`: 0 = update regrets/strategy
    /// (current strategies), 1 = evaluate average strategies, 2 = best
    /// response vs average strategies.
    ///
    /// Down to PAR_DEPTH the per-action subtrees are processed in parallel:
    /// each action leads into a disjoint subtree, so mode-0 writes (regrets,
    /// strategy sums — always at nodes INSIDE the subtree being traversed)
    /// can never collide, and no traversal reads a node outside its own
    /// subtree. Each task takes its own copy of the reach vectors.
    fn traverse(
        &self,
        node: usize,
        p: usize,
        reaches: &mut [Vec<f32>],
        mode: u8,
        depth: u32,
    ) -> Vec<f32> {
        let mut out = vec![0f32; NUM_CLASSES];
        let pass = self.pass(p, mode);
        self.visit(pass, node, reaches, depth, &mut Vec::new(), &mut out);
        out
    }

    fn pass(&self, p: usize, mode: u8) -> Pass<'static> {
        // some parts for every thread
        let part = 6 * self.nodes.len() / rayon::current_num_threads();
        Pass {
            p,
            mode,
            ahead: part.clamp(*LOOK_AHEAD.start(), *LOOK_AHEAD.end()),
            pots: None,
        }
    }

    /// `traverse` from `node` on, its values into `out`. `spare` holds the
    /// buffers of nodes this thread is done with. Returns `false` if a stop
    /// was requested; on `false`, `out` is zeroed, `reaches` and `spare` are
    /// restored, and no ancestor updates its regrets or strategy sums.
    fn visit(
        &self,
        pass: Pass<'_>,
        node: usize,
        reaches: &mut [Vec<f32>],
        depth: u32,
        spare: &mut Vec<Buffers>,
        out: &mut [f32],
    ) -> bool {
        let (nd, p) = (&self.nodes[node], pass.p);
        if nd.kind != KIND_ACTION || self.settled(nd, p) {
            self.price(pass, node, reaches, out);
            return true;
        }
        // Stop check at the fan-out depths (an atomic load per task, never per
        // node). Returning `false` propagates cancellation up through every
        // ancestor regardless of depth so partial values never contaminate
        // regrets or strategy sums.
        if depth < PAR_DEPTH && self.stop_requested() {
            out.fill(0.0);
            return false;
        }
        let Ok(found) = self.look_ahead(pass, node, reaches, depth, spare) else {
            out.fill(0.0);
            return false;
        };
        let pass = Pass {
            pots: pass.pots.or(found.as_ref()),
            ..pass
        };
        let actor = nd.actor as usize;
        let mut buffers = spare.pop().unwrap_or_default();
        let free = self.play(pass, node, &mut buffers);
        let Buffers {
            sigma,
            skipped,
            vals,
            saved,
        } = &mut buffers;
        let na = nd.actions.len();
        vals.clear();
        vals.resize(na * NUM_CLASSES, 0.0); // what a skipped action stays at
        let child = |a: usize| self.children[nd.child_start as usize + a] as usize;

        // the actor's reach scales into the children (at p's own nodes for
        // the strat-sum weighting)
        let plays = vals.as_chunks_mut::<NUM_CLASSES>().0.iter_mut();
        // (one pot of three takes milliseconds with the exact table)
        let worth_a_task = || self.three_way.is_some() || self.subtree_len(node) >= TASK_NODES;
        let ok = if depth < PAR_DEPTH && na > 1 && worth_a_task() {
            let (base, sigma, skipped) = (&*reaches, &*sigma, &*skipped);
            let stopped = AtomicBool::new(false);
            let plays = vals.par_chunks_exact_mut(NUM_CLASSES).enumerate();
            plays.filter(|&(a, _)| !skipped[a]).for_each(|(a, out)| {
                let mut r = base.to_vec();
                scale(&mut r[actor], &base[actor], sigma, a);
                if !self.visit(pass, child(a), &mut r, depth + 1, &mut Vec::new(), out) {
                    stopped.store(true, Ordering::Relaxed);
                }
            });
            !stopped.load(Ordering::Relaxed)
        } else {
            let mut completed = true;
            saved.clear();
            saved.extend_from_slice(&reaches[actor]);
            for (a, out) in plays.enumerate().filter(|&(a, _)| !skipped[a]) {
                scale(&mut reaches[actor], saved, sigma, a);
                if !self.visit(pass, child(a), reaches, depth + 1, spare, out) {
                    completed = false;
                    break;
                }
            }
            reaches[actor].copy_from_slice(saved);
            completed
        };

        #[cfg(test)]
        if depth == 0 {
            look_ahead_tests::maybe_trip_late_stop();
        }
        if !ok || (depth < PAR_DEPTH && self.stop_requested()) {
            out.fill(0.0);
            spare.push(buffers);
            return false;
        }

        let vals = vals.as_chunks::<NUM_CLASSES>().0;
        let sigma = sigma.as_chunks::<NUM_CLASSES>().0;
        if actor != p {
            out.fill(0.0);
            for v in vals {
                for (out, v) in out.iter_mut().zip(v) {
                    *out += v;
                }
            }
        } else if pass.best(free) {
            out.fill(f32::NEG_INFINITY);
            for v in vals {
                for (out, v) in out.iter_mut().zip(v) {
                    *out = out.max(*v);
                }
            }
        } else {
            out.fill(0.0);
            for (sigma, v) in sigma.iter().zip(vals) {
                for ((out, s), v) in out.iter_mut().zip(sigma).zip(v) {
                    *out += s * v;
                }
            }
            if pass.mode == 0 && free {
                // (a pruned action has no counterfactual values this pass)
                for a in (0..na).filter(|&a| !skipped[a]) {
                    let at = nd.data_off + a * NUM_CLASSES;
                    // SAFETY: this node belongs to exactly one subtree of any
                    // enclosing parallel fan-out (see Arena)
                    let (regrets, sums) = unsafe {
                        (
                            self.regrets.part_mut(at, NUM_CLASSES),
                            self.strat_sum.part_mut(at, NUM_CLASSES),
                        )
                    };
                    for h in 0..NUM_CLASSES {
                        regrets[h] += vals[a][h] - out[h];
                        sums[h] += reaches[p][h] * sigma[a][h];
                    }
                }
            }
        }
        spare.push(buffers);
        true
    }

    /// What the seat to act at `node` plays in this pass, and which actions
    /// the pass leaves out. False if the seat has no say in it: a lock or its
    /// profile plays, or it is frozen.
    ///
    /// Regret-based pruning: an action with zero CURRENT mass for every
    /// class contributes exactly zero here (every terminal below sees
    /// zero reach from this actor, and the traverser's regret deltas
    /// inside are zero), so the subtree can be skipped — EXCEPT where
    /// the traversal needs it anyway: the traverser's own regret
    /// refresh (periodic, so pruned actions can revive) and mode 2,
    /// where best response deviates INTO zero-mass actions by design.
    /// Strategy sums inside a pruned subtree go stale; those nodes are
    /// unreachable under the current strategies (off-path).
    fn play(&self, pass: Pass<'_>, node: usize, buffers: &mut Buffers) -> bool {
        let nd = &self.nodes[node];
        let (actor, na) = (nd.actor as usize, nd.actions.len());
        let Buffers { sigma, skipped, .. } = buffers;
        let forced = self.forced_sigma(node);
        let free = forced.is_none() && !self.seat_frozen[actor];
        if let Some(forced) = forced {
            assert_eq!(forced.len(), na * NUM_CLASSES);
            *sigma = forced;
        } else {
            sigma.resize(na * NUM_CLASSES, 0.0);
            if pass.mode == 0 && free {
                self.current_strategy(node, sigma);
            } else {
                self.average_strategy_into(node, sigma);
            }
        }
        let refresh = pass.mode == 0
            && free
            && (self.iteration < PRUNE_WARMUP || self.iteration.is_multiple_of(PRUNE_REFRESH));
        let needed = actor == pass.p && (pass.best(free) || refresh);
        let prune = self.prune && na > 1 && !needed;
        let played = sigma.as_chunks::<NUM_CLASSES>().0.iter();
        skipped.clear();
        skipped.extend(played.map(|s| prune && s.iter().all(|&x| x == 0.0)));
        free
    }

    /// `terminal_value`, with the pots known in advance at hand.
    fn price(&self, pass: Pass<'_>, node: usize, reaches: &[Vec<f32>], out: &mut [f32]) {
        pots::with(pass.pots, node, || {
            self.terminal_value(node, pass.p, reaches, out);
        });
    }

    /// The pots of three and more that this pass prices below `node`, worked
    /// out eight at a time, which takes a third of the time (pairwise.rs,
    /// `pots`). `Ok(None)` where they are known already, the game has no such
    /// pots, or the subtree is too large: then its parts look for themselves.
    /// `Err(())` if a stop was requested during collection or pot calculation.
    fn look_ahead(
        &self,
        pass: Pass<'_>,
        node: usize,
        reaches: &mut [Vec<f32>],
        depth: u32,
        spare: &mut Vec<Buffers>,
    ) -> Result<Option<Arc<Pots>>, ()> {
        if pass.pots.is_some()
            || self.multiway.is_none()
            || self.n < 3
            || (self.n == 3 && self.three_way.is_some())
        {
            return Ok(None);
        }
        if self.subtree_len(node) > pass.ahead {
            return Ok(None);
        }
        if self.stop_requested() {
            return Err(());
        }
        let mut pots = Pots::new();
        let mut names = [0; MAX_SEATS];
        names[..self.n].fill_with(|| pots.meet());
        if !self.ask(pass, node, reaches, &mut names, spare, &mut pots) {
            return Err(());
        }
        #[cfg(test)]
        look_ahead_tests::maybe_trip_stop();
        if !pots.work_out(depth < PAR_DEPTH, node == 0, &|| self.stop_requested()) {
            return Err(());
        }
        Ok(Some(Arc::new(pots)))
    }

    /// Nodes from `node` down to its last terminal: `build` numbers them in
    /// the order of a depth-first walk.
    fn subtree_len(&self, node: usize) -> usize {
        let mut last = node;
        while self.nodes[last].kind == KIND_ACTION {
            last = self.child(last, self.nodes[last].actions.len() - 1);
        }
        last + 1 - node
    }

    /// Goes where `visit` will go and asks for the pots on the way. `names`
    /// are those of the seats' ranges (`Pots::meet`). Returns `false` if a
    /// stop was requested mid-walk.
    fn ask(
        &self,
        pass: Pass<'_>,
        node: usize,
        reaches: &mut [Vec<f32>],
        names: &mut [usize; MAX_SEATS],
        spare: &mut Vec<Buffers>,
        pots: &mut Pots,
    ) -> bool {
        let (nd, me) = (&self.nodes[node], 1u32 << pass.p);
        if nd.live & me == 0 || nd.live.count_ones() < 3 {
            return true;
        }
        if nd.kind == KIND_ACTION {
            if self.stop_requested() {
                return false;
            }
            let actor = nd.actor as usize;
            let mut buffers = spare.pop().unwrap_or_default();
            self.play(pass, node, &mut buffers);
            buffers.saved.clear();
            buffers.saved.extend_from_slice(&reaches[actor]);
            let name = names[actor];
            let mut ok = true;
            for a in (0..nd.actions.len()).filter(|&a| !buffers.skipped[a]) {
                scale(&mut reaches[actor], &buffers.saved, &buffers.sigma, a);
                // where another seat never goes, every terminal is worth 0
                if actor != pass.p && reaches[actor].iter().all(|&x| x == 0.0) {
                    continue;
                }
                names[actor] = pots.meet();
                if !self.ask(pass, self.child(node, a), reaches, names, spare, pots) {
                    ok = false;
                    break;
                }
            }
            names[actor] = name;
            reaches[actor].copy_from_slice(&buffers.saved);
            spare.push(buffers);
            return ok;
        }
        // as `plain_terminal_value` and `side_pot_value` ask
        let mut pot = |mask: u32| {
            let others = mask & !me;
            let deck = others.count_ones() > if self.three_way.is_some() { 2 } else { 1 };
            if mask & me != 0 && deck {
                let seats = (0..self.n).filter(|q| others & (1 << q) != 0);
                pots.ask(node, seats.map(|q| (names[q], &reaches[q][..])));
            }
        };
        if nd.side_pots.is_empty() {
            pot(nd.live);
        }
        nd.side_pots.iter().for_each(|&(_, mask)| pot(mask));
        true
    }

    fn root_reaches(&self) -> Vec<Vec<f32>> {
        (0..self.n)
            .map(|_| (0..NUM_CLASSES).map(class_prob).collect())
            .collect()
    }

    /// A frozen or fully-ruled seat's own traversal writes nothing (every
    /// regret/strategy update is gated off), so iterate() skips it outright
    /// — exact, and worth ~seat-count x in hero mode where everyone else is
    /// frozen.
    pub(crate) fn seat_static(&self, p: usize) -> bool {
        self.seat_frozen[p] || (self.hero != Some(p) && fully_ruled(&self.seat_profiles[p]))
    }

    /// Install (or clear) the cooperative stop flag consulted by `iterate`
    /// and `gaps_and_evs`.
    pub fn set_stop_flag(&mut self, flag: Option<Arc<AtomicBool>>) {
        self.stop_flag = flag;
    }

    #[inline]
    fn stop_requested(&self) -> bool {
        self.ev_waiter.is_some_and(|wanted| wanted())
            || self
                .stop_flag
                .as_ref()
                .is_some_and(|f| f.load(Ordering::Relaxed))
    }

    pub fn iterate(&mut self) {
        self.try_iterate();
    }

    /// One DCFR iteration. Returns false — with the iteration count and
    /// discounting untouched — when the stop flag was raised part-way: the
    /// seats already swept keep their (complete) updates, the rest just
    /// missed one pass, which CFR absorbs.
    pub fn try_iterate(&mut self) -> bool {
        let done = if self.n > 2 {
            match self.few_threads() {
                Some(pool) => pool.install(|| self.try_iterate_inner()),
                None => self.try_iterate_inner(),
            }
        } else {
            self.try_iterate_inner()
        };
        let net = done && self.leaf_refresh_due(self.iteration);
        let net3 = done && self.leaf3_refresh_due(self.iteration);
        if net || net3 {
            let few = self.few_threads();
            let mut refresh = || {
                if net {
                    self.refresh_leaf_values();
                }
                if net3 {
                    self.refresh_leaf3_values();
                }
            };
            match few {
                Some(pool) => pool.install(refresh),
                None => refresh(),
            }
        }
        done
    }

    /// Six threads for a small game: a round of it is a few milliseconds of
    /// work, and a processor full of threads, which fall asleep and have to be
    /// woken in between, takes longer over it than six do. None for other
    /// games, where the pots are not worked out together (a pot of three is a
    /// long piece of work then), where there are no more than six threads, and
    /// inside a pool.
    fn few_threads(&self) -> Option<&'static rayon::ThreadPool> {
        const FEW: usize = 6;
        static POOL: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
        let small = self.n <= 4 && self.nodes.len() < 600;
        let together = self.three_way.is_none() && self.rnr_active().is_none();
        let inside = rayon::current_thread_index().is_some();
        if !small || !together || inside || rayon::current_num_threads() <= FEW {
            return None;
        }
        let few = || {
            rayon::ThreadPoolBuilder::new()
                .num_threads(FEW)
                .build()
                .ok()
        };
        POOL.get_or_init(few).as_ref()
    }

    /// Where a learning pass starts counting its depth. A small heads-up game
    /// is a few milliseconds of work for one thread, less than waking the
    /// others for it takes on a busy computer.
    fn first_depth(&self) -> u32 {
        if self.n == 2 && self.nodes.len() < 500 {
            PAR_DEPTH
        } else {
            0
        }
    }

    fn try_iterate_inner(&mut self) -> bool {
        if self.rnr_active().is_some() {
            return self.try_iterate_rnr();
        }
        self.pf_free = None;
        for p in 0..self.n {
            if self.seat_static(p) {
                continue;
            }
            if self.stop_requested() {
                return false;
            }
            let mut reaches = self.root_reaches();
            self.traverse(0, p, &mut reaches, 0, self.first_depth());
        }
        if self.stop_requested() {
            return false;
        }
        self.iteration += 1;
        self.locks_moved = false;
        // DCFR discounting
        let t = self.iteration as f64;
        let pos = (t.powf(DCFR_ALPHA) / (t.powf(DCFR_ALPHA) + 1.0)) as f32;
        let neg = 0.5f32; // beta = 0
        let sd = ((t / (t + 1.0)).powf(DCFR_GAMMA)) as f32;
        // SAFETY: no traversal is running; &mut self guarantees exclusivity
        unsafe {
            for r in self.regrets.slice_mut().iter_mut() {
                *r *= if *r > 0.0 { pos } else { neg };
            }
            if self.seat_frozen.iter().any(|&f| f) {
                // Frozen seats' strategy sums receive no additions — that
                // average IS their play (see reset_learning) — so discounting
                // them would only decay the pinned averages until they
                // underflow average_strategy's 1e-12 floor and flip to
                // uniform. Skip their blocks.
                let ss = self.strat_sum.slice_mut();
                for node in &self.nodes {
                    if node.kind != KIND_ACTION || self.seat_frozen[node.actor as usize] {
                        continue;
                    }
                    let len = node.actions.len() * NUM_CLASSES;
                    for s in &mut ss[node.data_off..node.data_off + len] {
                        *s *= sd;
                    }
                }
            } else {
                for s in self.strat_sum.slice_mut().iter_mut() {
                    *s *= sd;
                }
            }
        }
        true
    }

    /// Per-player best-response gap (bb): how much player p gains by best
    /// responding to everyone else's average strategy. Adaptive profiles keep
    /// their forced actions when measuring this constrained convergence gap.
    pub fn br_gaps(&self) -> Vec<f64> {
        self.gaps_and_evs().0
    }

    /// Best-response gaps and average-strategy EVs. The paired traversal shares
    /// terminal evaluation but preserves each output's own pruning/reduction.
    pub fn gaps_and_evs(&self) -> (Vec<f64>, Vec<f64>) {
        // Preserve the public signature and pre-set-stop zero result. Callers
        // with a stop flag must discard canceled values, as the preflop worker
        // already does before publishing a checkpoint or declaring convergence.
        self.checkpoint_gaps_and_evs()
            .unwrap_or_else(|| (vec![0.0; self.n], vec![0.0; self.n]))
    }

    /// EV per player (bb) under the average strategy profile.
    pub fn evs(&self) -> Vec<f64> {
        self.gaps_and_evs().1
    }

    // ----- queries -----

    /// Child node index for action `a` of action node `node`.
    pub fn child(&self, node: usize, a: usize) -> usize {
        self.children[self.nodes[node].child_start as usize + a] as usize
    }

    /// Action-index path from the root to `target` in O(depth) time.
    /// `build()` assigns node indices in strict DFS preorder, so each child's
    /// subtree occupies a contiguous range and binary search selects the
    /// unique child containing `target`.
    pub fn path_to_node(&self, target: usize) -> Option<Vec<usize>> {
        if target >= self.nodes.len() {
            return None;
        }
        let mut idx = 0usize;
        let mut path = Vec::new();
        while idx != target {
            let nd = &self.nodes[idx];
            if nd.kind != KIND_ACTION || nd.actions.is_empty() {
                return None;
            }
            let cs = nd.child_start as usize;
            let kids = &self.children[cs..cs + nd.actions.len()];
            let pos = kids.partition_point(|&c| (c as usize) <= target);
            if pos == 0 {
                return None;
            }
            let a = pos - 1;
            let child = kids[a] as usize;
            if child <= idx {
                return None;
            }
            path.push(a);
            idx = child;
        }
        Some(path)
    }

    /// Walk a path of action indices, tracking every player's reach under the
    /// average strategies. Returns (node, reaches).
    pub fn walk(&self, path: &[usize]) -> Result<(usize, Vec<Vec<f32>>), String> {
        let mut node = 0usize;
        let mut reaches = self.root_reaches();
        for &a in path {
            let nd = &self.nodes[node];
            if nd.kind != KIND_ACTION || a >= nd.actions.len() {
                return Err("bad path".into());
            }
            let sigma = self.average_strategy(node);
            let actor = nd.actor as usize;
            for h in 0..NUM_CLASSES {
                reaches[actor][h] *= sigma[a * NUM_CLASSES + h];
            }
            node = self.children[nd.child_start as usize + a] as usize;
        }
        Ok((node, reaches))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PActionFreq {
    pub label: String,
    pub kind: String,
    pub to: f64,
    /// Combo-weighted aggregate frequency over the actor's reaching range.
    pub freq: f32,
}

/// One node along the walked line, for the Browse-style action ribbon:
/// every available action with its frequency, plus which one was taken.
#[derive(Debug, Clone, Serialize)]
pub struct PfHistoryStep {
    pub strategy_note: Option<String>,
    /// "action" | "fold_win" | "pot_share"
    pub kind: String,
    pub actor_pos: String,
    pub pot: f64,
    pub actions: Vec<PActionFreq>,
    pub chosen: Option<usize>,
}

/// One action along the line to a point-locked preflop decision.
#[derive(Debug, Clone, Serialize)]
pub struct PfLockLineStep {
    pub actor: usize,
    pub actor_pos: String,
    pub label: String,
    pub kind: String,
    pub to: f64,
}

/// Summary of one active point lock, for listing locked spots in the UI.
#[derive(Debug, Clone, Serialize)]
pub struct PreflopLockView {
    /// Hand classes picked for individual edits on top of this node's mix.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hands: Vec<usize>,
    /// Common mix of the edited classes, omitted when their mixes differ.
    /// The frequencies in `actions` always describe the whole range.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hand_freqs: Option<Vec<f32>>,
    /// Action-index path from the root to this node (matches `/api/preflop/node`).
    pub path: Vec<usize>,
    /// Actions taken along `path` to reach this decision.
    pub line: Vec<PfLockLineStep>,
    /// Seat index of the player acting at the locked node.
    pub actor: usize,
    /// Seat name (`positions[actor]`).
    pub actor_pos: String,
    /// Pot size in bb at this decision.
    pub pot: f64,
    /// Situation bucket at this node (see `BUCKET_*`).
    pub bucket: u8,
    /// Actions and their aggregate frequencies under the lock, weighted by
    /// the actor's arriving reach (falling back to starting-range `class_prob`
    /// when the actor has zero arriving reach here).
    pub actions: Vec<PActionFreq>,
    /// True when every player along the line reaches this node with positive mass.
    pub reachable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreflopNodeView {
    /// Independent-class model probability, not a card-removal-adjusted deal probability.
    pub branch_probability: f64,
    pub low_reach: bool,
    /// Source of the policy actually used at this node, not a confidence score.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_evidence: Option<evidence::ModelEvidence>,
    /// Read-only accounting of the current HU terminal approximation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continuation: Option<ContinuationEstimate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contextual_prediction: Option<contextual::ContextualStatus>,
    /// Present when strategy is unavailable; do not display action frequencies as a solution.
    pub strategy_note: Option<String>,
    /// "action" | "fold_win" | "pot_share"
    pub kind: String,
    pub actor: Option<usize>,
    pub actor_pos: Option<String>,
    pub positions: Vec<String>,
    pub pot: f64,
    pub invested: Vec<f64>,
    pub live: Vec<bool>,
    pub actions: Vec<PActionFreq>,
    /// Action nodes: the actor's average strategy, na x 169 flattened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strategy: Option<Vec<f32>>,
    /// Fraction of each class's combos still in the actor's range (0..1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reach: Option<Vec<f32>>,
    /// pot_share with exactly two live players: exportable to the postflop solver.
    pub exportable: bool,
    /// pot_share with exactly three live players: exportable to the 3-way solver.
    pub exportable3: bool,
    /// True when this node currently holds an explicit point lock.
    pub point_locked: bool,
    /// One entry per node along the path, plus the current node (chosen=None).
    pub history: Vec<PfHistoryStep>,
    /// Per-seat arriving range (fraction of each class's combos still held),
    /// for LIVE seats; empty vectors for folded seats. Lets the UI show the
    /// ranges that reach a terminal (e.g. the flop).
    pub reaches_all: Vec<Vec<f32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spr: Option<f64>,
    /// pot_share terminals with side pots: main pot first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub side_pots: Vec<PfSidePot>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PfSidePot {
    pub amount: f64,
    /// Positions of the live seats that can win this pot.
    pub seats: Vec<String>,
}

fn pot_type(flop: &PNode) -> crate::query::PostflopPotType {
    use crate::query::PostflopPotType::{Limped, SingleRaised, ThreeBetPlus};
    match flop.raises {
        0 => Limped,
        1 => SingleRaised,
        _ => ThreeBetPlus,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PreflopExport {
    pub pot_type: crate::query::PostflopPotType,
    pub oop_pos: String,
    pub ip_pos: String,
    pub range_oop: String,
    pub range_ip: String,
    pub pot_bb: f64,
    pub eff_stack_bb: f64,
    /// Carried over so the postflop solve rakes the same game.
    pub rake_pct: f64,
    pub rake_cap: f64,
    /// Tournament payouts, each flop player's chips behind and every other
    /// player's stack, when the preflop game pays ICM.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icm: Option<crate::icm::postflop::PostflopIcm>,
    /// What each flop player gains when a given one wins the pot, in the
    /// flop's order (games with a side game): `TreeConfig.side_gains`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side_gains: Option<Gains>,
    /// The seven-deuce prize of the flop: `TreeConfig.seven_deuce`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seven_deuce: Option<crate::seven_deuce::SevenDeucePrize>,
}

/// A three-live flop exported to the 3-way postflop solver (postflop action
/// order: first to act first).
#[derive(Debug, Clone, Serialize)]
pub struct PreflopExport3 {
    pub pot_type: crate::query::PostflopPotType,
    pub positions: Vec<String>,
    pub ranges: Vec<String>,
    pub pot_bb: f64,
    pub stacks_bb: Vec<f64>,
    pub rake_pct: f64,
    pub rake_cap: f64,
    /// Tournament payouts and every other player's stack (ICM games).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icm: Option<crate::icm::postflop::PostflopIcm>,
    /// What each flop player gains when a given one wins the pot, in the
    /// flop's order (games with a side game): `TreeConfig.side_gains`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side_gains: Option<Gains>,
    /// What of the side game the flop leaves out, for the page to say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side_note: Option<&'static str>,
}

impl PreflopSolver {
    /// The postflop ICM settings for a flop node: the game's payouts, the
    /// flop players' chips behind (heads-up only; 3-way spots take them
    /// from the tree) and the stacks of everyone else, folded players at
    /// this table included.
    fn export_icm(
        &self,
        nd: &PNode,
        flop: &[usize],
        with_behind: bool,
    ) -> Option<crate::icm::postflop::PostflopIcm> {
        let icm = self.cfg.icm.as_ref()?;
        let mut others: Vec<f64> = (0..self.n)
            .filter(|i| !flop.contains(i))
            .map(|i| self.cfg.left(i, nd.invested[i]))
            .filter(|&x| x > 1e-9)
            .collect();
        others.extend(icm.field.iter().copied());
        // the players on the flop keep their bounties, the rest are together
        let bounties = icm.bounties.as_ref().map(|b| Bounties {
            seats: flop.iter().map(|&i| b.seats[i]).collect(),
            elsewhere: (0..self.n)
                .filter(|i| !flop.contains(i))
                .fold(b.elsewhere, |sum, i| sum + b.seats[i]),
            ..b.clone()
        });
        Some(crate::icm::postflop::PostflopIcm {
            payouts: icm.payouts.clone(),
            behind: with_behind.then(|| {
                flop.iter()
                    .map(|&i| self.cfg.left(i, nd.invested[i]))
                    .collect()
            }),
            others,
            field_groups: icm.field_groups.clone(),
            bounties,
        })
    }

    /// The seven-deuce prize of a flop between two players: the others pay
    /// into it too when everyone dealt in does.
    fn export_seven_deuce(&self) -> Option<crate::seven_deuce::SevenDeucePrize> {
        let Some(crate::side_game::SideGame::SevenDeuce {
            amount,
            suited,
            everyone,
        }) = self.cfg.side_game
        else {
            return None;
        };
        let payers = if everyone { self.n - 1 } else { 1 };
        Some(crate::seven_deuce::SevenDeucePrize {
            gain: amount * payers as f64,
            pay: amount,
            suited,
        })
    }

    /// The solver for three players has no payoff that depends on the
    /// winner's cards, so such a flop leaves the seven-deuce prize out.
    fn export_side_note(&self) -> Option<&'static str> {
        self.seven_deuce
            .as_ref()
            .map(|_| "With three players this flop is solved without the seven-deuce prize.")
    }

    /// The side game's part of a flop between `flop`: what each of them gains
    /// when a given one wins the pot.
    fn export_side(&self, flop: &[usize]) -> Option<Gains> {
        let gains = self.side.as_ref()?;
        Some(
            flop.iter()
                .map(|&w| flop.iter().map(|&p| gains[w][p]).collect())
                .collect(),
        )
    }

    /// The payouts (and bounties) a flop leaf of [`Self::hu_flop_leaves`] is
    /// played for; `None` in a game for chips.
    pub fn leaf_payouts(&self, leaf: &FlopLeaf) -> Option<crate::icm::postflop::PostflopIcm> {
        let nd = &self.nodes[leaf.node];
        let seats: Vec<usize> = self
            .postflop_order()
            .into_iter()
            .filter(|&i| nd.live & (1 << i) != 0)
            .collect();
        self.export_icm(nd, &seats, true)
    }

    /// Reach-weighted aggregate frequency of each action at `node`.
    fn action_freqs(&self, node: usize, reaches: &[Vec<f32>]) -> Vec<PActionFreq> {
        let nd = &self.nodes[node];
        let actor = nd.actor as usize;
        let sigma = self.average_strategy(node);
        let na = nd.actions.len();
        let mut tot = 0f64;
        let mut freqs = vec![0f64; na];
        for h in 0..NUM_CLASSES {
            let w = reaches[actor][h] as f64;
            tot += w;
            for a in 0..na {
                freqs[a] += w * sigma[a * NUM_CLASSES + h] as f64;
            }
        }
        nd.actions
            .iter()
            .enumerate()
            .map(|(a, act)| PActionFreq {
                label: act.label.clone(),
                kind: act.kind.clone(),
                to: act.to,
                freq: if tot > 1e-12 {
                    (freqs[a] / tot) as f32
                } else {
                    0.0
                },
            })
            .collect()
    }

    fn kind_str(kind: u8) -> String {
        match kind {
            KIND_ACTION => "action",
            KIND_FOLD_WIN => "fold_win",
            _ => "pot_share",
        }
        .to_string()
    }

    fn strategy_note(&self, node: usize, unreachable: &Option<String>) -> Option<String> {
        if unreachable.is_some() {
            return unreachable.clone();
        }
        let nd = &self.nodes[node];
        if nd.kind != KIND_ACTION || self.forced_sigma(node).is_some() {
            return None;
        }
        // SAFETY: read-only query while the server holds the solver lock.
        let sums = unsafe { self.strat_sum.slice() };
        if sums[nd.data_off..nd.data_off + nd.actions.len() * NUM_CLASSES]
            .iter()
            .all(|v| *v <= 0.0)
        {
            Some(format!("Not solved — {} has no accumulated strategy at this point. Re-solve after applying the player models.", self.cfg.positions[nd.actor as usize]))
        } else {
            None
        }
    }

    pub fn node_view(&self, path: &[usize]) -> Result<PreflopNodeView, String> {
        // walk the path, capturing a ribbon entry at every node passed
        let mut node = 0usize;
        let mut reaches = self.root_reaches();
        let mut history: Vec<PfHistoryStep> = Vec::with_capacity(path.len() + 1);
        let mut unreachable = None;
        for &a in path {
            let nd = &self.nodes[node];
            if nd.kind != KIND_ACTION || a >= nd.actions.len() {
                return Err("bad path".into());
            }
            history.push(PfHistoryStep {
                strategy_note: self.strategy_note(node, &unreachable),
                kind: Self::kind_str(nd.kind),
                actor_pos: self.cfg.positions[nd.actor as usize].clone(),
                pot: nd.pot,
                actions: self.action_freqs(node, &reaches),
                chosen: Some(a),
            });
            let sigma = self.average_strategy(node);
            let actor = nd.actor as usize;
            for h in 0..NUM_CLASSES {
                reaches[actor][h] *= sigma[a * NUM_CLASSES + h];
            }
            if unreachable.is_none() && reaches[actor].iter().all(|w| *w == 0.0) {
                unreachable = Some(format!("Unreachable branch — {} never takes {} with the range arriving here under the current model/strategy. Choose a used action, or change the model and re-solve.", self.cfg.positions[actor], nd.actions[a].label));
            }
            node = self.child(node, a);
        }
        {
            let nd = &self.nodes[node];
            history.push(PfHistoryStep {
                strategy_note: self.strategy_note(node, &unreachable),
                kind: Self::kind_str(nd.kind),
                actor_pos: if nd.kind == KIND_ACTION {
                    self.cfg.positions[nd.actor as usize].clone()
                } else {
                    String::new()
                },
                pot: nd.pot,
                actions: if nd.kind == KIND_ACTION {
                    self.action_freqs(node, &reaches)
                } else {
                    Vec::new()
                },
                chosen: None,
            });
        }
        let nd = &self.nodes[node];
        let live: Vec<bool> = (0..self.n).map(|i| nd.live & (1 << i) != 0).collect();
        let kind = Self::kind_str(nd.kind);
        let (actions, strategy, reach, actor, actor_pos) = if nd.kind == KIND_ACTION {
            let actor = nd.actor as usize;
            let sigma = self.average_strategy(node);
            let actions = self.action_freqs(node, &reaches);
            let reach: Vec<f32> = (0..NUM_CLASSES)
                .map(|h| (reaches[actor][h] / class_prob(h)).min(1.0))
                .collect();
            (
                actions,
                Some(sigma),
                Some(reach),
                Some(actor),
                Some(self.cfg.positions[actor].clone()),
            )
        } else {
            (Vec::new(), None, None, None, None)
        };
        let strategy_note = self.strategy_note(node, &unreachable);
        // The postflop solvers start from one pot with chips behind every seat.
        let one_pot = nd.side_pots.is_empty();
        let exportable = unreachable.is_none()
            && nd.kind == KIND_POT_SHARE
            && nd.live.count_ones() == 2
            && one_pot;
        let exportable3 = unreachable.is_none()
            && nd.kind == KIND_POT_SHARE
            && nd.live.count_ones() == 3
            && one_pot
            && (0..self.n)
                .all(|i| nd.live & (1 << i) == 0 || self.cfg.left(i, nd.invested[i]) > 1e-9);
        let spr = if nd.kind == KIND_POT_SHARE {
            let mut min_left = f64::MAX;
            for i in 0..self.n {
                if nd.live & (1 << i) != 0 {
                    min_left = min_left.min(self.cfg.left(i, nd.invested[i]));
                }
            }
            Some((min_left / nd.pot).max(0.0))
        } else {
            None
        };
        let reaches_all: Vec<Vec<f32>> = (0..self.n)
            .map(|i| {
                if nd.live & (1 << i) != 0 {
                    (0..NUM_CLASSES)
                        .map(|h| (reaches[i][h] / class_prob(h)).min(1.0))
                        .collect()
                } else {
                    Vec::new()
                }
            })
            .collect();
        let branch_probability: f64 = reaches
            .iter()
            .map(|r| r.iter().map(|&w| w as f64).sum::<f64>())
            .product();
        Ok(PreflopNodeView {
            branch_probability,
            low_reach: !path.is_empty() && branch_probability < 1e-5,
            model_evidence: self.node_model_evidence(node, strategy_note.as_deref()),
            continuation: if unreachable.is_none() {
                self.continuation_estimate(node, &reaches)
            } else {
                None
            },
            contextual_prediction: self.contextual_status(node),
            strategy: if strategy_note.is_none() {
                strategy
            } else {
                None
            },
            strategy_note,
            kind,
            actor,
            actor_pos,
            positions: self.cfg.positions.clone(),
            pot: nd.pot,
            invested: nd.invested.clone(),
            live,
            actions,
            reach,
            exportable,
            exportable3,
            point_locked: self.point_locks.contains_key(&(node as u32)),
            spr,
            history,
            reaches_all,
            side_pots: nd
                .side_pots
                .iter()
                .map(|&(amount, mask)| PfSidePot {
                    amount,
                    seats: (0..self.n)
                        .filter(|&i| mask & (1 << i) != 0)
                        .map(|i| self.cfg.positions[i].clone())
                        .collect(),
                })
                .collect(),
        })
    }

    /// Every active point lock in tree order (sorted by DFS-preorder node index),
    /// with its path, line of actions, reach-weighted action frequencies (falling
    /// back to starting-range `class_prob` when the actor's arriving reach is
    /// empty), and whether the branch is reachable under the current strategies.
    pub fn point_locks_view(&self) -> Vec<PreflopLockView> {
        if self.point_locks.is_empty() {
            return Vec::new();
        }
        let mut idxs: Vec<u32> = self.point_locks.keys().copied().collect();
        idxs.sort_unstable();
        let mut out = Vec::with_capacity(idxs.len());
        for idx in idxs {
            let Some(path) = self.path_to_node(idx as usize) else {
                continue;
            };
            let mut cur = 0usize;
            let mut reaches = self.root_reaches();
            let mut line = Vec::with_capacity(path.len());
            for &a in &path {
                let nd = &self.nodes[cur];
                let step_actor = nd.actor as usize;
                let act = &nd.actions[a];
                line.push(PfLockLineStep {
                    actor: step_actor,
                    actor_pos: self.cfg.positions[step_actor].clone(),
                    label: act.label.clone(),
                    kind: act.kind.clone(),
                    to: act.to,
                });
                let step_sigma = self.average_strategy(cur);
                for h in 0..NUM_CLASSES {
                    reaches[step_actor][h] *= step_sigma[a * NUM_CLASSES + h];
                }
                cur = self.child(cur, a);
            }
            let nd = &self.nodes[cur];
            let actor = nd.actor as usize;
            let na = nd.actions.len();
            let sigma = &self.point_locks[&idx];
            let actor_tot: f64 = reaches[actor].iter().map(|&w| w as f64).sum();
            let use_reach = actor_tot > 1e-12;
            let reachable = reaches
                .iter()
                .all(|r| r.iter().map(|&w| w as f64).sum::<f64>() > 1e-12);
            let mut tot = 0f64;
            let mut freqs = vec![0f64; na];
            for h in 0..NUM_CLASSES {
                let w = if use_reach {
                    reaches[actor][h] as f64
                } else {
                    class_prob(h) as f64
                };
                tot += w;
                for (a, freq) in freqs.iter_mut().enumerate() {
                    *freq += w * sigma[a * NUM_CLASSES + h] as f64;
                }
            }
            let actions = nd
                .actions
                .iter()
                .enumerate()
                .map(|(a, act)| PActionFreq {
                    label: act.label.clone(),
                    kind: act.kind.clone(),
                    to: act.to,
                    freq: if tot > 1e-12 {
                        (freqs[a] / tot) as f32
                    } else {
                        0.0
                    },
                })
                .collect();
            let hands = self
                .point_edits
                .hands
                .get(&idx)
                .cloned()
                .unwrap_or_default();
            let hand_freqs = hands.first().and_then(|&first| {
                let rows = sigma.as_chunks::<NUM_CLASSES>().0;
                rows.iter()
                    .all(|row| hands.iter().all(|&h| row[h] == row[first]))
                    .then(|| rows.iter().map(|row| row[first]).collect())
            });
            out.push(PreflopLockView {
                hands,
                hand_freqs,
                path,
                line,
                actor,
                actor_pos: self.cfg.positions[actor].clone(),
                pot: nd.pot,
                bucket: nd.bucket,
                actions,
                reachable,
            });
        }
        out
    }

    /// Conditional ranges + pot/stack for a heads-up flop terminal, in the
    /// postflop solver's spot format.
    /// The ranges, pot and stacks at a flop with three live players, in
    /// postflop action order, for the 3-way postflop solver.
    pub fn export_spot_3way(&self, path: &[usize]) -> Result<PreflopExport3, String> {
        if let Some(note) = self.node_view(path)?.strategy_note {
            return Err(note);
        }
        let (node, reaches) = self.walk(path)?;
        let nd = &self.nodes[node];
        if nd.kind != KIND_POT_SHARE || nd.live.count_ones() != 3 {
            return Err("3-way export needs a flop node with exactly three live players".into());
        }
        if !nd.side_pots.is_empty() {
            return Err("3-way export does not support side pots".into());
        }
        let seats: Vec<usize> = self
            .postflop_order()
            .into_iter()
            .filter(|&i| nd.live & (1 << i) != 0)
            .collect();
        if seats
            .iter()
            .any(|&i| self.cfg.left(i, nd.invested[i]) <= 1e-9)
        {
            return Err("3-way export needs chips behind every live player".into());
        }
        let range_of = |seat: usize| -> String {
            let mut parts: Vec<String> = Vec::new();
            for (h, &rw) in reaches[seat].iter().enumerate() {
                let w = (rw / class_prob(h)).min(1.0);
                if w > 0.995 {
                    parts.push(equity::class_label(h));
                } else if w > 0.005 {
                    parts.push(format!("{}:{:.3}", equity::class_label(h), w));
                }
            }
            parts.join(",")
        };
        Ok(PreflopExport3 {
            pot_type: pot_type(nd),
            positions: seats
                .iter()
                .map(|&i| self.cfg.positions[i].clone())
                .collect(),
            ranges: seats.iter().map(|&i| range_of(i)).collect(),
            pot_bb: nd.pot,
            stacks_bb: seats
                .iter()
                .map(|&i| self.cfg.left(i, nd.invested[i]))
                .collect(),
            rake_pct: self.cfg.rake_pct,
            rake_cap: self.cfg.rake_cap,
            icm: self.export_icm(nd, &seats, false),
            side_gains: self.export_side(&seats),
            side_note: self.export_side_note(),
        })
    }

    pub fn export_spot(&self, path: &[usize]) -> Result<PreflopExport, String> {
        if let Some(note) = self.node_view(path)?.strategy_note {
            return Err(note);
        }
        let (node, reaches) = self.walk(path)?;
        let nd = &self.nodes[node];
        if nd.kind != KIND_POT_SHARE || nd.live.count_ones() != 2 {
            return Err("export needs a flop node with exactly two live players".into());
        }
        if !nd.side_pots.is_empty() {
            return Err("export does not support side pots".into());
        }
        let order = self.postflop_order();
        let live_seats: Vec<usize> = order
            .into_iter()
            .filter(|&i| nd.live & (1 << i) != 0)
            .collect();
        let (oop, ip) = (live_seats[0], live_seats[1]);
        let range_of = |seat: usize| -> String {
            let mut parts: Vec<String> = Vec::new();
            for (h, &rw) in reaches[seat].iter().enumerate() {
                let w = (rw / class_prob(h)).min(1.0);
                if w > 0.995 {
                    parts.push(equity::class_label(h));
                } else if w > 0.005 {
                    parts.push(format!("{}:{:.3}", equity::class_label(h), w));
                }
            }
            parts.join(",")
        };
        Ok(PreflopExport {
            pot_type: pot_type(nd),
            oop_pos: self.cfg.positions[oop].clone(),
            ip_pos: self.cfg.positions[ip].clone(),
            range_oop: range_of(oop),
            range_ip: range_of(ip),
            pot_bb: nd.pot,
            eff_stack_bb: self
                .cfg
                .left(oop, nd.invested[oop])
                .min(self.cfg.left(ip, nd.invested[ip])),
            rake_pct: self.cfg.rake_pct,
            rake_cap: self.cfg.rake_cap,
            icm: self.export_icm(nd, &[oop, ip], true),
            side_gains: self.export_side(&[oop, ip]),
            seven_deuce: self.export_seven_deuce(),
        })
    }

    /// Reach-weighted per-seat, per-bucket propensities under the current
    /// average strategies:
    /// - `(w, c)`: per-class weight and continue-mass over paid fold/continue
    ///   decisions (`has_fold`), so free-check nodes never inflate continue%.
    /// - `w_open`: per-(seat, bucket) reachable mass where raising/jamming is
    ///   legal (including free-check nodes like equal-blinds SB or BB vs
    ///   limps), used to weight `BUCKET_VS_3BET`'s opening/re-raising tiers.
    fn bucket_summaries(&self) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
        let sz = self.n * NUM_BUCKETS * NUM_CLASSES;
        let mut w = vec![0f64; sz];
        let mut c = vec![0f64; sz];
        let mut w_open = vec![0f64; self.n * NUM_BUCKETS];
        let mut reaches = self.root_reaches();
        let mut reach_sums = vec![1.0f64; self.n];
        self.sum_walk(
            0,
            &mut reaches,
            &mut reach_sums,
            &mut w,
            &mut c,
            &mut w_open,
        );
        (w, c, w_open)
    }

    fn sum_walk(
        &self,
        node: usize,
        reaches: &mut [Vec<f32>],
        reach_sums: &mut [f64],
        w: &mut [f64],
        c: &mut [f64],
        w_open: &mut [f64],
    ) {
        let nd = &self.nodes[node];
        if nd.kind != KIND_ACTION {
            return;
        }
        let actor = nd.actor as usize;
        if reach_sums[actor] <= 1e-15 {
            return;
        }
        let mut opp_reach = 1.0f64;
        for (q, &rs) in reach_sums.iter().enumerate() {
            if q != actor {
                opp_reach *= rs;
            }
        }
        if opp_reach <= 1e-15 {
            return;
        }
        let na = nd.actions.len();
        let sigma = self.average_strategy(node);
        let has_raise = nd
            .actions
            .iter()
            .any(|a| matches!(a.kind.as_str(), "raise" | "jam"));
        if has_raise {
            w_open[actor * NUM_BUCKETS + nd.bucket as usize] += opp_reach * reach_sums[actor];
        }
        // Free-check nodes (no fold action, e.g. BB vs limps or equal-blinds
        // SB) have fold = 0 by rule, which would count as 100% continue and
        // distort UNOPENED / VS_LIMPS ratios; still recurse through them so
        // downstream raises and re-raises carry their true reach.
        // Dead branches (`opp_reach <= 1e-15`) already returned above; live
        // branches keep actor-reach weighting on `(w, c)` to preserve the
        // existing `cont_share` ratio calibration across live raise sizes.
        let has_fold = nd.actions.iter().any(|a| a.kind == "fold");
        if has_fold {
            let base = (actor * NUM_BUCKETS + nd.bucket as usize) * NUM_CLASSES;
            for h in 0..NUM_CLASSES {
                let wt = reaches[actor][h] as f64;
                if wt <= 0.0 {
                    continue;
                }
                let mut fold = 0f64;
                for (a, act) in nd.actions.iter().enumerate() {
                    if act.kind == "fold" {
                        fold += sigma[a * NUM_CLASSES + h] as f64;
                    }
                }
                w[base + h] += wt;
                c[base + h] += wt * (1.0 - fold);
            }
        }
        let saved = reaches[actor].clone();
        let saved_sum = reach_sums[actor];
        for a in 0..na {
            let mut child_sum = 0.0f64;
            for h in 0..NUM_CLASSES {
                let v = saved[h] * sigma[a * NUM_CLASSES + h];
                reaches[actor][h] = v;
                child_sum += v as f64;
            }
            if child_sum <= 1e-15 {
                continue;
            }
            reach_sums[actor] = child_sum;
            self.sum_walk(self.child(node, a), reaches, reach_sums, w, c, w_open);
        }
        reaches[actor].copy_from_slice(&saved);
        reach_sums[actor] = saved_sum;
    }

    /// Generate a seat profile from measured or custom targets. Generic ranges
    /// use the fixed reference ordering; optional datasets supply contextual
    /// entry rates or empirical opening policies directly. A baseline solve
    /// supplies bucket reach weights (iteration > 0), not the hand ordering.
    pub fn generate_profile(
        &self,
        seat: usize,
        stats: &HudStats,
        name: &str,
    ) -> Result<(SeatProfile, ImpliedStats), String> {
        if seat >= self.n {
            return Err("no such seat".into());
        }
        validate_stats(stats)?;
        let dataset_row = stats
            .dataset
            .as_ref()
            .map(|d| d.resolve(&self.cfg, seat))
            .transpose()?;
        // In unstraddled histories BB's unopened "policy" is only a free-check
        // placeholder. Facing a live straddle it is a paid decision. Generate
        // that unsupported entry from aggregate stats instead of copying 100% calls.
        let paid_bb_entry = self.cfg.has_straddle() && seat + 1 == self.n;
        if self.iteration == 0 {
            return Err("solve the unlocked game first — profiles distort that equilibrium".into());
        }
        let (w, c, w_open) = self.bucket_summaries();
        let idx = |s: usize, b: usize, h: usize| (s * NUM_BUCKETS + b) * NUM_CLASSES + h;
        // Per-bucket reach mass for this seat and for the table average: how
        // much the baseline actually visits each bucket. Two failure modes
        // need fallbacks. (1) Structurally impossible seat/bucket pairs (the
        // first seat to act never faces limps; without limps it never faces
        // a single raise): the seat has zero mass while the table has plenty
        // — its share of the blend must go to the table no matter what the
        // naivete dial says. (2) Buckets NOBODY reaches (converged
        // equilibria never open-limp; HU has no squeeze spots): the
        // propensities are exact zeros or float noise, and ranking noise
        // fills ranges bottom-up (class-index order starts at 22/32o) — no
        // equilibrium to distort, so ordering and targets fade to card
        // appeal / human defaults. 1e-3 = ~0.1% of hands ever getting there.
        let mut m_mine = [0f64; NUM_BUCKETS];
        let mut m_table = [0f64; NUM_BUCKETS];
        for b in 0..NUM_BUCKETS {
            for h in 0..NUM_CLASSES {
                m_mine[b] += w[idx(seat, b, h)];
                for q in 0..self.n {
                    m_table[b] += w[idx(q, b, h)];
                }
            }
            m_table[b] /= self.n as f64;
        }
        let mine_conf: Vec<f64> = (0..NUM_BUCKETS)
            .map(|b| (m_mine[b] / 1e-3).min(1.0))
            .collect();
        let mine_share: Vec<f64> = (0..NUM_BUCKETS)
            .map(|b| (1.0 - stats.flatten) * mine_conf[b])
            .collect();
        let bucket_conf: Vec<f64> = (0..NUM_BUCKETS)
            .map(|b| {
                let mass = mine_share[b] * m_mine[b] + (1.0 - mine_share[b]) * m_table[b];
                (mass / 1e-3).min(1.0)
            })
            .collect();
        // per-class propensity, split by source
        let mine_table = |b: usize, h: usize, of: &Vec<f64>| -> (f64, f64) {
            let mine = if w[idx(seat, b, h)] > 1e-12 {
                of[idx(seat, b, h)] / w[idx(seat, b, h)]
            } else {
                0.0
            };
            let (mut tw, mut tv) = (0f64, 0f64);
            for q in 0..self.n {
                tw += w[idx(q, b, h)];
                tv += of[idx(q, b, h)];
            }
            let table = if tw > 1e-12 { tv / tw } else { 0.0 };
            (mine, table)
        };
        // combo-weighted baseline continue% of a bucket at an EXPLICIT
        // seat/table blend — ratios between buckets must compare the same
        // source, or a seat with no vs-raise data of its own ends up with
        // the table's (BB-defense-wide) numerator over its own tight
        // opening-rate denominator and defends more than its VPIP.
        let cont_share = |b: usize, ms: f64| -> f64 {
            let mut num = 0f64;
            for h in 0..NUM_CLASSES {
                let (mine, table) = mine_table(b, h, &c);
                num += class_combos(h) as f64 * (ms * mine + (1.0 - ms) * table);
            }
            num / 1326.0
        };
        let fourbet = stats.fourbet.unwrap_or(stats.threebet * 0.4);
        let mut targets = [(0f64, 0f64); NUM_BUCKETS]; // (continue, raise)
                                                       // Entry buckets: the measured first-in / vs-limpers rates when
                                                       // given; else PFR raises and the VPIP−PFR gap limps — the only
                                                       // reading of VPIP/PFR alone, and a poor one for regs, whose gap is
                                                       // calls (a 17/12 TAG open-limps ~2%, not 5%).
        let gap = ((stats.vpip - stats.pfr) / 100.0).max(0.0);
        let fi_raise = stats
            .open_raise
            .map(|v| v / 100.0)
            .unwrap_or(stats.pfr / 100.0);
        let fi_limp = stats.open_limp.map(|v| v / 100.0).unwrap_or(gap);
        targets[BUCKET_UNOPENED as usize] = ((fi_raise + fi_limp).min(1.0), fi_raise.min(1.0));
        let vl_raise = stats
            .iso_raise
            .map(|v| v / 100.0)
            .unwrap_or(stats.pfr / 100.0);
        let vl_limp = stats.limp_behind.map(|v| v / 100.0).unwrap_or(gap);
        targets[BUCKET_VS_LIMPS as usize] = ((vl_raise + vl_limp).min(1.0), vl_raise.min(1.0));
        // Continue-vs-aggression targets: the equilibrium's tightening ratio
        // (bucket continue% over unopened continue%, SAME data source for
        // both) applied to the player's VPIP, blended toward a plain human
        // default (a fraction of VPIP) by naiveté — naive players don't
        // tighten the way equilibrium economics say — and by bucket
        // confidence, so an unreached bucket stays sane when the profile is
        // saved and applied to a game where it IS live.
        let gated_cont = |b: u8, dflt_frac: f64, floor: f64| -> f64 {
            let bi = b as usize;
            // Both shares at the SAME seat/table blend, limited by the WEAKER
            // of the two seat-confidences: a seat with no data of its own in
            // either bucket (the last blind never acts in an unopened pot;
            // the first seat never faces limps) must fall back to the table
            // for both, or a real propensity gets divided by a structural
            // zero and the target saturates at 100%.
            let ms = mine_share[bi].min(mine_share[BUCKET_UNOPENED as usize]);
            let ratio = cont_share(bi, ms) / cont_share(BUCKET_UNOPENED as usize, ms).max(0.01);
            let obs = (ratio * stats.vpip / 100.0).min(1.0);
            let dflt = stats.vpip / 100.0 * dflt_frac;
            let w_eq =
                bucket_conf[bi].min(bucket_conf[BUCKET_UNOPENED as usize]) * (1.0 - stats.flatten);
            (w_eq * obs + (1.0 - w_eq) * dflt).clamp(floor, 1.0)
        };
        targets[BUCKET_VS_RAISE as usize] = (
            match (stats.cont_vs_raise, &stats.cont_vs_raise_bands) {
                (Some(c), _) => (c / 100.0).clamp(stats.threebet / 100.0, 1.0),
                // Bands without the single stat: anchor the band-less
                // fallback policy at the bands' mean — a mid response —
                // instead of a VPIP blend that never saw the measured data.
                (None, Some(bands)) => {
                    let mean = bands.iter().map(|(_, p)| p).sum::<f64>() / bands.len() as f64;
                    (mean / 100.0).clamp(stats.threebet / 100.0, 1.0)
                }
                (None, None) => gated_cont(BUCKET_VS_RAISE, 0.65, stats.threebet / 100.0),
            },
            stats.threebet / 100.0,
        );
        targets[BUCKET_SQUEEZE as usize] = (
            match stats.cont_squeeze {
                Some(c) => (c / 100.0).clamp(stats.squeeze / 100.0, 1.0),
                None => gated_cont(BUCKET_SQUEEZE, 0.5, stats.squeeze / 100.0),
            },
            stats.squeeze / 100.0,
        );
        targets[BUCKET_VS_3BET as usize] = (
            (1.0 - stats.fold_to_3bet / 100.0).clamp(0.0, 1.0),
            (fourbet / 100.0).clamp(0.0, 1.0),
        );
        // Position: one VPIP/PFR is the player's AVERAGE over the seats. A
        // fixed GTO prior says how much wider each seat opens than the table
        // mean (100bb cash RFI widths: 9-max UTG ~11% ... BTN ~42%, SB ~35%;
        // an n-handed table takes the LAST n-2 non-blind widths, so 6-max
        // UTG ~16%), and naivete says how much of that shape the player has
        // (0 = fully positional, 1 = the same width everywhere). Deliberately
        // NOT read off the baseline: with profiles installed the baseline is
        // seven identical ruled seats plus one exploiting hero, which is no
        // positional shape at all. Applied in full to the first-in bucket
        // and damped (sqrt) to the over-limpers bucket, where the multiway
        // pot flattens position.
        let prior: Vec<f64> = {
            const RFI: [f64; 7] = [11.0, 12.5, 14.0, 16.0, 19.5, 26.0, 42.0]; // 9-max UTG..BTN
            const SB_RFI: f64 = 35.0;
            let non_blind: Vec<usize> =
                (0..self.n).filter(|&q| !self.cfg.posted_blind(q)).collect();
            let mut p = vec![f64::NAN; self.n];
            for (j, &q) in non_blind.iter().rev().enumerate() {
                p[q] = RFI[RFI.len().saturating_sub(j + 1)]; // BTN = 42, then 26, ...; extras = 11
            }
            // blinds: a SB raises first-in ~35% when folded to; the last
            // blind (BB) never opens first-in and takes no shape
            let blinds: Vec<usize> = (0..self.n).filter(|&q| self.cfg.posted_blind(q)).collect();
            for (j, &q) in blinds.iter().enumerate() {
                p[q] = if j + 1 < blinds.len() {
                    SB_RFI
                } else {
                    f64::NAN
                };
            }
            let vals: Vec<f64> = p.iter().cloned().filter(|v| !v.is_nan()).collect();
            let mean = if vals.is_empty() {
                1.0
            } else {
                vals.iter().sum::<f64>() / vals.len() as f64
            };
            p.into_iter()
                .map(|v| {
                    if v.is_nan() {
                        1.0
                    } else {
                        (v / mean).clamp(0.3, 3.0)
                    }
                })
                .collect()
        };
        let pos_factor = |b: usize| -> f64 {
            let pos = if b == BUCKET_VS_LIMPS as usize {
                prior[seat].sqrt()
            } else {
                prior[seat]
            };
            (1.0 - stats.flatten) * pos + stats.flatten
        };
        for b in [BUCKET_UNOPENED as usize, BUCKET_VS_LIMPS as usize] {
            let (tc, tr) = targets[b];
            let f = pos_factor(b);
            let tc2 = (tc * f).min(1.0);
            let tr2 = (tr * f).min(tc2);
            targets[b] = (tc2, tr2);
        }
        // Dataset rows already contain positional/table-size effects. Applying
        // the legacy prior as well would double-count them.
        if let Some(r) = dataset_row {
            if !paid_bb_entry {
                targets[BUCKET_UNOPENED as usize] =
                    ((r.open_raise + r.open_limp) / 100.0, r.open_raise / 100.0);
            }
            targets[BUCKET_VS_LIMPS as usize] =
                ((r.iso_raise + r.limp_behind) / 100.0, r.iso_raise / 100.0);
        }

        // raw card appeal (equity vs random): how naive players rank hands —
        // high-card heavy, domination-blind
        let strength: Vec<f64> = (0..NUM_CLASSES)
            .map(|h| {
                (0..NUM_CLASSES)
                    .map(|j| class_prob(j) as f64 * self.eq.eq(h, j) as f64)
                    .sum()
            })
            .collect();
        let rank_positions = |score: &dyn Fn(usize) -> f64| -> Vec<f64> {
            let mut idxs: Vec<usize> = (0..NUM_CLASSES).collect();
            idxs.sort_by(|&x, &y| score(y).partial_cmp(&score(x)).unwrap());
            let mut rank = vec![0f64; NUM_CLASSES];
            for (pos, &h) in idxs.iter().enumerate() {
                rank[h] = pos as f64;
            }
            rank
        };
        // (the same orders `price.rs` moves the answers along)
        let [rank_str, _, rank_vs_4bet] = self.ranks.get(&self.eq);

        // One bucket policy at an explicit (continue, raise) target over a
        // REACHING RANGE `weight` (combos of each class that actually reach
        // the bucket: the full deck for cold spots, the player's own raising
        // range when it faces a 3-bet, its limp range when a limp gets
        // raised). Targets are fractions of that range; the policy is the
        // per-class probability given the class is held. Used for every
        // per-bucket policy and again per VS_RAISE size band. `rank` orders
        // the hands by raw strength: against any two cards, or vs a 4-bet.
        let build_policy_w =
            |b: usize, t_cont: f64, t_raise: f64, weight: &[f64], rank: &[f64]| -> BucketPolicy {
                let total: f64 = weight.iter().sum();
                // Continuing range ordering: blend the equilibrium's playability
                // ranking with raw card appeal by naiveté. Equilibrium defense
                // vs raises is POLARIZED (calls 53s, folds Q9o — domination is
                // priced in); naive players do the opposite, so their ranges
                // must be appeal-ordered or whale call ranges come out absurd.
                // The GTO ordering comes from the reference solve
                // (reference.rs: a clean 9-max 100bb equilibrium), by bucket:
                // what it opens with for the entry buckets, what it defends
                // with (call + 3-bet) facing a raise. NOT the current solve —
                // with profiles installed that is the previous profile's own
                // policy (self-referential) or an exploiting hero, and an
                // unconverged one is noise. Re-raise buckets go by strength: a
                // human continues vs a 3-bet with his strongest hands.
                let vs_reraise = b == BUCKET_VS_3BET as usize;
                let ref_cont = |h: usize| -> f64 {
                    match b as u8 {
                        BUCKET_VS_RAISE | BUCKET_SQUEEZE => {
                            (reference::CALL_SCORE[h] + reference::THREEBET_SCORE[h]) as f64
                        }
                        _ => reference::OPEN_SCORE[h] as f64,
                    }
                };
                let rank_eq = rank_positions(&|h| ref_cont(h) + 1e-6 * strength[h]);
                let eq_share = if vs_reraise { 0.0 } else { 1.0 - stats.flatten };
                let key = |h: usize| -> f64 { eq_share * rank_eq[h] + (1.0 - eq_share) * rank[h] };
                let mut order: Vec<usize> = (0..NUM_CLASSES).collect();
                order.sort_by(|&x, &y| {
                    key(x)
                        .partial_cmp(&key(y))
                        .unwrap()
                        .then(strength[y].partial_cmp(&strength[x]).unwrap())
                });
                let mut cont = vec![0f32; NUM_CLASSES];
                let mut acc = 0f64;
                for &h in &order {
                    if acc >= t_cont * total {
                        break;
                    }
                    let avail = weight[h];
                    if avail <= 1e-12 {
                        continue;
                    }
                    let take = (t_cont * total - acc).min(avail);
                    cont[h] = (take / avail) as f32;
                    acc += take;
                }
                // Raising slice within the continuing range: the reference
                // solve's opening order for first-in (76s before KTo — a
                // linear-by-equity raise range is what made every generated
                // opening range look the same), its 3-bet order facing a raise,
                // blended toward raw strength by naiveté (a whale raises KJo over
                // 76s). Over limpers only half the GTO order: iso-raising wants
                // domination (KTo) as much as playability. Re-raise buckets by
                // strength: a human 4-bets his strongest hands, full stop.
                let ref_raise = |h: usize| -> f64 {
                    match b as u8 {
                        BUCKET_VS_RAISE | BUCKET_SQUEEZE => reference::THREEBET_SCORE[h] as f64,
                        BUCKET_VS_3BET => 0.0,
                        _ => reference::OPEN_SCORE[h] as f64,
                    }
                };
                let rank_rr = rank_positions(&|h| ref_raise(h) + 1e-6 * strength[h]);
                // Half the GTO order for iso-raises (domination matters as much
                // as playability) and for 3-bets / squeezes (the reference
                // solve 3-bets JTs and A5s before AQs — fine for a solver, not
                // how micro or live regs build a 3-bet range).
                let r_share = if vs_reraise {
                    0.0
                } else if b == BUCKET_UNOPENED as usize {
                    1.0 - stats.flatten
                } else {
                    0.5 * (1.0 - stats.flatten)
                };
                let key_r = |h: usize| -> f64 { r_share * rank_rr[h] + (1.0 - r_share) * rank[h] };
                let mut order_r: Vec<usize> = (0..NUM_CLASSES).collect();
                order_r.sort_by(|&x, &y| {
                    key_r(x)
                        .partial_cmp(&key_r(y))
                        .unwrap()
                        .then(strength[y].partial_cmp(&strength[x]).unwrap())
                });
                let mut raise = vec![0f32; NUM_CLASSES];
                let mut racc = 0f64;
                for &h in &order_r {
                    if racc >= t_raise * total {
                        break;
                    }
                    let avail = weight[h] * cont[h] as f64;
                    if avail <= 1e-12 {
                        continue;
                    }
                    let take = (t_raise * total - racc).min(avail);
                    raise[h] = (take / weight[h]) as f32;
                    racc += take;
                }
                let call: Vec<f32> = (0..NUM_CLASSES)
                    .map(|h| (cont[h] - raise[h]).max(0.0))
                    .collect();
                let jam = vec![0f32; NUM_CLASSES];
                let (raise, jam) = if stats.raise_size == "jam" {
                    (jam.clone(), raise)
                } else {
                    (raise, jam)
                };
                BucketPolicy {
                    raise_multiples: Vec::new(),
                    raise_sizes: Vec::new(),
                    call,
                    raise,
                    jam,
                    raise_size: if stats.raise_size == "jam" {
                        "max".into()
                    } else {
                        stats.raise_size.clone()
                    },
                }
            };
        let full: Vec<f64> = (0..NUM_CLASSES).map(|h| class_combos(h) as f64).collect();
        let build_policy = |b: usize, t_cont: f64, t_raise: f64| -> BucketPolicy {
            build_policy_w(b, t_cont, t_raise, &full, rank_str)
        };
        let measured = |key: &str| -> Option<BucketPolicy> {
            let d = stats.dataset.as_ref()?;
            let i = dataset_row?.responses.get(key)?;
            let mut p = d.response_policies[*i].clone();
            p.raise_size = stats.raise_size.clone();
            if stats.raise_size == "jam" {
                for h in 0..NUM_CLASSES {
                    p.jam[h] += p.raise[h];
                    p.raise[h] = 0.0;
                }
                p.raise_size = "max".into();
                p.raise_sizes.clear();
                p.raise_multiples.clear();
            }
            Some(p)
        };
        let mut buckets: Vec<Option<BucketPolicy>> = Vec::with_capacity(NUM_BUCKETS);
        let free_limp =
            self.cfg.posts[seat] + 1e-9 >= self.cfg.posts.iter().copied().fold(0.0, f64::max);
        let mut limp_contexts = Vec::new();
        // Put the seat's actual check/call situation first for the editor.
        for free in [free_limp, !free_limp] {
            for limpers in 1..=3 {
                let key = format!("limps_{}_{limpers}", if free { "free" } else { "paid" });
                if let Some(policy) = measured(&key) {
                    limp_contexts.push(LimpContextPolicy {
                        limpers,
                        free_check: free,
                        policy,
                    });
                }
            }
        }
        // Weight a player's own raising hands by how often the baseline
        // gives this seat each opportunity. A squeeze counts as a 3-bet.
        let threebet_spots = [BUCKET_VS_RAISE, BUCKET_SQUEEZE];
        let raising_hands = |buckets: &[Option<BucketPolicy>], spots: &[u8]| {
            let mass = |b: u8| w_open[seat * NUM_BUCKETS + b as usize].max(0.0);
            let total: f64 = spots.iter().map(|&b| mass(b)).sum();
            if total <= 1e-9 {
                return None;
            }
            let weights = (0..NUM_CLASSES)
                .map(|h| {
                    let mut m = 0.0;
                    for &b in spots {
                        if let Some(p) = &buckets[b as usize] {
                            m += mass(b) / total * (p.raise[h] + p.jam[h]).min(1.0) as f64;
                        }
                    }
                    class_combos(h) as f64 * m
                })
                .collect::<Vec<_>>();
            Some(weights)
        };
        let mut raise_range = vec![0f64; NUM_CLASSES];
        for (b, &(t_cont, t_raise)) in targets.iter().enumerate() {
            if b == BUCKET_VS_LIMPS as usize {
                if let Some(c) = limp_contexts
                    .iter()
                    .find(|c| c.free_check == free_limp && c.limpers == 1)
                {
                    buckets.push(Some(c.policy.clone()));
                    continue;
                }
            }
            if b != BUCKET_VS_3BET as usize {
                let key = match b as u8 {
                    BUCKET_VS_LIMPS => "limps",
                    BUCKET_VS_RAISE => "raise",
                    BUCKET_SQUEEZE => "squeeze",
                    _ => "",
                };
                if let Some(p) = measured(key) {
                    buckets.push(Some(p));
                    continue;
                }
            }
            if b == BUCKET_UNOPENED as usize && !paid_bb_entry {
                if let Some(p) = dataset_row.and_then(|r| r.opening.as_ref()) {
                    let mut p = p.clone();
                    p.raise_size = stats.raise_size.clone();
                    if stats.raise_size == "jam" {
                        for h in 0..NUM_CLASSES {
                            p.jam[h] += p.raise[h];
                            p.raise[h] = 0.0;
                        }
                        p.raise_size = "max".into();
                        p.raise_sizes.clear();
                        p.raise_multiples.clear();
                    }
                    buckets.push(Some(p));
                    continue;
                }
            }
            if b == BUCKET_VS_3BET as usize {
                // HUD "fold to 3-bet" is defined for the FIRST raiser: fill
                // the re-raise policy over the hands this seat OPENS with —
                // first-in or over limpers, weighted by how often the
                // baseline puts the seat in each spot (UTG never faces
                // limps; the BB never opens first-in). A seat that opens
                // nowhere falls back to its cold-raise ranges, then to the deck.
                for spots in [[BUCKET_UNOPENED, BUCKET_VS_LIMPS], threebet_spots] {
                    if let Some(weights) = raising_hands(&buckets, &spots) {
                        raise_range = weights;
                        if raise_range.iter().sum::<f64>() >= 1.0 {
                            break;
                        }
                    }
                }
                // "fold to 3-bet" is a share of the hands he RAISED, not of
                // the deck: filled over the raising range (falls back to the
                // deck for a player who never raises)
                let pol = if let Some(p) = measured("reraise") {
                    p
                } else if raise_range.iter().sum::<f64>() >= 1.0 {
                    build_policy_w(b, t_cont, t_raise, &raise_range, rank_str)
                } else {
                    build_policy(b, t_cont, t_raise)
                };
                buckets.push(Some(pol));
            } else {
                buckets.push(Some(build_policy(b, t_cont, t_raise)));
            }
        }
        // Condition each defense on the range that actually reached it.
        // Taking the union inflated defense for the narrower first-in range.
        let defense_for = |entry: u8| {
            stats.cont_vs_raise_limped.and_then(|pct| {
                let p = buckets[entry as usize].as_ref()?;
                let wt: Vec<f64> = (0..NUM_CLASSES)
                    .map(|h| class_combos(h) as f64 * p.call[h].min(1.0) as f64)
                    .collect();
                if wt.iter().sum::<f64>() < 1.0 {
                    return None;
                }
                let t_cont = (pct / 100.0).clamp(0.0, 1.0);
                Some(build_policy_w(
                    BUCKET_VS_RAISE as usize,
                    t_cont,
                    0.03f64.min(t_cont),
                    &wt,
                    rank_str,
                ))
            })
        };
        let limp_unopened = measured("limp_defense").or_else(|| defense_for(BUCKET_UNOPENED));
        let limp_defense = measured("limp_defense").or_else(|| defense_for(BUCKET_VS_LIMPS));
        // Size-banded VS_RAISE: one policy per (max_faced_to_bb, continue%)
        // band, built by the same machinery at that band's continue target
        // (raise share stays the 3-bet stat). The legacy single policy above
        // remains the band-less fallback.
        let vs_raise_bands = if measured("raise").is_some() {
            // Published size estimates (or their explicitly pooled fallback)
            // must supersede the old reference-filled HUD bands in real play.
            Some(
                [
                    (2.5, "raise_2.5"),
                    (3.5, "raise_3.5"),
                    (5.0, "raise_5"),
                    (999.0, "raise_999"),
                ]
                .iter()
                .map(|&(to, key)| (to, measured(key).or_else(|| measured("raise")).unwrap()))
                .collect(),
            )
        } else {
            stats.cont_vs_raise_bands.as_ref().map(|bands| {
                bands
                    .iter()
                    .map(|&(max_to, pct)| {
                        let t_cont = (pct / 100.0).clamp(stats.threebet / 100.0, 1.0);
                        (
                            max_to,
                            build_policy(BUCKET_VS_RAISE as usize, t_cont, stats.threebet / 100.0),
                        )
                    })
                    .collect::<Vec<_>>()
            })
        };

        let combo_pct = |v: &Vec<f32>| -> f64 {
            (0..NUM_CLASSES)
                .map(|h| class_combos(h) as f64 * v[h] as f64)
                .sum::<f64>()
                / 1326.0
                * 100.0
        };
        let bp = |b: u8| buckets[b as usize].as_ref().unwrap();
        let cont_pct = |b: u8| {
            let p = bp(b);
            combo_pct(&p.call) + combo_pct(&p.raise) + combo_pct(&p.jam)
        };
        let aggr_pct = |b: u8| {
            let p = bp(b);
            combo_pct(&p.raise) + combo_pct(&p.jam)
        };
        let weighted_continue = |p: &BucketPolicy, weights: &[f64], total: f64| {
            let continued: f64 = (0..NUM_CLASSES)
                .map(|h| weights[h] * (p.call[h] + p.raise[h] + p.jam[h]) as f64)
                .sum();
            continued / total * 100.0
        };
        let cont_vs_3bet = {
            let tot: f64 = raise_range.iter().sum();
            if tot >= 1.0 {
                weighted_continue(bp(BUCKET_VS_3BET), &raise_range, tot)
            } else {
                cont_pct(BUCKET_VS_3BET)
            }
        };
        // A number is about an ordinary raise, or one of its size band, and
        // moves with the price from there.
        let sized = stats
            .dataset
            .as_ref()
            .is_some_and(|d| !d.raise_tilts.is_empty());
        let usual_prices = price::LAWS
            .iter()
            .filter(|law| {
                !sized
                    && match law.key {
                        "limp_defense" => limp_defense.is_some() || limp_unopened.is_some(),
                        "vs_4bet" => stats.fold_to_4bet.is_some(),
                        // (an answer measured hand by hand is the seat's own)
                        key => measured(key).is_none(),
                    }
            })
            .flat_map(|law| {
                let bands: Vec<f64> = (law.key == "raise")
                    .then_some(vs_raise_bands.as_ref())
                    .flatten()
                    .map_or(vec![], |b| b.iter().map(|&(up_to, _)| up_to).collect());
                let single = Prices::ordinary(law.key, self.n).unwrap_or(law.usual);
                std::iter::once((law.key.to_string(), single))
                    .chain(Prices::of_bands(&bands, self.n))
            })
            .collect::<std::collections::BTreeMap<_, _>>()
            .into();
        // Fit a separate range only on explicit request. Copying the fold
        // number into the opening-range fit would keep almost every 3-bet.
        // Use the existing re-raise rate for the strongest continuing hands,
        // by their equity against the hands that make a 4-bet: ranked against
        // any two cards a nit folded AK every time and called with TT.
        let (vs_4bet, cont_vs_4bet) = if let Some(fold) = stats.fold_to_4bet {
            let weights = raising_hands(&buckets, &threebet_spots)
                .filter(|w| w.iter().sum::<f64>() > 1e-9)
                .unwrap_or_else(|| {
                    // This seat might never face an open in the baseline.
                    // Its saved profile can still be used in another game.
                    let from_bucket = |b: u8| -> Vec<f64> {
                        let p = bp(b);
                        (0..NUM_CLASSES)
                            .map(|h| full[h] * (p.raise[h] + p.jam[h]).min(1.0) as f64)
                            .collect()
                    };
                    let vs_raise = from_bucket(BUCKET_VS_RAISE);
                    if vs_raise.iter().sum::<f64>() > 1e-9 {
                        vs_raise
                    } else {
                        from_bucket(BUCKET_SQUEEZE)
                    }
                });
            let total: f64 = weights.iter().sum();
            let b = BUCKET_VS_3BET as usize;
            let p = build_policy_w(
                b,
                1.0 - fold / 100.0,
                targets[b].1,
                if total > 1e-9 { &weights } else { &full },
                rank_vs_4bet,
            );
            let implied = (total > 1e-9).then(|| weighted_continue(&p, &weights, total));
            (Some(p), implied)
        } else {
            (None, None)
        };
        let implied = ImpliedStats {
            context_note: stats.dataset.as_ref().map(|d| d.note(&self.cfg)),
            vpip: cont_pct(BUCKET_UNOPENED),
            pfr: aggr_pct(BUCKET_UNOPENED),
            threebet: aggr_pct(BUCKET_VS_RAISE),
            cont_vs_raise: cont_pct(BUCKET_VS_RAISE),
            squeeze: aggr_pct(BUCKET_SQUEEZE),
            cont_vs_3bet,
            cont_vs_4bet,
        };
        Ok((
            SeatProfile {
                name: name.to_string(),
                buckets,
                vs_raise_bands,
                postflop: None,
                limp_defense,
                response: Some(ProfileResponse {
                    contextual_reraise: stats
                        .dataset
                        .as_ref()
                        .and_then(|d| d.contextual_reraise.clone()),
                    limp_unopened,
                    adaptive_from: None,
                    source_stats: Some(stats.clone()),
                    cold_reraise: measured("cold_reraise"),
                    vs_4bet,
                    limp_contexts,
                    // "every raise is a jam" is a what-if, not the measured play
                    raise_tilts: stats
                        .dataset
                        .as_ref()
                        .filter(|_| stats.raise_size != "jam")
                        .map(|d| d.raise_tilts.clone())
                        .unwrap_or_default(),
                    usual_prices,
                    painted_hands: Default::default(),
                }),
            },
            implied,
        ))
    }

    /// Estimated arena memory in MB (regrets + strategy sums).
    pub fn arena_mb(&self) -> f64 {
        (self.arena_len * 2 * 4) as f64 / 1e6
    }
}

/// Validate a preflop config without allocating or traversing the game tree.
pub fn validate_config(cfg: &PreflopConfig) -> Result<(), String> {
    validate(cfg).map(|_| ())
}

/// Structural checks plus the hard ECONOMIC invariants: every number finite,
/// no chip-minting rake, no over-stack sizes, a sane jam threshold.
///
/// Deliberately NOT enforced: a minimum open size (real-poker min-open =
/// biggest blind + last raise). "Any raise sizes" is an advertised study
/// feature (limps exist, min-raise conventions vary), and the builder handles
/// sub-minimum opens consistently — `next_state_of` recomputes `last_raise`
/// from the actual open and `legal_actions_of` clamps every RE-raise up to a
/// legal increment — so a 1.5bb open is an unusual config, not a broken one.
fn validate(cfg: &PreflopConfig) -> Result<usize, String> {
    let n = cfg.positions.len();
    if !(2..=9).contains(&n) {
        return Err("2..9 positions required".into());
    }
    if cfg.posts.len() != n {
        return Err("posts must align with positions".into());
    }
    if let Some(name) = cfg.leaf_net_3p.as_deref() {
        leaf3::shipped3(name)?;
        if cfg.realization != "leafnet" {
            return Err(
                "the three-player leaf net (leaf_net_3p) needs realization \"leafnet\"".into(),
            );
        }
    }
    if let Some(name) = cfg.leaf_net_icm.as_deref() {
        leaf_icm::shipped_icm(name)?;
        if cfg.realization != "leafnet" || cfg.icm.is_none() {
            return Err(
                "the payout net (leaf_net_icm) needs realization \"leafnet\" and tournament payouts"
                    .into(),
            );
        }
        if cfg
            .icm
            .as_ref()
            .is_none_or(|i| i.stack_off != icm::default_stack_off())
        {
            return Err(format!(
                "the payout net (leaf_net_icm) requires the default icm.stack_off ({})",
                icm::default_stack_off()
            ));
        }
    }
    if cfg.utg_straddle && cfg.straddle.is_some() {
        return Err("set `utg_straddle` or `straddle`, not both".into());
    }
    if cfg.utg_straddle
        && (n < 3
            || cfg.posts[n - 1] <= 0.0
            || cfg.posts[n - 2] <= 0.0
            || cfg.posts[n - 2] > cfg.posts[n - 1]
            || cfg.posts[0] < 2.0 * cfg.posts[n - 1]
            || cfg.posts[1..n - 2].iter().any(|p| *p != 0.0))
    {
        return Err("UTG straddle requires 3+ seats, SB/BB in the last two seats, and posts[0] at least twice BB".into());
    }
    if let Some(setup) = &cfg.straddle {
        let seats = &setup.seats;
        if n < 4 {
            return Err("this straddle needs 4 or more players".into());
        }
        if seats.is_empty()
            || seats.iter().any(|&q| q + 2 >= n)
            || (1..seats.len()).any(|i| seats[..i].contains(&seats[i]))
        {
            return Err("straddle seats must be different seats, none of them a blind".into());
        }
        if seats.len() == 1 && seats[0] == 0 {
            return Err("one straddle on the first seat is `utg_straddle`".into());
        }
        if setup.utg_first && seats.len() != 1 {
            return Err("the first seat can only start the action around a single straddle".into());
        }
        if cfg.posts[n - 1] <= 0.0
            || cfg.posts[n - 2] <= 0.0
            || cfg.posts[n - 2] > cfg.posts[n - 1]
            || (0..n - 2).any(|q| !seats.contains(&q) && cfg.posts[q] != 0.0)
        {
            return Err(
                "a straddle needs the small and big blind in the last two seats and no other posts"
                    .into(),
            );
        }
        let mut least = 2.0 * cfg.posts[n - 1];
        for &q in seats {
            // (NaN fails this too, so it never reaches the tree)
            if matches!(
                cfg.posts[q].partial_cmp(&(least - 1e-9)),
                None | Some(std::cmp::Ordering::Less)
            ) {
                return Err(format!(
                    "{}'s straddle must be at least {} bb, double the post before it",
                    cfg.positions[q], least
                ));
            }
            least = 2.0 * cfg.posts[q];
        }
    }
    if cfg.has_straddle() {
        // A first raise is at least double the last (biggest) straddle.
        let straddle = cfg
            .straddle_seats()
            .iter()
            .map(|&q| cfg.posts[q])
            .fold(0.0, f64::max);
        for sizes in
            std::iter::once(&cfg.open_raises).chain(cfg.open_raises_by_seat.iter().flatten())
        {
            if sizes
                .iter()
                .any(|&to| to < 2.0 * straddle - 1e-9 && to < cfg.max_stack() - 1e-9)
            {
                return Err(format!(
                    "With a {} bb {}straddle, opening raises must be at least {} bb (or all-in)",
                    straddle,
                    if cfg.utg_straddle { "UTG " } else { "" },
                    2.0 * straddle
                ));
            }
        }
    }
    // Finiteness before the range checks: NaN passes every ordinary
    // comparison (NaN <= x is false) and would sail through into the tree.
    if !cfg.stack.is_finite() {
        return Err(format!(
            "stack must be a finite bb amount, got {}",
            cfg.stack
        ));
    }
    if let Some(p) = cfg.posts.iter().find(|p| !p.is_finite() || **p < 0.0) {
        return Err(format!("posts must be finite and >= 0, got {p}"));
    }
    if !cfg.ante.is_finite() || cfg.ante < 0.0 {
        return Err(format!("ante must be finite and >= 0, got {}", cfg.ante));
    }
    if !cfg.bb_ante.is_finite() || cfg.bb_ante < 0.0 {
        return Err(format!(
            "bb_ante must be finite and >= 0, got {}",
            cfg.bb_ante
        ));
    }
    if !cfg.splash.is_finite() || cfg.splash < 0.0 {
        return Err(format!(
            "splash must be finite and >= 0, got {}",
            cfg.splash
        ));
    }
    if cfg.splash != 0.0 && cfg.icm.is_some() {
        // chips from outside the table would change every prize equity
        return Err("a splash pot cannot be combined with tournament payouts (ICM)".into());
    }
    if cfg.posts.iter().sum::<f64>() + cfg.ante_total() + cfg.splash <= 1e-9 {
        return Err("starting pot must be positive (set blinds, antes or splash)".into());
    }
    let biggest_post = cfg.posts.iter().cloned().fold(0.0, f64::max);
    if let Some(stacks) = &cfg.stacks {
        if stacks.len() != n {
            return Err(format!("stacks must have one entry per seat ({n})"));
        }
        if let Some(v) = stacks.iter().find(|v| !v.is_finite()) {
            return Err(format!("stacks must be finite bb amounts, got {v}"));
        }
        if let Some(i) = (0..n).find(|&i| stacks[i] <= cfg.posts[i]) {
            return Err(format!(
                "{}'s {} bb stack must exceed its {} bb post",
                cfg.positions[i], stacks[i], cfg.posts[i]
            ));
        }
    }
    if cfg.max_stack() <= biggest_post {
        return Err("stack must exceed the biggest blind".into());
    }
    for (name, seats) in [
        ("call_only_seats", &cfg.call_only_seats),
        ("no_cold_call_seats", &cfg.no_cold_call_seats),
        ("no_limp_seats", &cfg.no_limp_seats),
    ] {
        if let Some(s) = seats.iter().find(|&&s| s >= n) {
            return Err(format!("{name} index {s} out of range for {n} seats"));
        }
    }
    for (name, per) in [
        ("open_raises_by_seat", &cfg.open_raises_by_seat),
        ("raise_mults_by_seat", &cfg.raise_mults_by_seat),
        ("fourbet_mults_by_seat", &cfg.fourbet_mults_by_seat),
    ] {
        if let Some(per) = per {
            if per.len() != n {
                return Err(format!("{name} must have one entry per seat ({n})"));
            }
            for sizes in per {
                if let Some(v) = sizes.iter().find(|v| !v.is_finite() || **v <= 0.0) {
                    return Err(format!("{name} sizes must be finite and > 0, got {v}"));
                }
            }
            if name == "open_raises_by_seat" {
                for sizes in per {
                    if let Some(v) = sizes.iter().find(|v| **v > cfg.max_stack()) {
                        return Err(format!(
                            "{name} size {v} exceeds the {} bb stack (enable add_allin for jams)",
                            cfg.max_stack()
                        ));
                    }
                }
            }
        }
    }
    // A list that leaves the limp only to seats with nothing to call (the big
    // blind) is a game without limps.
    let has_limp = cfg.limp
        && (cfg.no_limp_seats.is_empty()
            || (0..n).any(|seat| cfg.may_limp(seat) && cfg.posts[seat] < biggest_post - 1e-9));
    if cfg.call_only_seats.len() == n && !has_limp {
        return Err("all seats call-only with no limp leaves no way to enter a pot".into());
    }
    for &o in &cfg.open_raises {
        if !o.is_finite() || o <= 0.0 {
            return Err(format!("open_raises sizes must be finite and > 0, got {o}"));
        }
        if o > cfg.max_stack() {
            return Err(format!(
                "open_raises size {o} exceeds the {} bb stack (enable add_allin for jams)",
                cfg.max_stack()
            ));
        }
    }
    for &m in cfg
        .raise_mults
        .iter()
        .chain(cfg.fourbet_mults.iter().flatten())
        .chain(cfg.raise_mults_oop.iter().flatten())
        .chain(cfg.fourbet_mults_oop.iter().flatten())
    {
        if !m.is_finite() || m <= 0.0 {
            return Err(format!("raise_mults must be finite and > 0, got {m}"));
        }
    }
    for (name, extra) in [
        ("limper_extra", cfg.limper_extra),
        ("caller_extra", cfg.caller_extra),
    ] {
        if !extra.is_finite() || extra < 0.0 {
            return Err(format!("{name} must be finite and >= 0, got {extra}"));
        }
    }
    // > 1 would let a raise land ABOVE the stack (the jam clamp could no
    // longer catch it): invested chips that don't exist. NaN fails the
    // first comparison.
    if !(cfg.allin_threshold > 0.0 && cfg.allin_threshold <= 1.0) {
        return Err(format!(
            "allin_threshold must be in (0, 1], got {}",
            cfg.allin_threshold
        ));
    }
    // NOTE: preflop rake_pct is a PERCENT (5.0 = 5%), unlike the postflop
    // engine's fraction. Negative rake mints chips at every raked terminal;
    // >= 100% makes effective pots non-positive.
    if !cfg.rake_pct.is_finite() || cfg.rake_pct < 0.0 || cfg.rake_pct >= 100.0 {
        return Err(format!(
            "rake_pct is a percent and must be in [0, 100), got {}",
            cfg.rake_pct
        ));
    }
    if !cfg.rake_cap.is_finite() || cfg.rake_cap < 0.0 {
        return Err(format!(
            "rake_cap must be finite and >= 0, got {}",
            cfg.rake_cap
        ));
    }
    // Opens at or below the biggest post are silently dropped by
    // `legal_actions_of` (and with max_raises = 0 no raise — jam included —
    // is ever offered); without a limp such a config would build a
    // fold-only root instead of anything the user meant.
    let has_open = cfg.max_raises > 0
        && (0..n).any(|seat| {
            !cfg.call_only_seats.contains(&seat)
                && (cfg.add_allin || cfg.opens_of(seat).iter().any(|&o| o > biggest_post + 1e-9))
        });
    if !has_limp && !has_open {
        return Err(
            "no legal opening actions: enable limp, all-in or an open raise above the biggest blind"
                .into(),
        );
    }
    if let Some(icm) = &cfg.icm {
        icm.validate(cfg, n)?;
    }
    if let Some(game) = &cfg.side_game {
        if cfg.icm.is_some() {
            return Err(crate::side_game::NOT_WITH_ICM.into());
        }
        game.validate(n)?;
    }
    Ok(n)
}

fn root_state(cfg: &PreflopConfig, n: usize) -> BuildState {
    BuildState {
        invested: (0..n).map(|i| cfg.posts[i] + cfg.ante_of(i)).collect(),
        folded: 0,
        allin: 0,
        needs: (1u32 << n) - 1,
        to_call: cfg.posts.iter().cloned().fold(0.0, f64::max),
        last_raise: cfg.posts.iter().cloned().fold(0.0, f64::max).max(1.0),
        raises: 0,
        raised: 0,
        lines: vec![0; n],
        pasts: vec![0; n],
        limpers: 0,
        callers: 0,
        call_money: 0.0,
        next_seat: cfg.first_to_act(),
        aggressor: 255,
        acted: vec![-1.0; n],
    }
}

fn next_actor_of(cfg: &PreflopConfig, n: usize, st: &BuildState) -> Option<usize> {
    let mut s = st.next_seat;
    for _ in 0..n {
        let bit = 1u32 << s;
        if st.folded & bit == 0 && st.allin & bit == 0 && st.needs & bit != 0 {
            return Some(s);
        }
        s = cfg.next_to_act(s);
    }
    None
}

/// Legal actions for `actor` — the single source of truth shared by the
/// real tree builder and the size estimator (ante is dead money: only
/// invested-minus-ante counts toward matching the bet).
///
/// Stacks are per seat. A seat that cannot cover the bet calls all-in for
/// less. A raise is capped at the deepest stack still able to call it (the
/// rest would be returned uncalled), so it is offered only when someone
/// behind can still put in chips. A seat that already acted may not re-raise
/// an all-in for less than a full raise. With equal stacks every one of
/// these rules reduces to the single-stack tree.
fn legal_actions_of(cfg: &PreflopConfig, st: &BuildState, actor: usize) -> Vec<PAction> {
    let inv_live = st.invested[actor] - cfg.ante_of(actor);
    let own = cfg.stack_of(actor);
    let owed = (st.to_call - inv_live).max(0.0);
    let mut acts: Vec<PAction> = Vec::new();
    if owed > 1e-9 {
        acts.push(PAction {
            kind: "fold".into(),
            to: 0.0,
            label: "Fold".into(),
        });
        // call (limp when no raise yet). A seat whose stack cannot top the
        // bet can always call all-in: it has no raise to make instead.
        let short = own < st.to_call - 1e-9;
        let allin_call = own <= st.to_call + 1e-9;
        let limp = cfg.may_limp(actor);
        if st.raises > 0 || limp || allin_call {
            let to = st.to_call.min(own);
            let label = if short || (st.raises == 0 && !limp) {
                format!("Call all-in {}", trim(to))
            } else if st.raises == 0 {
                format!("Limp {}", trim(to))
            } else {
                format!("Call {}", trim(to))
            };
            acts.push(PAction {
                kind: "call".into(),
                to,
                label,
            });
        }
    } else {
        acts.push(PAction {
            kind: "check".into(),
            to: st.to_call,
            label: "Check".into(),
        });
    }
    // The most any other live seat could still match.
    let cover = (0..st.invested.len())
        .filter(|&q| q != actor && (st.folded | st.allin) & (1 << q) == 0)
        .map(|q| cfg.stack_of(q))
        .fold(0.0, f64::max);
    let cap = own.min(cover);
    let reopened = st.acted[actor] < 0.0 || st.to_call - st.acted[actor] >= st.last_raise - 1e-9;
    if st.raises < cfg.max_raises
        && !cfg.call_only_seats.contains(&actor)
        && reopened
        && cap > st.to_call + 1e-9
    {
        let mut tos: Vec<f64> = Vec::new();
        if st.raises == 0 {
            // Over limpers every open grows by a fixed amount per limper.
            let extra = cfg.limper_extra * st.limpers as f64;
            tos.extend(cfg.opens_of(actor).iter().map(|open| open + extra));
        } else {
            // A re-raise is a multiple of the raise it faces plus the money
            // of the players who called that raise, and may use its own
            // multipliers when the raiser has position.
            let oop = (cfg.raise_mults_oop.is_some() || cfg.fourbet_mults_oop.is_some())
                && cfg.out_of_position(actor, st.aggressor as usize);
            let extra = cfg.caller_extra * st.call_money;
            for m in cfg.mults_of(actor, st.raises, oop) {
                let to = (st.to_call * m + extra).max(st.to_call + st.last_raise);
                tos.push(to);
            }
        }
        if cfg.add_allin {
            tos.push(cap);
        }
        let mut seen: Vec<f64> = Vec::new();
        for mut to in tos {
            if to >= cfg.allin_threshold * cap {
                to = cap;
            }
            if to <= st.to_call + 1e-9 {
                continue;
            }
            if seen.iter().any(|&x| (x - to).abs() < 1e-9) {
                continue;
            }
            seen.push(to);
            let jam = (to - cap).abs() < 1e-9;
            acts.push(PAction {
                kind: if jam { "jam" } else { "raise" }.into(),
                to,
                label: if jam {
                    format!("All-in {}", trim(to))
                } else if st.raises == 0 {
                    format!("Raise {}", trim(to))
                } else {
                    format!("{}-bet {}", st.raises + 2, trim(to))
                },
            });
        }
    }
    if cold_call_barred(cfg, st, actor) && acts.iter().any(|a| a.kind == "raise" || a.kind == "jam")
    {
        acts.retain(|a| a.kind != "call");
    }
    acts
}

/// Whether the settings take the call away from `actor` here, as long as it
/// has a raise (`no_cold_call_seats`).
fn cold_call_barred(cfg: &PreflopConfig, st: &BuildState, actor: usize) -> bool {
    cfg.no_cold_call_seats.contains(&actor)
        && st.raises > 0
        && st.acted[actor] < 0.0
        && st.allin & (1 << st.aggressor) == 0
}

/// State after `actor` takes `a` — shared by builder and estimator.
fn next_state_of(
    cfg: &PreflopConfig,
    n: usize,
    st: &BuildState,
    actor: usize,
    a: &PAction,
) -> BuildState {
    let mut ns = BuildState {
        invested: st.invested.clone(),
        folded: st.folded,
        allin: st.allin,
        needs: st.needs & !(1 << actor),
        to_call: st.to_call,
        last_raise: st.last_raise,
        raises: st.raises,
        raised: st.raised,
        lines: st.lines.clone(),
        pasts: st.pasts.clone(),
        limpers: st.limpers,
        callers: st.callers,
        call_money: st.call_money,
        next_seat: cfg.next_to_act(actor),
        aggressor: st.aggressor,
        acted: st.acted.clone(),
    };
    ns.acted[actor] = st.to_call;
    let own = cfg.stack_of(actor);
    match a.kind.as_str() {
        "fold" => {
            ns.folded |= 1 << actor;
        }
        "check" | "call" => {
            // `a.to` is the faced amount, or the whole stack when short.
            ns.invested[actor] = a.to + cfg.ante_of(actor);
            if (a.to - own).abs() < 1e-9 {
                ns.allin |= 1 << actor;
            }
            if a.kind == "call" {
                ns.lines[actor] = st.lines[actor] << 4 | price::step(bucket_of(st), false);
                if st.raises == 0 {
                    ns.limpers += 1;
                } else {
                    ns.callers += 1;
                    ns.call_money += a.to;
                }
            }
        }
        _ => {
            ns.invested[actor] = a.to + cfg.ante_of(actor);
            let all_in = (a.to - own).abs() < 1e-9;
            // An all-in short of a full raise leaves the minimum raise as it was.
            if !all_in || a.to - st.to_call >= st.last_raise - 1e-9 {
                ns.last_raise = a.to - st.to_call;
            }
            ns.aggressor = actor as u8;
            ns.to_call = a.to;
            ns.raises = st.raises + 1;
            ns.raised |= 1 << actor;
            ns.lines[actor] = st.lines[actor] << 4 | price::step(bucket_of(st), true);
            ns.callers = 0; // a raise starts a fresh calling round
            ns.call_money = 0.0;
            ns.acted[actor] = a.to;
            if all_in {
                ns.allin |= 1 << actor;
            }
            // a raise re-opens action for every live player behind
            ns.needs = (((1u32 << n) - 1) & !ns.folded & !ns.allin) & !(1 << actor);
        }
    }
    ns
}

/// The pot: what every seat has put in, plus the splash when there is one
/// (the test keeps a game without one on the sum it always had, bit for bit).
#[inline]
fn pot_of(cfg: &PreflopConfig, invested: &[f64]) -> f64 {
    let bets: f64 = invested.iter().sum();
    if cfg.splash != 0.0 {
        bets + cfg.splash
    } else {
        bets
    }
}

/// The settled pots: per-seat amounts to award, and (amount, eligible
/// live-seat mask) per pot.
type SettledPots = (Vec<f64>, Vec<(f64, u32)>);

/// Settle a POT_SHARE terminal's money: return the top contributor's
/// uncalled chips, then split the pot into a main pot and side pots by
/// all-in level. Returns None when nothing changes and there is one pot
/// (always so with equal stacks), so those terminals stay bit-identical.
///
/// Antes, a splash and folded seats' chips are dead money: antes and the
/// splash go to the main pot, folded chips to every pot their contribution
/// reaches. Each pot is (amount, mask of live seats eligible to win it).
fn settle_pots(cfg: &PreflopConfig, invested: &[f64], live: u32) -> Option<SettledPots> {
    let n = invested.len();
    let is_live = |i: usize| live & (1 << i) != 0;
    // What each seat bet, on the common base of the per-seat ante: only the
    // big blind holds the big blind ante, and it is never returned.
    let bet = |i: usize| invested[i] - cfg.bb_extra(i);
    let top = (0..n)
        .filter(|&i| is_live(i))
        .max_by(|&a, &b| bet(a).partial_cmp(&bet(b)).unwrap())?;
    let second = (0..n)
        .filter(|&q| q != top)
        .map(bet)
        .fold(f64::MIN, f64::max);
    let mut inv = invested.to_vec();
    let refunded = bet(top) > second + 1e-9;
    if refunded {
        inv[top] = second + cfg.bb_extra(top);
    }
    let mut levels: Vec<f64> = (0..n)
        .filter(|&i| is_live(i))
        .map(|i| inv[i] - cfg.ante_of(i))
        .collect();
    levels.sort_by(|a, b| a.partial_cmp(b).unwrap());
    levels.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    if levels.len() < 2 {
        return if refunded {
            Some((inv, Vec::new()))
        } else {
            None
        };
    }
    let mut pots = Vec::with_capacity(levels.len());
    let mut prev = 0.0;
    for (k, &level) in levels.iter().enumerate() {
        let mut amount: f64 = (0..n)
            .map(|i| (inv[i] - cfg.ante_of(i) - prev).clamp(0.0, level - prev))
            .sum();
        if k == 0 {
            amount += cfg.ante * n as f64 + cfg.bb_ante;
            if cfg.splash != 0.0 {
                amount += cfg.splash;
            }
        }
        let mask = (0..n)
            .filter(|&i| is_live(i) && inv[i] - cfg.ante_of(i) >= level - 1e-9)
            .fold(0u32, |m, i| m | (1 << i));
        pots.push((amount, mask));
        prev = level;
    }
    Some((inv, pots))
}

/// Tree-size limits, derived from THIS machine: the regret/strategy arenas
/// may take ~40% of currently available RAM (leaving room for the node
/// structures, the equity table, the postflop solver and the OS), and the
/// node cap scales with that (~830 nodes per arena-MB, the measured ratio).
/// PREFLOP_MAX_ARENA_MB / PREFLOP_MAX_NODES override.
pub fn limit_arena_mb() -> f64 {
    if let Some(v) = std::env::var("PREFLOP_MAX_ARENA_MB")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return v;
    }
    match (
        crate::sysmem::avail_mem_mb(),
        crate::sysmem::avail_mem_beside_mb(),
    ) {
        (Some(all), Some(beside)) => arena_share_mb(all, beside),
        _ => ARENA_FLOOR_MB,
    }
}

/// What a computer that cannot be asked may take, and a Mac with much open.
const ARENA_FLOOR_MB: f64 = 2000.0;

/// 40% of the memory, but no more than there is beside what is open: the open
/// game stays until the new one is built, and a spot after the flop stays all
/// the time. (The nodes come on top of the tables, a quarter of their size, so
/// 80% of it.) The two numbers differ on a Mac only, see `sysmem`. A Mac took
/// 2,000 MB whatever was open before it was asked, and still does.
fn arena_share_mb(all_mb: f64, beside_mb: f64) -> f64 {
    (all_mb * 0.40).min((beside_mb * 0.80).max(ARENA_FLOOR_MB))
}

#[cfg(test)]
mod arena_share_tests {
    use super::arena_share_mb;

    #[test]
    fn what_is_open_leaves_less_for_the_next_game() {
        // Windows and Linux: one number, 40% of it
        assert_eq!(arena_share_mb(10_000.0, 10_000.0), 4_000.0);
        // a Mac of 16 GB with a game of 5 GB open: one more of that size
        assert_eq!(arena_share_mb(10_000.0, 5_000.0), 4_000.0);
        // of 64 GB with a spot of 32 GB after the flop open
        assert_eq!(arena_share_mb(40_000.0, 8_000.0), 6_400.0);
        // never less than before Macs were asked, if the Mac has it at all
        assert_eq!(arena_share_mb(10_000.0, 0.0), 2_000.0);
        assert_eq!(arena_share_mb(3_000.0, 0.0), 1_200.0);
    }
}

pub fn limit_nodes() -> u64 {
    if let Some(v) = std::env::var("PREFLOP_MAX_NODES")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return v;
    }
    (limit_arena_mb() * 830.0) as u64
}

#[derive(Debug, Clone, Serialize)]
pub struct TreeEstimate {
    pub nodes: u64,
    pub action_nodes: u64,
    /// f32 entries across both arenas is arena_len * 2; bytes = * 8.
    pub arena_len: u64,
    /// True when the walk stopped early (config absurdly large).
    pub truncated: bool,
    /// What the GPU engine's memory depends on beyond the counts above.
    pub gpu: GpuCounts,
}

/// Counts from the estimate walk that size the GPU engine's tables, so the
/// lab can say before a build whether a game fits the graphics card
/// (`gpu::minimum_need_of`). They assume the default multiway model.
#[derive(Debug, Clone, Default, Serialize)]
pub struct GpuCounts {
    /// The widest even and odd action level below the root: action values
    /// are scratch that alternate levels share.
    pub level_widths: [u64; 2],
    /// Heads-up flop terminals with one pot, and those of them with chips
    /// behind (the ones learned flop values price).
    pub heads_up_terminals: u64,
    pub leaf_terminals: u64,
    /// Three-player flop terminals with one pot and chips behind (the ones
    /// the three-player leaf net prices, when the game names one).
    pub leaf3_terminals: u64,
    /// Terminals with side pots, their pots in total, and how many of the
    /// terminals are multiway.
    pub side_pot_terminals: u64,
    pub side_pots: u64,
    pub side_pot_multiway: u64,
    /// Multiway (3+ seats) flop terminals and the range tables they read:
    /// distinct tables, the sum of each seat's own count, and the largest
    /// single seat's count.
    pub multiway_terminals: u64,
    pub multiway_tables: u64,
    pub multiway_seat_tables: u64,
    pub multiway_max_seat_tables: u64,
}

/// Count the tree a config would build — same enumeration logic as the
/// builder, no allocation. Fast enough to run on every keystroke. The walk
/// stops a little past this machine's node limit (env PREFLOP_MAX_NODES
/// included), so `truncated` always means "over the real limit" — absurd
/// configs still return quickly because counting stops there.
pub fn estimate_tree(cfg: &PreflopConfig) -> Result<TreeEstimate, String> {
    let n = validate(cfg)?;
    let cap = limit_nodes()
        .saturating_add(limit_nodes() / 10)
        .max(3_000_000);
    let mut walk = CountWalk {
        cfg,
        n,
        cap,
        est: TreeEstimate {
            nodes: 0,
            action_nodes: 0,
            arena_len: 0,
            truncated: false,
            gpu: GpuCounts::default(),
        },
        levels: Vec::new(),
        tables: vec![Vec::new(); n],
    };
    // Each seat starts on its own root range table (0..n); an action writes
    // the actor a new one, numbered after the node it leads to.
    let mut sources = [0u32; MAX_SEATS];
    for (q, source) in sources.iter_mut().enumerate().take(n) {
        *source = q as u32;
    }
    walk.visit(root_state(cfg, n), 0, sources);
    let mut est = walk.est;
    for (depth, &count) in walk.levels.iter().enumerate().skip(1) {
        let width = &mut est.gpu.level_widths[depth % 2];
        *width = (*width).max(count);
    }
    let words = walk.tables.iter().map(Vec::len).max().unwrap_or(0);
    for w in 0..words {
        let mut any = 0u64;
        for seat in &walk.tables {
            any |= seat.get(w).copied().unwrap_or(0);
        }
        est.gpu.multiway_tables += any.count_ones() as u64;
    }
    for seat in &walk.tables {
        let count: u64 = seat.iter().map(|w| w.count_ones() as u64).sum();
        est.gpu.multiway_seat_tables += count;
        est.gpu.multiway_max_seat_tables = est.gpu.multiway_max_seat_tables.max(count);
    }
    Ok(est)
}

/// validate() allows 2..9 seats.
const MAX_SEATS: usize = 9;

struct CountWalk<'a> {
    cfg: &'a PreflopConfig,
    n: usize,
    cap: u64,
    est: TreeEstimate,
    /// Action nodes per depth.
    levels: Vec<u64>,
    /// Per seat, the range tables of its opponents at multiway terminals
    /// (one bit per table).
    tables: Vec<Vec<u64>>,
}

impl CountWalk<'_> {
    fn visit(&mut self, st: BuildState, depth: usize, sources: [u32; MAX_SEATS]) {
        if self.est.truncated {
            return;
        }
        self.est.nodes += 1;
        if self.est.nodes > self.cap {
            self.est.truncated = true;
            return;
        }
        let n = self.n;
        let live = ((1u32 << n) - 1) & !st.folded;
        if live.count_ones() == 1 {
            return; // fold-win terminal
        }
        let Some(actor) = next_actor_of(self.cfg, n, &st) else {
            self.pot_share(&st, live, &sources);
            return;
        };
        let acts = legal_actions_of(self.cfg, &st, actor);
        self.est.action_nodes += 1;
        self.est.arena_len += (acts.len() * NUM_CLASSES) as u64;
        if self.levels.len() <= depth {
            self.levels.resize(depth + 1, 0);
        }
        self.levels[depth] += 1;
        for a in &acts {
            let mut child = sources;
            // the child is the next node counted
            child[actor] = (n as u64 + self.est.nodes - 1) as u32;
            self.visit(next_state_of(self.cfg, n, &st, actor, a), depth + 1, child);
        }
    }

    fn pot_share(&mut self, st: &BuildState, live: u32, sources: &[u32; MAX_SEATS]) {
        let (cfg, n) = (self.cfg, self.n);
        let gpu = &mut self.est.gpu;
        // equal stacks always settle to one pot with nothing returned
        let settled = if cfg.unequal_stacks() {
            settle_pots(cfg, &st.invested, live)
        } else {
            None
        };
        let pots = settled.as_ref().map_or(0, |(_, pots)| pots.len());
        let multiway = live.count_ones() >= 3;
        if pots > 0 {
            gpu.side_pot_terminals += 1;
            gpu.side_pots += pots as u64;
            gpu.side_pot_multiway += u64::from(multiway);
        }
        if multiway {
            gpu.multiway_terminals += 1;
            if live.count_ones() == 3 && pots == 0 {
                let invested = settled
                    .as_ref()
                    .map_or(&st.invested, |(invested, _)| invested);
                let left = (0..n)
                    .filter(|&q| live & (1 << q) != 0)
                    .map(|q| cfg.left(q, invested[q]))
                    .fold(f64::MAX, f64::min);
                if left / pot_of(cfg, invested) > 1e-9 {
                    gpu.leaf3_terminals += 1;
                }
            }
            for p in (0..n).filter(|&p| live & (1 << p) != 0) {
                for q in (0..n).filter(|&q| q != p && live & (1 << q) != 0) {
                    let (word, bit) = (sources[q] as usize / 64, sources[q] % 64);
                    let seat = &mut self.tables[p];
                    if seat.len() <= word {
                        seat.resize(word + 1, 0);
                    }
                    seat[word] |= 1 << bit;
                }
            }
        } else if pots == 0 {
            gpu.heads_up_terminals += 1;
            let invested = settled
                .as_ref()
                .map_or(&st.invested, |(invested, _)| invested);
            let pot = pot_of(cfg, invested);
            let left = (0..n)
                .filter(|&q| live & (1 << q) != 0)
                .map(|q| cfg.left(q, invested[q]))
                .fold(f64::MAX, f64::min);
            if left / pot > 1e-9 {
                gpu.leaf_terminals += 1;
            }
        }
    }
}

/// HUD-style stats driving profile generation (percent units, 0..100).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HudStats {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset: Option<dataset::DatasetModel>,
    pub vpip: f64,
    pub pfr: f64,
    pub threebet: f64,
    pub fold_to_3bet: f64,
    /// Percent of the player's 3-betting range folded to a 4-bet.
    /// Missing or null keeps the legacy shared re-raise policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fold_to_4bet: Option<f64>,
    #[serde(default)]
    pub squeeze: f64,
    #[serde(default)]
    pub fourbet: Option<f64>,
    /// Naiveté, 0..1. At 0 ranges are solver-shaped: positional (each seat
    /// distorts its own equilibrium) and ordered by playability (equilibrium
    /// defense prices in domination). At 1 the player "plays his cards":
    /// position-blind AND ordered by raw card appeal (equity vs random) —
    /// a fish calls Q9o long before 43s, the equilibrium does the reverse.
    #[serde(default)]
    pub flatten: f64,
    #[serde(default = "default_raise_size")]
    pub raise_size: String,
    /// Measured continue-vs-raise % (call + re-raise when facing a single
    /// raise). When present it overrides the VPIP-derived blend — the knob
    /// exists because real pools (and sticky limpers in particular) defend
    /// far outside what the blend can express.
    #[serde(default)]
    pub cont_vs_raise: Option<f64>,
    /// Size-banded continue-vs-raise: ascending (max_faced_to_bb,
    /// continue_pct) pairs, e.g. [(3.5, 22.9), (999.0, 17.9)] = continue
    /// 22.9% when the faced raise is TO <= 3.5bb and 17.9% above (the last
    /// band also catches anything past its threshold). When present it
    /// supersedes `cont_vs_raise` for band selection — the single stat (or,
    /// absent that, the bands' mean) still shapes the band-less fallback
    /// policy. Thresholds must be finite and strictly ascending; each
    /// continue% must lie in [threebet, 100]. Real pools tighten vs big
    /// opens; without bands a ruled villain defends a 5x open exactly like
    /// a 2x, overvaluing large hero sizes in max-exploit studies.
    #[serde(default)]
    pub cont_vs_raise_bands: Option<Vec<(f64, f64)>>,
    /// Measured continue % in squeeze spots; same override semantics.
    #[serde(default)]
    pub cont_squeeze: Option<f64>,
    /// Measured continue % facing a raise AFTER LIMPING (as a share of the
    /// limped hands). Limpers are far stickier than cold seats — the 2009
    /// micro pool folds 46% after limping vs 85% cold — so this gets its
    /// own policy over the limp range (`SeatProfile::limp_defense`).
    #[serde(default)]
    pub cont_vs_raise_limped: Option<f64>,
    /// First-in rates (percent of the times it was folded to him):
    /// open-raise and open-limp. Blank = PFR and VPIP − PFR, which
    /// over-limps regs (a 17/12 TAG open-limps ~2%, not 5%: his VPIP−PFR
    /// gap is calls and blind defence, not limps) and under-limps whales.
    #[serde(default)]
    pub open_raise: Option<f64>,
    #[serde(default)]
    pub open_limp: Option<f64>,
    /// Facing limpers with nothing invested: iso-raise and limp-behind
    /// rates (percent). Blank = PFR and VPIP − PFR.
    #[serde(default)]
    pub iso_raise: Option<f64>,
    #[serde(default)]
    pub limp_behind: Option<f64>,
}

fn pct(name: &str, v: f64) -> Result<(), String> {
    if !v.is_finite() || !(0.0..=100.0).contains(&v) {
        return Err(format!("{name} must be a percent in [0, 100], got {v}"));
    }
    Ok(())
}

/// Also used for the editor's extra `stats` field in saved profiles.
pub fn validate_fold_to_4bet(value: Option<f64>) -> Result<(), String> {
    value.map_or(Ok(()), |v| pct("fold_to_4bet", v))
}

/// Input validation for profile generation: every stat finite and in range,
/// errors naming the offending field. Garbage here (NaN percents, a 150%
/// continue) would otherwise flow silently into range fills and clamps.
fn validate_stats(stats: &HudStats) -> Result<(), String> {
    if let Some(d) = &stats.dataset {
        d.validate()?;
    }
    pct("vpip", stats.vpip)?;
    pct("pfr", stats.pfr)?;
    pct("threebet", stats.threebet)?;
    pct("fold_to_3bet", stats.fold_to_3bet)?;
    validate_fold_to_4bet(stats.fold_to_4bet)?;
    pct("squeeze", stats.squeeze)?;
    if let Some(f) = stats.fourbet {
        pct("fourbet", f)?;
    }
    if let Some(c) = stats.cont_vs_raise {
        pct("cont_vs_raise", c)?;
    }
    if let Some(c) = stats.cont_vs_raise_limped {
        pct("cont_vs_raise_limped", c)?;
    }
    for (name, v) in [
        ("open_raise", stats.open_raise),
        ("open_limp", stats.open_limp),
        ("iso_raise", stats.iso_raise),
        ("limp_behind", stats.limp_behind),
    ] {
        if let Some(c) = v {
            pct(name, c)?;
        }
    }
    if let Some(c) = stats.cont_squeeze {
        pct("cont_squeeze", c)?;
    }
    if !stats.flatten.is_finite() || !(0.0..=1.0).contains(&stats.flatten) {
        return Err(format!("flatten must be in [0, 1], got {}", stats.flatten));
    }
    if !matches!(stats.raise_size.as_str(), "min" | "max" | "jam") {
        return Err(format!(
            "raise_size must be \"min\", \"max\" or \"jam\", got {:?}",
            stats.raise_size
        ));
    }
    if let Some(bands) = &stats.cont_vs_raise_bands {
        if bands.is_empty() {
            return Err("cont_vs_raise_bands must not be empty (omit it instead)".into());
        }
        let mut prev = f64::NEG_INFINITY;
        for &(max_to, cont) in bands {
            if !max_to.is_finite() || max_to <= 0.0 {
                return Err(format!(
                    "cont_vs_raise_bands thresholds must be finite bb amounts > 0, got {max_to}"
                ));
            }
            if max_to <= prev {
                return Err(format!(
                    "cont_vs_raise_bands thresholds must be strictly ascending, got {max_to} after {prev}"
                ));
            }
            prev = max_to;
            // below the 3-bet stat the band could not even hold the raises
            if !cont.is_finite() || cont < stats.threebet || cont > 100.0 {
                return Err(format!(
                    "cont_vs_raise_bands continue% must be in [threebet ({}), 100], got {cont}",
                    stats.threebet
                ));
            }
        }
    }
    Ok(())
}

/// Stats the generated profile actually implies (readback for trust).
#[derive(Debug, Clone, Serialize)]
pub struct ImpliedStats {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_note: Option<String>,
    pub vpip: f64,
    pub pfr: f64,
    pub threebet: f64,
    pub cont_vs_raise: f64,
    pub squeeze: f64,
    pub cont_vs_3bet: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cont_vs_4bet: Option<f64>,
}

/// The hands a usual 4-bet is made with, as (class, combos): the big pairs and
/// AK, with some lighter hands. It only serves to rank the hands facing one, and
/// the rank fits the known hole cards of real players (docs/player_types.md).
fn hands_that_4bet() -> Vec<(usize, f64)> {
    use equity::class_index;
    const HANDS: [(u8, u8, bool, f64); 14] = [
        (12, 12, false, 1.0), // AA
        (11, 11, false, 1.0),
        (10, 10, false, 1.0),
        (12, 11, true, 1.0), // AKs
        (12, 11, false, 1.0),
        (9, 9, false, 1.0), // JJ
        (8, 8, false, 0.5),
        (12, 10, true, 0.7), // AQs
        (12, 10, false, 0.3),
        (12, 9, true, 0.3),
        (12, 3, true, 0.7), // A5s
        (12, 2, true, 0.6),
        (11, 10, true, 0.3), // KQs
        (11, 9, true, 0.2),
    ];
    HANDS
        .iter()
        .map(|&(a, b, suited, share)| {
            let h = class_index(a, b, suited);
            (h, class_combos(h) as f64 * share)
        })
        .collect()
}

/// Named archetypes: (name, stats). Starting points, all editable. Fold to a
/// 4-bet (`f4b`) is counted (docs/player_types.md), but for the Nit / OMC: they
/// 3-bet 1% of hands, so there is little to give up.
pub fn archetypes() -> Vec<(&'static str, HudStats)> {
    let mk = |vpip, pfr, threebet, f3b, f4b, squeeze, flatten, size: &str| HudStats {
        dataset: None,
        vpip,
        pfr,
        threebet,
        fold_to_3bet: f3b,
        fold_to_4bet: Some(f4b),
        squeeze,
        fourbet: None,
        flatten,
        raise_size: size.into(),
        cont_vs_raise: None,
        cont_vs_raise_bands: None,
        cont_squeeze: None,
        cont_vs_raise_limped: None,
        open_raise: None,
        open_limp: None,
        iso_raise: None,
        limp_behind: None,
    };
    // measured overrides (cvr = continue vs raise %, csq = continue vs squeeze %)
    let mkm = |vpip, pfr, threebet, f3b, f4b, squeeze, flatten, size: &str, cvr, csq| HudStats {
        cont_vs_raise: Some(cvr),
        cont_squeeze: Some(csq),
        ..mk(vpip, pfr, threebet, f3b, f4b, squeeze, flatten, size)
    };
    vec![
        (
            "Whale (loose-passive)",
            mk(60.0, 8.0, 2.0, 20.0, 9.0, 2.0, 0.75, "min"),
        ),
        (
            "Nit / OMC",
            mk(12.0, 1.5, 1.0, 15.0, 10.0, 0.5, 0.25, "max"),
        ),
        (
            "Calling station",
            mk(45.0, 10.0, 3.0, 15.0, 17.0, 3.0, 0.6, "min"),
        ),
        ("TAG", mk(24.0, 19.0, 7.0, 55.0, 50.0, 6.0, 0.1, "min")),
        ("LAG", mk(30.0, 25.0, 11.0, 45.0, 45.0, 9.0, 0.1, "min")),
        ("Maniac", mk(55.0, 40.0, 20.0, 25.0, 16.0, 15.0, 0.5, "max")),
        // CoinPoker micro-pool archetypes, measured 2026-07-20 from 10.6k
        // anonymized 6-max NLH hands (NL2-NL10): pool VPIP 29.4 / PFR 18.3 /
        // 3-bet 8.5, fold-to-3bet-as-raiser 47, squeeze 7.5, cont-vs-raise
        // 28.3, squeeze-spot continue 35; limpers limp-CALL 71% (hence the
        // sticky cont overrides); modal sizes 2.5x open, 3x 3-bet.
        (
            "CP Pool (anon avg)",
            mkm(29.0, 18.0, 8.5, 47.0, 43.0, 7.5, 0.55, "min", 28.3, 35.0),
        ),
        (
            "CP Reg (raise-first)",
            mkm(23.0, 19.0, 9.0, 47.0, 50.0, 6.0, 0.25, "min", 24.0, 28.0),
        ),
        (
            "CP Sticky Limper",
            mkm(42.0, 6.0, 4.0, 30.0, 17.0, 4.5, 0.8, "min", 75.0, 72.0),
        ),
        (
            "CP Aggro 3-Bettor",
            mkm(32.0, 25.0, 16.0, 42.0, 45.0, 14.0, 0.4, "max", 45.0, 40.0),
        ),
    ]
}

/// One archetype as shipped to the UI: the built-ins above plus any entry of
/// `cache/archetypes.json` (data-derived player types; see
/// docs/preflop_modeling_research.md and tools/derive_archetypes.py).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Archetype {
    pub name: String,
    pub stats: HudStats,
    pub postflop: crate::query::PostflopStats,
    /// Provenance / one-line description for the UI tooltip.
    #[serde(default)]
    pub note: String,
}

/// Every archetype: the hand-written built-ins, then the data-derived ones
/// from `cache/archetypes.json` (searched from the CWD, then relative to the
/// crate, like the realization fit). A file entry with a built-in's name
/// replaces it.
pub fn archetypes_all() -> Vec<Archetype> {
    let mut out: Vec<Archetype> = archetypes()
        .into_iter()
        .map(|(n, s)| Archetype {
            name: n.to_string(),
            postflop: archetype_postflop(n),
            stats: s,
            note: String::new(),
        })
        .collect();
    let file = std::env::var("ARCHETYPES_JSON")
        .map(std::path::PathBuf::from)
        .ok()
        .or_else(|| {
            let shipped = crate::files::shipped("cache/archetypes.json");
            shipped.exists().then_some(shipped)
        });
    if let Some(path) = file {
        if let Ok(text) = std::fs::read_to_string(&path) {
            match serde_json::from_str::<Vec<Archetype>>(&text) {
                Ok(list) => {
                    for a in list {
                        if validate_stats(&a.stats).is_err() {
                            eprintln!("archetypes.json: skipping {:?} (invalid stats)", a.name);
                            continue;
                        }
                        if let Some(slot) = out.iter_mut().find(|x| x.name == a.name) {
                            *slot = a;
                        } else {
                            out.push(a);
                        }
                    }
                }
                Err(e) => eprintln!("archetypes.json: {e}"),
            }
        }
    }
    out
}

/// Default postflop tendencies for each archetype, keyed by name prefix —
/// the postflop half of the same player (see `query::PostflopStats`).
pub fn archetype_postflop(name: &str) -> crate::query::PostflopStats {
    use crate::query::PostflopStats;
    // lead = betting into the last raiser, stab = betting once he has
    // checked; bet = the usual bet in percent of the pot (the nearest size on
    // the menu is used). These are judgment, not measured rates.
    let mk =
        |cbet: [f32; 3], fold_to_bet: [f32; 3], raise_bet: f32, lead: f32, stab: f32, bet: f32| {
            PostflopStats {
                cbet,
                fold_to_bet,
                fold_to_pot: None,
                raise_bet,
                // the one number older code read; kept between the two
                donk: (lead + stab) / 2.0,
                lead: Some(lead),
                stab: Some(stab),
                bet_size: "min".into(),
                bet_pct: Some(bet),
                contextual_betting: None,
            }
        };
    if name.starts_with("Whale") {
        // passive and sticky: rarely barrels, near-never folds or raises
        mk(
            [45.0, 34.0, 25.0],
            [28.0, 32.0, 38.0],
            4.0,
            12.0,
            25.0,
            33.0,
        )
    } else if name.starts_with("Nit") {
        // honest: bets when strong, folds when bet at, raises only the nuts
        mk([50.0, 38.0, 28.0], [55.0, 60.0, 65.0], 4.0, 3.0, 15.0, 66.0)
    } else if name.starts_with("Calling") {
        mk([40.0, 30.0, 22.0], [18.0, 22.0, 30.0], 3.0, 8.0, 20.0, 33.0)
    } else if name.starts_with("LAG") {
        mk(
            [75.0, 62.0, 50.0],
            [35.0, 38.0, 45.0],
            13.0,
            8.0,
            50.0,
            66.0,
        )
    } else if name.starts_with("Maniac") {
        mk(
            [90.0, 80.0, 70.0],
            [18.0, 22.0, 28.0],
            22.0,
            15.0,
            65.0,
            75.0,
        )
    } else {
        // TAG / default: near-solver aggression, honest-ish folds
        mk([65.0, 55.0, 45.0], [42.0, 45.0, 50.0], 9.0, 4.0, 40.0, 50.0)
    }
}

fn trim(x: f64) -> String {
    if (x - x.round()).abs() < 1e-9 {
        format!("{}", x.round() as i64)
    } else {
        format!("{:.1}", x)
    }
}

#[derive(Clone, Copy)]
struct CheckpointNeeds {
    br: bool,
    avg: bool,
}

#[derive(Default)]
struct CheckpointValues {
    // None is an unrequested/pruned positive-zero vector. Materialize only
    // outputs actually used; both upward reductions still include every action.
    br: Option<Vec<f32>>,
    avg: Option<Vec<f32>>,
}

impl PreflopSolver {
    /// Read-only paired evaluation. Learning traversal and its pruning/update
    /// semantics remain separate. None means canceled, never a completed zero.
    fn traverse_checkpoint(
        &self,
        node: usize,
        p: usize,
        reaches: &mut [Vec<f32>],
        br_mode: u8,
        needs: CheckpointNeeds,
        depth: u32,
    ) -> Option<CheckpointValues> {
        // the averages alone skip what only a best reply goes into
        let pass = self.pass(p, if needs.br { br_mode } else { 1 });
        self.visit_checkpoint(pass, node, reaches, needs, depth)
    }

    fn visit_checkpoint(
        &self,
        pass: Pass<'_>,
        node: usize,
        reaches: &mut [Vec<f32>],
        needs: CheckpointNeeds,
        depth: u32,
    ) -> Option<CheckpointValues> {
        if !needs.br && !needs.avg {
            return Some(CheckpointValues::default());
        }
        #[cfg(test)]
        checkpoint_tests::observe_checkpoint_visit(self);
        if depth < PAR_DEPTH && self.stop_requested() {
            return None;
        }
        let (nd, p) = (&self.nodes[node], pass.p);
        if nd.kind != KIND_ACTION || self.settled(nd, p) {
            let mut values = vec![0f32; NUM_CLASSES];
            self.price(pass, node, reaches, &mut values);
            return Some(match (needs.br, needs.avg) {
                (true, true) => CheckpointValues {
                    br: Some(values.clone()),
                    avg: Some(values),
                },
                (true, false) => CheckpointValues {
                    br: Some(values),
                    avg: None,
                },
                (false, true) => CheckpointValues {
                    br: None,
                    avg: Some(values),
                },
                _ => unreachable!(),
            });
        }
        let Ok(found) = self.look_ahead(pass, node, reaches, depth, &mut Vec::new()) else {
            return None;
        };
        let pass = Pass {
            pots: pass.pots.or(found.as_ref()),
            ..pass
        };
        let actor = nd.actor as usize;
        let na = nd.actions.len();
        let child_start = nd.child_start as usize;
        let forced = self.forced_sigma(node);
        let free = forced.is_none() && !self.seat_frozen[actor];
        let sigma = forced.unwrap_or_else(|| self.average_strategy(node));
        assert_eq!(sigma.len(), na * NUM_CLASSES);
        let maximize = actor == p && pass.best(free);
        let child_needs: Vec<CheckpointNeeds> = (0..na)
            .map(|a| {
                let zero = self.prune
                    && na > 1
                    && sigma[a * NUM_CLASSES..(a + 1) * NUM_CLASSES]
                        .iter()
                        .all(|&x| x == 0.0);
                CheckpointNeeds {
                    br: needs.br && (!zero || maximize),
                    avg: needs.avg && !zero,
                }
            })
            .collect();

        let vals: Vec<CheckpointValues> = if depth < PAR_DEPTH && na > 1 {
            let base: &[Vec<f32>] = reaches;
            (0..na)
                .into_par_iter()
                .map(|a| {
                    let want = child_needs[a];
                    if !want.br && !want.avg {
                        return Some(CheckpointValues::default());
                    }
                    let mut r = base.to_vec();
                    for h in 0..NUM_CLASSES {
                        r[actor][h] = base[actor][h] * sigma[a * NUM_CLASSES + h];
                    }
                    self.visit_checkpoint(
                        pass,
                        self.children[child_start + a] as usize,
                        &mut r,
                        want,
                        depth + 1,
                    )
                })
                .collect::<Option<Vec<_>>>()?
        } else {
            let saved = reaches[actor].clone();
            let mut vals = Vec::with_capacity(na);
            for a in 0..na {
                let want = child_needs[a];
                if !want.br && !want.avg {
                    vals.push(CheckpointValues::default());
                    continue;
                }
                for h in 0..NUM_CLASSES {
                    reaches[actor][h] = saved[h] * sigma[a * NUM_CLASSES + h];
                }
                match self.visit_checkpoint(
                    pass,
                    self.children[child_start + a] as usize,
                    reaches,
                    want,
                    depth + 1,
                ) {
                    Some(v) => vals.push(v),
                    None => {
                        reaches[actor].copy_from_slice(&saved);
                        return None;
                    }
                }
            }
            reaches[actor].copy_from_slice(&saved);
            vals
        };
        if depth < PAR_DEPTH && self.stop_requested() {
            return None;
        }
        let combine = |best_response: bool| {
            let mut out = vec![0f32; NUM_CLASSES];
            if actor == p {
                for h in 0..NUM_CLASSES {
                    if best_response && maximize {
                        let mut best = f32::NEG_INFINITY;
                        for child in &vals {
                            let v = child.br.as_ref().map_or(0.0, |v| v[h]);
                            best = best.max(v);
                        }
                        out[h] = best;
                    } else {
                        let mut value = 0f32;
                        for (a, child) in vals.iter().enumerate() {
                            let child = if best_response { &child.br } else { &child.avg };
                            value +=
                                sigma[a * NUM_CLASSES + h] * child.as_ref().map_or(0.0, |v| v[h]);
                        }
                        out[h] = value;
                    }
                }
            } else {
                for child in &vals {
                    let child = if best_response { &child.br } else { &child.avg };
                    for h in 0..NUM_CLASSES {
                        out[h] += child.as_ref().map_or(0.0, |v| v[h]);
                    }
                }
            }
            out
        };
        Some(CheckpointValues {
            br: needs.br.then(|| combine(true)),
            avg: needs.avg.then(|| combine(false)),
        })
    }

    /// Completed best-response gaps and average EVs, or None when canceled.
    /// A canceled recursion is latched even if the stop flag is later cleared.
    fn checkpoint_gaps_and_evs(&self) -> Option<(Vec<f64>, Vec<f64>)> {
        if self.stop_requested() {
            return None;
        }
        if self.rnr_active().is_some() && self.pf_free.is_some() {
            return self.rnr_gaps_and_evs();
        }
        let seat = |p| {
            let mut reaches = self.root_reaches();
            let values = self.traverse_checkpoint(
                0,
                p,
                &mut reaches,
                if self.constrained_br(p) { 3 } else { 2 },
                CheckpointNeeds {
                    br: true,
                    avg: true,
                },
                0,
            )?;
            let br = values.br.expect("requested BR root");
            let avg = values.avg.expect("requested average root");
            let (mut gap, mut ev) = (0f64, 0f64);
            for h in 0..NUM_CLASSES {
                let weight = class_prob(h) as f64;
                // Preserve subtraction in f32 before promotion, as in the
                // original CPU checkpoint; separate f64 dots are not equivalent.
                gap += weight * (br[h] - avg[h]) as f64;
                ev += weight * avg[h] as f64;
            }
            Some((gap, ev))
        };
        // on the threads that take its rounds: any others are asleep
        let seats = || (0..self.n).into_par_iter().map(seat).collect();
        let pairs: Option<Vec<(f64, f64)>> = if self.n > 2 {
            match self.few_threads() {
                Some(few) => few.install(seats),
                None => seats(),
            }
        } else {
            seats()
        };
        let pairs = pairs?;
        if self.stop_requested() {
            return None;
        }
        Some(pairs.into_iter().unzip())
    }

    /// What each action at `path`'s decision is worth to every hand class of
    /// the seat to act, in bb won or lost over the whole hand: `na x 169`,
    /// action-major like `PreflopNodeView::strategy`. The other seats play
    /// their average strategies; after the action the seat itself plays its
    /// best reply to them, so a class the solve never takes an action with
    /// still gets a value for it (its own average play behind that action
    /// was never trained). `None` for a class no opponent hand can sit
    /// beside. The difference between two actions of a class is what the
    /// worse one gives up; behind an action the range hardly takes the other
    /// seats' replies are not solved either, so its value is rough.
    pub fn action_values(&self, path: &[usize]) -> Result<Vec<Option<f32>>, String> {
        let (node, reaches) = self.walk(path)?;
        let nd = &self.nodes[node];
        if nd.kind != KIND_ACTION {
            return Err("no decision at the end of this line".into());
        }
        let p = nd.actor as usize;
        let br_mode = if self.constrained_br(p) { 3 } else { 2 };
        let mass = self.opponent_mass(p, &reaches);
        self.decision_values(node, &reaches, &mass, br_mode)
    }

    /// What giving the hand up at `path`'s decision leaves each class, on the
    /// scale of `values` (its `action_values`): the zero for a player who
    /// reads them from the decision on. That is the fold where there is one. A
    /// seat that can check for free gives up what it has put in. With payouts
    /// or a side game that costs what the seat then ends with: nobody puts
    /// more in, and each of the others takes the pot alike often, as Browse
    /// counts it after the flop.
    pub fn give_up_values(
        &self,
        path: &[usize],
        values: &[Option<f32>],
    ) -> Result<Vec<Option<f32>>, String> {
        let (node, reaches) = self.walk(path)?;
        let nd = &self.nodes[node];
        let p = nd.actor as usize;
        let find = |node: usize, kind: &str| {
            let actions = &self.nodes[node].actions;
            actions.iter().position(|a| a.kind == kind)
        };
        if let Some(fold) = find(node, "fold") {
            return Ok(values[fold * NUM_CLASSES..][..NUM_CLASSES].to_vec());
        }
        let mut end = node;
        while let Some(a) = find(end, "check").or_else(|| find(end, "fold")) {
            end = self.child(end, a);
        }
        let left = self.icm_pot_lost(end, p).unwrap_or(-nd.invested[p] as f32);
        let paid = self.seven_deuce_given_up(end, p, &reaches);
        Ok(paid.iter().map(|paid| Some(left - paid)).collect())
    }

    const MIN_EV_MASS: f64 = 1e-12;

    // The reach mass of the other seats each class's value is scaled by
    // (see terminal_value): one number, or one per class with card removal.
    fn opponent_mass(&self, p: usize, reaches: &[Vec<f32>]) -> [f64; NUM_CLASSES] {
        let mut mass = [1f64; NUM_CLASSES];
        if self.cfg.card_removal {
            removal::reach_chances(p, reaches, &mut mass);
        } else {
            let mut plain = 1f64;
            for q in (0..self.n).filter(|&q| q != p) {
                plain *= reach_mass(&reaches[q]) as f64;
            }
            mass = [plain; NUM_CLASSES];
        }
        mass
    }

    fn decision_values(
        &self,
        node: usize,
        reaches: &[Vec<f32>],
        mass: &[f64; NUM_CLASSES],
        br_mode: u8,
    ) -> Result<Vec<Option<f32>>, String> {
        let nd = &self.nodes[node];
        let p = nd.actor as usize;
        let na = nd.actions.len();
        let mut out = Vec::with_capacity(na * NUM_CLASSES);
        for a in 0..na {
            let mut r = reaches.to_vec();
            let values = self
                .traverse_checkpoint(
                    self.child(node, a),
                    p,
                    &mut r,
                    br_mode,
                    CheckpointNeeds {
                        br: true,
                        avg: false,
                    },
                    0,
                )
                .ok_or(STOPPED)?
                .br
                .expect("requested best-reply values");
            for h in 0..NUM_CLASSES {
                out.push(
                    (mass[h] > Self::MIN_EV_MASS).then(|| (values[h] as f64 / mass[h]) as f32),
                );
            }
        }
        Ok(out)
    }
}

/// Pots worked out ahead (`look_ahead`) against each priced where it is met.
#[cfg(test)]
mod look_ahead_tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    thread_local! {
        /// Pots of three and more that this thread worked out alone.
        pub(super) static ALONE: Cell<usize> = const { Cell::new(0) };
        /// Cache hits served from `icm::LazyRanges::deck_shares -> pots::at_hand`.
        pub(super) static ICM_HITS: Cell<usize> = const { Cell::new(0) };
        /// Optional test trigger that flips a stop flag on the Nth `look_ahead` call.
        static TRIP_STOP: RefCell<Option<(usize, Arc<AtomicBool>)>> = const { RefCell::new(None) };
        /// Optional test trigger that flips a stop flag after children complete at `depth == 0`.
        static TRIP_LATE_STOP: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
    }

    pub(super) fn maybe_trip_stop() {
        TRIP_STOP.with_borrow_mut(|slot| {
            if let Some((rem, flag)) = slot.as_mut() {
                if *rem <= 1 {
                    flag.store(true, Ordering::Relaxed);
                    *slot = None;
                } else {
                    *rem -= 1;
                }
            }
        });
    }

    pub(super) fn maybe_trip_late_stop() {
        TRIP_LATE_STOP.with_borrow_mut(|slot| {
            if let Some(flag) = slot.take() {
                flag.store(true, Ordering::Relaxed);
            }
        });
    }

    fn game(more: serde_json::Value) -> PreflopSolver {
        static TABLE: std::sync::OnceLock<Arc<EquityTable>> = std::sync::OnceLock::new();
        let table = TABLE.get_or_init(|| Arc::new(EquityTable::build(100)));
        let mut cfg = serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 6.0,
            "limp": true, "open_raises": [2.0], "raise_mults": [3.0], "max_raises": 1,
            "add_allin": false, "rake_pct": 5.0, "rake_cap": 0.3, "realization": "balanced",
            "card_removal": true,
        });
        let more = more.as_object().unwrap().clone();
        cfg.as_object_mut().unwrap().extend(more);
        PreflopSolver::new(serde_json::from_value(cfg).unwrap(), table.clone()).unwrap()
    }

    /// Two learning passes a seat, then its values against the averages,
    /// unconstrained best response, and constrained best response (`mode 3`),
    /// all on this thread; and the pots worked out alone.
    fn play(s: &mut PreflopSolver, ahead: usize) -> (Vec<u32>, usize) {
        let (mut bits, before) = (Vec::new(), ALONE.get());
        for mode in [0, 0, 1, 2, 3] {
            for p in (0..s.n).filter(|&p| mode > 0 || !s.seat_static(p)) {
                let (mut reaches, mut out) = (s.root_reaches(), [0f32; NUM_CLASSES]);
                let pass = Pass {
                    ahead,
                    ..s.pass(p, mode)
                };
                assert!(s.visit(pass, 0, &mut reaches, PAR_DEPTH, &mut Vec::new(), &mut out));
                bits.extend(out.map(f32::to_bits));
            }
            s.iteration += 1;
        }
        let (regrets, sums) = s.arena_snapshot();
        bits.extend(regrets.iter().chain(&sums).map(|x| x.to_bits()));
        (bits, ALONE.get() - before)
    }

    /// The same numbers from two solvers alike, and how many pots each worked
    /// out alone: without looking ahead and with it.
    fn compare(name: &str, make: impl Fn() -> PreflopSolver) -> [usize; 2] {
        let ((alone, many), (ahead, few)) = (play(&mut make(), 0), play(&mut make(), 4096));
        assert!(alone == ahead, "{name}: looking ahead changes the numbers");
        [many, few]
    }

    #[test]
    fn pots_worked_out_ahead_change_no_bit_and_none_is_worked_out_twice() {
        let chips = serde_json::json!({"stacks": [6.0, 3.0, 4.5], "add_allin": true});
        let nodes = game(chips.clone()).nodes;
        assert!(nodes.iter().any(|nd| nd.side_pots.len() > 1));
        let stacks = compare("side pots", || game(chips.clone()));
        let locked = compare("a lock, a frozen seat, pruning", || {
            let mut s = game(serde_json::json!({"card_removal": false}));
            s.iterate();
            s.set_table(vec![false, true, false], vec![None; 3])
                .unwrap();
            let na = s.nodes[0].actions.len();
            // the first seat never takes its last action: nothing below is visited
            let first = |i: usize| (i < NUM_CLASSES) as u32 as f32;
            let limp = (0..na * NUM_CLASSES).map(|i| first(i.wrapping_sub(NUM_CLASSES)));
            s.lock_point_strategy(&[], limp.collect()).unwrap();
            (s.prune, s.iteration) = (true, PRUNE_WARMUP + 1);
            s
        });
        for (name, [alone, ahead]) in [("side pots", stacks), ("locked", locked)] {
            assert!(
                alone > 0 && ahead == 0,
                "{name}: {alone} pots, {ahead} of them alone"
            );
        }
        // with prize money the others' pots still count once a seat has folded, and
        // those are worked out where they are met
        let prizes = serde_json::json!({
            "rake_pct": 0.0, "icm": {"payouts": [50.0, 30.0, 20.0], "field": [4.0, 9.0]},
        });
        let [alone, ahead] = compare("prize money", || game(prizes.clone()));
        assert!(
            alone > ahead,
            "prize money: {alone} pots, {ahead} of them alone"
        );
        // Four-seat ICM exercises `icm::LazyRanges::deck_shares -> pots::at_hand`.
        let prizes4 = serde_json::json!({
            "positions": ["CO", "BTN", "SB", "BB"],
            "posts": [0.0, 0.0, 0.5, 1.0],
            "limp": false,
            "rake_pct": 0.0,
            "icm": {"payouts": [50.0, 30.0, 20.0], "field": [4.0, 9.0]},
        });
        let hits_before = ICM_HITS.get();
        let [alone4, ahead4] = compare("four-seat prize money", || game(prizes4.clone()));
        assert!(
            alone4 > ahead4,
            "four-seat prize money: {alone4} pots, {ahead4} of them alone"
        );
        assert!(
            ICM_HITS.get() > hits_before,
            "four-seat ICM must hit pots::at_hand inside LazyRanges::deck_shares"
        );
        let seven_deuce = serde_json::json!({"side_game": {"kind": "seven_deuce", "amount": 1.0}});
        compare("a side game", || game(seven_deuce.clone()));
    }

    #[test]
    fn deep_look_ahead_cancellation_leaves_ancestor_arena_unchanged() {
        let mut s = game(serde_json::json!({"limp": true, "add_allin": true}));
        let p = s.nodes[0].actor as usize;
        let root_len = s.subtree_len(0);
        let na = s.nodes[0].actions.len();
        assert!(na >= 2);
        let max_child = (0..na).map(|a| s.subtree_len(s.child(0, a))).max().unwrap();
        assert!(max_child < root_len, "root must exceed its largest child");
        // Choose `ahead` so the root (`depth = PAR_DEPTH`, where `depth < PAR_DEPTH` is false)
        // skips look-ahead, while every child enters look-ahead at `depth = PAR_DEPTH + 1`.
        let ahead = max_child;
        let flag = Arc::new(AtomicBool::new(false));
        s.set_stop_flag(Some(Arc::clone(&flag)));
        let (regrets_before, sums_before) = s.arena_snapshot();
        let root_off = s.nodes[0].data_off;
        let root_span = na * NUM_CLASSES;
        let reaches_before = s.root_reaches();
        let mut reaches = reaches_before.clone();
        let mut out = [1.0f32; NUM_CLASSES];
        // Let the first child finish look-ahead and update normally, then abort the second
        // child inside `look_ahead` before `pots.work_out`.
        TRIP_STOP.set(Some((2, Arc::clone(&flag))));
        let pass = Pass {
            ahead,
            ..s.pass(p, 0)
        };
        let completed = s.visit(pass, 0, &mut reaches, PAR_DEPTH, &mut Vec::new(), &mut out);
        TRIP_STOP.set(None);
        assert!(!completed, "aborted deep look-ahead must propagate false");
        assert!(flag.load(Ordering::Relaxed), "stop trigger must have fired");
        assert_eq!(out, [0.0f32; NUM_CLASSES]);
        assert_eq!(reaches, reaches_before, "reaches must be restored on abort");
        let (regrets_after, sums_after) = s.arena_snapshot();
        assert_eq!(
            regrets_after[root_off..root_off + root_span]
                .iter()
                .map(|x| x.to_bits())
                .collect::<Vec<_>>(),
            regrets_before[root_off..root_off + root_span]
                .iter()
                .map(|x| x.to_bits())
                .collect::<Vec<_>>(),
            "ancestor at depth >= PAR_DEPTH must not write regrets when a child aborts"
        );
        assert_eq!(
            sums_after[root_off..root_off + root_span]
                .iter()
                .map(|x| x.to_bits())
                .collect::<Vec<_>>(),
            sums_before[root_off..root_off + root_span]
                .iter()
                .map(|x| x.to_bits())
                .collect::<Vec<_>>(),
            "ancestor at depth >= PAR_DEPTH must not write strategy sums when a child aborts"
        );
    }

    #[test]
    fn late_stop_after_children_returns_false_zeros_out_and_skips_write() {
        let mut s = game(serde_json::json!({"limp": true, "add_allin": false}));
        let p = s.nodes[0].actor as usize;
        let na = s.nodes[0].actions.len();
        let root_off = s.nodes[0].data_off;
        let root_span = na * NUM_CLASSES;
        let flag = Arc::new(AtomicBool::new(false));
        s.set_stop_flag(Some(Arc::clone(&flag)));
        let (regrets_before, sums_before) = s.arena_snapshot();
        let reaches_before = s.root_reaches();
        let mut reaches = reaches_before.clone();
        let mut out = [1.0f32; NUM_CLASSES];
        TRIP_LATE_STOP.set(Some(Arc::clone(&flag)));
        let completed = s.visit(s.pass(p, 0), 0, &mut reaches, 0, &mut Vec::new(), &mut out);
        TRIP_LATE_STOP.set(None);
        assert!(
            !completed,
            "late stop before write guard must return false, not true"
        );
        assert!(flag.load(Ordering::Relaxed));
        assert_eq!(out, [0.0f32; NUM_CLASSES]);
        assert_eq!(reaches, reaches_before);
        let (regrets_after, sums_after) = s.arena_snapshot();
        assert_eq!(
            regrets_after[root_off..root_off + root_span]
                .iter()
                .map(|x| x.to_bits())
                .collect::<Vec<_>>(),
            regrets_before[root_off..root_off + root_span]
                .iter()
                .map(|x| x.to_bits())
                .collect::<Vec<_>>(),
        );
        assert_eq!(
            sums_after[root_off..root_off + root_span]
                .iter()
                .map(|x| x.to_bits())
                .collect::<Vec<_>>(),
            sums_before[root_off..root_off + root_span]
                .iter()
                .map(|x| x.to_bits())
                .collect::<Vec<_>>(),
        );
    }
}

#[cfg(test)]
mod bb_ante_tests;
#[cfg(test)]
mod checkpoint_tests;
#[cfg(test)]
mod cold_call_tests;
#[cfg(test)]
mod equity_invariant_tests;
#[cfg(test)]
mod limp_tests;
#[cfg(test)]
mod no_blinds_tests;
#[cfg(test)]
mod rake_tests;
#[cfg(test)]
mod removal_tests;
#[cfg(test)]
mod side_game_tests;
#[cfg(test)]
mod splash_tests;
#[cfg(test)]
mod stacks_tests;
