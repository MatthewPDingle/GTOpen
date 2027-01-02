//! Tournament (ICM) payoffs for the Preflop Lab.
//!
//! With `PreflopConfig.icm` set, every terminal pays each seat the change in
//! its Malmuth–Harville prize equity instead of its chip delta. Values are
//! reported in big-blind equivalents: prize equity times total chips over
//! total prizes, so a winner-take-all payout reproduces chip EV exactly.
//!
//! The stacks after a hand depend only on who wins each pot, never on the
//! hole cards, so each terminal's possible outcomes and every seat's prize
//! change in each are computed once when the game is built. During the solve
//! a seat's value for hand class h is
//!
//! ```text
//! sum over t of P(h wins exactly the pots t..j) * V_t
//! ```
//!
//! where the seat is eligible for pots 1..j (main pot first) and `V_t` is
//! its average prize change over the ways the other pots can fall, given
//! that result. The seat's own result is exact under the game's showdown
//! model: it wins pots t..j exactly when it holds the best hand among the
//! seats eligible for pot t but not for pot t-1, and those chances are the
//! side-pot shares the chip-EV game already uses. Who else wins the pots
//! the seat loses is weighted by the other seats' range-against-range
//! chances, which do not depend on the seat's own hand: an approximation
//! that only matters with three or more live seats. With side pots those
//! chances do count that the seat did not win a later pot either
//! (`icm_lost_later`). Because prize equity is concave in chips (nobody
//! busts in a split pot), half a win and half a loss undervalues a tie;
//! all-ins between two players therefore get a correction, `P(split) *
//! (V_split - (V_win + V_lose) / 2)`, with the exact chance of a split
//! (`TieTable`), whenever the extra value is non-zero (skipped for
//! winner-take-all payouts without bounties). With three or more players
//! all in, and in pots with chips behind, ties still count as fractional
//! wins.
//!
//! Terminals that see a flop with chips behind are priced as a pot lottery:
//! the continuation model's share of the pot becomes the chance of winning
//! the whole pot, and otherwise the seat loses what it put in. This captures
//! the risk premium on the preflop pot but not on the chips still behind.
//!
//! With `IcmConfig.hands_ahead` every outcome also counts what the next hands
//! change, above all who posts the next blinds (icm/ahead.rs).
//!
//! With `IcmConfig.bounties` every outcome also counts the bounties taken in
//! it and a share, by chips, of the ones left (icm/bounty.rs), and the same
//! two-player all-in split-pot correction accounts for the bounties nobody
//! wins in a tie.
//!
//! A cash game with a side game (`PreflopConfig.side_game`) is priced here
//! too (`IcmTables::build_side`): an outcome is then worth each seat's chips,
//! net of rake, plus what the side game pays it when a given seat wins the
//! pot (with side pots, the main pot). The same weights apply, so the chip
//! value of every hand is that of the game without the side game, and the
//! continuation model's share of a flop pot is also the chance of winning
//! it. A split pot pays nobody, which all-ins between two players take apart
//! as they do for bounties.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::{
    equity::{class_prob, TieTable, NUM_CLASSES},
    multiway::CoupledDeck,
    pots, reach_mass, removal, PNode, PreflopConfig, PreflopSolver, KIND_FOLD_WIN, KIND_POT_SHARE,
};
pub use crate::icm::bounty::Bounties;
use crate::{
    icm::{
        ahead::{self, Coming},
        can_price, icm_after_hand, many_orders, prizes_of_all,
        race::{Abreast, Race, ABREAST},
        Group,
    },
    side_game::Gains,
};

/// Tournament payout settings for an ICM game.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IcmConfig {
    /// Prize for each finishing place among the players still in, first
    /// place first, in any currency (only ratios matter). Places past the
    /// number of players are ignored; missing places pay nothing.
    pub payouts: Vec<f64>,
    /// Stacks in bb of players at other tables, who take no part in the
    /// hand but share the remaining places.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field: Vec<f64>,
    /// More players at other tables, as counts of equal stacks (e.g. 144
    /// players of 25bb). Equal stacks price exactly and cheaply.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_groups: Vec<FieldGroup>,
    /// How often a pot that sees the flop with chips behind is played for
    /// them: it ends all-in with chance k / (k + SPR), SPR being the second
    /// largest stack behind over the pot. 0 keeps the plain pot lottery.
    /// The default 0.4 best matched the canonical Range Lab final table and
    /// bubble charts' ICM shifts (BB folds vs a button open) in a sweep.
    #[serde(default = "default_stack_off")]
    pub stack_off: f64,
    /// The same rate for a flop that three or more players see with chips
    /// behind. All of them going all-in is rarer than two of them doing it.
    /// Without it (every game from before it) they count at `stack_off`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack_off_3p: Option<f64>,
    /// How many of the next hands are played before the prizes are shared out
    /// (icm/ahead.rs), so that a short stack counts the blinds it is about to
    /// post. 0 (every game from before it) prices the stacks as they are.
    #[serde(default, skip_serializing_if = "is_none")]
    pub hands_ahead: usize,
    /// Bounties of a knockout tournament, in the payouts' unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounties: Option<Bounties>,
}

fn is_none(hands: &usize) -> bool {
    *hands == 0
}

pub(crate) fn default_stack_off() -> f64 {
    0.4
}

/// `count` players with `stack` bb each, at other tables.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldGroup {
    pub stack: f64,
    pub count: usize,
}

impl IcmConfig {
    /// Every off-table player as groups of equal stacks, in first-seen order.
    pub fn groups(&self) -> Vec<Group> {
        let mut out: Vec<Group> = Vec::new();
        let all = self
            .field
            .iter()
            .map(|&s| (s, 1))
            .chain(self.field_groups.iter().map(|g| (g.stack, g.count)));
        for (stack, count) in all {
            match out.iter_mut().find(|g| g.stack == stack) {
                Some(g) => g.count = g.count.saturating_add(count),
                None => out.push(Group { stack, count }),
            }
        }
        out.retain(|g| g.count > 0);
        out
    }

    /// Players still in the tournament: the table plus every field player.
    pub fn players(&self, table: usize) -> usize {
        self.groups()
            .iter()
            .fold(table, |acc, g| acc.saturating_add(g.count))
    }

    pub(super) fn validate(&self, cfg: &PreflopConfig, n: usize) -> Result<(), String> {
        if self.payouts.is_empty() {
            return Err("ICM needs at least one payout".into());
        }
        if self.payouts.iter().any(|p| !p.is_finite() || *p < 0.0) {
            return Err("ICM payouts must be finite and not negative".into());
        }
        if self
            .field
            .iter()
            .chain(self.field_groups.iter().map(|g| &g.stack))
            .any(|s| !s.is_finite() || *s <= 0.0)
        {
            return Err("ICM field stacks must be positive bb amounts".into());
        }
        let mut players = n
            .checked_add(self.field.len())
            .ok_or_else(|| "this ICM field has too many players".to_string())?;
        for g in &self.field_groups {
            players = players
                .checked_add(g.count)
                .ok_or_else(|| "this ICM field has too many players".to_string())?;
        }
        let groups = self.groups();
        let chips: f64 = (0..n)
            .map(|i| cfg.stack_of(i) + cfg.ante_of(i))
            .sum::<f64>()
            + groups.iter().map(|g| g.stack * g.count as f64).sum::<f64>();
        if !chips.is_finite() || chips <= 0.0 {
            return Err("ICM total chips must be positive and finite".into());
        }
        let prizes: f64 = self.payouts.iter().take(players).sum();
        if !prizes.is_finite() || prizes <= 0.0 {
            return Err(
                "ICM payouts must pay a finite positive amount to the players still in".into(),
            );
        }
        if !can_price(n, &groups, self.payouts.len()) {
            return Err(format!(
                "this ICM field is too large to price exactly: give the players at other tables fewer distinct stacks ({} distinct now)",
                groups.len()
            ));
        }
        for (name, rate) in [
            ("stack_off", Some(self.stack_off)),
            ("stack_off_3p", self.stack_off_3p),
        ] {
            if rate.is_some_and(|k| !k.is_finite() || k < 0.0) {
                return Err(format!("ICM {name} must be 0 or more"));
            }
        }
        if cfg.rake_pct != 0.0 {
            return Err("ICM games have no rake: set rake_pct to 0".into());
        }
        if self.hands_ahead > 0 {
            self.validate_ahead(cfg, n)?;
        }
        let pool = match &self.bounties {
            Some(b) => {
                b.validate(n)?;
                b.pool()
            }
            None => 0.0,
        };
        if !(prizes + pool).is_finite() {
            return Err("ICM payouts and bounties must have a finite total".into());
        }
        Ok(())
    }

    /// Whether a split pot can be worth something else than half a win and half
    /// a loss to one of `table` players.
    pub(crate) fn may_split(&self, table: usize) -> bool {
        self.bounties.is_some()
            || self.hands_ahead > 0
            || !payouts_affine(&self.payouts, self.players(table))
    }

    fn validate_ahead(&self, cfg: &PreflopConfig, n: usize) -> Result<(), String> {
        if self.hands_ahead > MOST_AHEAD {
            return Err(format!("ICM hands_ahead can be {MOST_AHEAD} at most"));
        }
        if n < 3 || self.bounties.is_some() {
            return Err("ICM hands_ahead needs three players or more and no bounties".into());
        }
        let blinds = cfg.posts[n - 2..].iter().all(|&x| x > 0.0);
        if !blinds || cfg.utg_straddle || cfg.straddle.is_some() {
            return Err("ICM hands_ahead needs a small and a big blind and no straddle".into());
        }
        Ok(())
    }

    /// What the next hands change for every seat after each of `stacks`, in big
    /// blinds; nothing in a game that does not look ahead.
    fn later(
        &self,
        s: &PreflopSolver,
        start: &[f64],
        stacks: &[Vec<f64>],
        scale: f64,
        bal: &[f32],
    ) -> Vec<f64> {
        if self.hands_ahead == 0 {
            return Vec::new();
        }
        let groups = self.groups();
        let dealt: Vec<f32> = (0..NUM_CLASSES).map(class_prob).collect();
        let field = self.players(s.n) - s.n;
        let race = (field >= MANY_ELSEWHERE || many_orders(s.n, &groups, &self.payouts))
            .then(|| Race::new(s.n, start.iter().sum(), &groups, &self.payouts));
        let coming = Coming {
            hands: self.hands_ahead,
            small: s.cfg.posts[s.n - 2],
            big: s.cfg.posts[s.n - 1],
            ante: s.cfg.ante,
            big_ante: s.cfg.bb_ante,
            equity: bal,
            dealt: &dealt,
            scale,
            price: &|before, after| {
                equities_after(before, after, &groups, &self.payouts, race.as_ref())
            },
        };
        ahead::corrections(start, stacks, &coming)
    }
}

/// The most hands a game can look ahead.
const MOST_AHEAD: usize = 9;

/// One terminal's money: its pots and every way they can fall.
struct Term {
    /// (amount, eligible live-seat mask) per pot, main pot first.
    pots: Vec<(f64, u32)>,
    /// Winner seat per pot, and each seat's prize change in bb equivalents.
    outcomes: Vec<(Vec<u8>, Vec<f32>)>,
    /// Flop pots with chips behind: the all-in the hand can turn into.
    stack_off: Option<StackOff>,
    /// All-ins between two players with a non-zero split-pot correction
    /// (non-linear ICM payouts, bounties, or a side game): what a split pot
    /// is worth to each seat beyond half a win and half a loss.
    split: Option<Vec<f32>>,
    /// Bit `p` is set iff at least one `icm_v` evaluation for seat `p` has
    /// two or more structurally compatible outcomes with distinct `value[p]`.
    needs_odds: u16,
}

/// The all-in a flop pot turns into with chance `weight`: every live seat
/// puts in up to the second largest stack behind. A seat that wins its
/// share of the flop pot wins every pot it is eligible for here with the
/// chance that keeps its chip EV unchanged, (b * pot + commit) / wins, so
/// the stack-off moves prize equity, never chips.
struct StackOff {
    weight: f64,
    pot: f64,
    pots: Vec<(f64, u32)>,
    outcomes: Vec<(Vec<u8>, Vec<f32>)>,
    /// Chips each seat adds, and the total of the pots it is eligible for.
    commit: Vec<f64>,
    wins: Vec<f64>,
}

/// Precomputed prize changes for every terminal of an ICM game.
pub(crate) struct IcmTables {
    /// No two tables made by this program have the same.
    id: u64,
    /// Node index -> term index (u32::MAX for action nodes).
    index: Vec<u32>,
    terms: Vec<Term>,
    /// By term and seat, how far apart its best and its worst ending are.
    stakes: Vec<f32>,
    /// Whether some all-in takes split pots apart (`Term::split`).
    splits: bool,
    /// Big blinds per unit of prize: total chips over total prizes, bounties
    /// included.
    pub scale: f64,
    /// Each seat's prize equity before the hand (bounties included), in
    /// payout units.
    pub start_equity: Vec<f64>,
    /// Off-table groups and each one's per-player equity before the hand.
    pub groups: Vec<Group>,
    pub group_equity: Vec<f64>,
    /// Symmetrized heads-up equity, `bal[j * 169 + h]` = class h vs class j.
    pub(crate) bal: Vec<f32>,
    /// Relative number of legal deals for each pair of classes, with blockers on.
    deals: Option<&'static [f32]>,
}

/// One way a hand can end: the stacks after it (by index into the priced
/// ones), and each seat's bounty money when the game has bounties.
struct Ending {
    stacks: usize,
    bounty: Vec<f64>,
}

/// The ways hands can end, each distinct set of stacks kept once.
struct Endings<'a> {
    start: &'a [f64],
    /// All the chips in the tournament.
    chips: f64,
    bounties: Option<&'a Bounties>,
    keys: HashMap<Vec<u64>, usize>,
    stacks: Vec<Vec<f64>>,
}

impl Endings<'_> {
    /// How a hand ends when `pots` fall to the seats in `won` (a mask per
    /// pot, several bits in a split) after each seat has paid `paid`.
    fn end(&mut self, pots: &[(f64, u32)], paid: &[f64], won: &[u32]) -> Ending {
        let mut fin: Vec<f64> = self.start.iter().zip(paid).map(|(s, p)| s - p).collect();
        for (&(amount, _), who) in pots.iter().zip(won) {
            for (q, x) in fin.iter_mut().enumerate() {
                if who & (1 << q) != 0 {
                    *x += amount / who.count_ones() as f64;
                }
            }
        }
        for x in fin.iter_mut() {
            if *x < 1e-9 {
                *x = 0.0;
            }
        }
        let bounty = self.bounties.map_or_else(Vec::new, |b| {
            // a busted seat's last chips are in the last pot it could win
            b.after_hand(&fin, self.chips, |q| {
                let last = pots.iter().rposition(|(_, mask)| mask & (1 << q) != 0);
                last.map_or(0, |k| won[k])
            })
        });
        let key: Vec<u64> = fin.iter().map(|x| x.to_bits()).collect();
        let stacks = *self.keys.entry(key).or_insert_with(|| {
            self.stacks.push(fin);
            self.stacks.len() - 1
        });
        Ending { stacks, bounty }
    }

    /// Every way `pots` can fall to one winner each.
    fn outcomes(&mut self, pots: &[(f64, u32)], paid: &[f64]) -> (Vec<Vec<u8>>, Vec<Ending>) {
        let mut winners = Vec::new();
        enumerate(pots, 0, &mut Vec::new(), &mut winners);
        let ends = winners
            .iter()
            .map(|w| {
                let won: Vec<u32> = w.iter().map(|&q| 1 << q).collect();
                self.end(pots, paid, &won)
            })
            .collect();
        (winners, ends)
    }
}

fn pots_of(nd: &PNode) -> Vec<(f64, u32)> {
    match nd.kind {
        KIND_FOLD_WIN => vec![(nd.pot, 1u32 << nd.winner)],
        _ if nd.side_pots.is_empty() => vec![(nd.pot, nd.live)],
        _ => nd.side_pots.clone(),
    }
}

fn new_id() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

/// Symmetrized heads-up equity by opponent class: `[j * 169 + h]` is class h
/// against class j.
fn pair_equities(s: &PreflopSolver) -> Vec<f32> {
    let mut bal = vec![0f32; NUM_CLASSES * NUM_CLASSES];
    for j in 0..NUM_CLASSES {
        for h in 0..NUM_CLASSES {
            bal[j * NUM_CLASSES + h] = s.balanced_raw_equity(h, j);
        }
    }
    bal
}

/// Every consistent assignment of a winner to each pot: the winner of a pot
/// also wins every later (smaller) pot it is eligible for.
fn enumerate(pots: &[(f64, u32)], k: usize, cur: &mut Vec<u8>, out: &mut Vec<Vec<u8>>) {
    if k == pots.len() {
        out.push(cur.clone());
        return;
    }
    let mask = pots[k].1;
    if let Some(&prev) = cur.last() {
        if mask & (1 << prev) != 0 {
            cur.push(prev);
            enumerate(pots, k + 1, cur, out);
            cur.pop();
            return;
        }
    }
    for w in 0..32u8 {
        if mask & (1 << w) != 0 {
            cur.push(w);
            enumerate(pots, k + 1, cur, out);
            cur.pop();
        }
    }
}

/// With this many players at other tables the hands ahead are priced by
/// [`Race`], which is then much quicker.
const MANY_ELSEWHERE: usize = 12;

/// Every seat's prize equity after each of `endings` (stacks), one ending after
/// another: what `icm_after_hand` gives for each, to the last bit. Hands that
/// leave as many players in take the same steps, tens of thousands of them with
/// a field at other tables, so they go through them side by side. With a `race`
/// it gives the same but for rounding.
fn equities_after(
    start: &[f64],
    endings: &[Vec<f64>],
    groups: &[Group],
    payouts: &[f64],
    race: Option<&Race>,
) -> Vec<f64> {
    let n = start.len();
    let field: usize = groups.iter().map(|g| g.count).sum();
    let still_in = |e: usize| (0..n).filter(move |&i| endings[e][i] > 1e-9);
    let mut by_players = vec![Vec::new(); n + 1];
    for e in 0..endings.len() {
        by_players[still_in(e).count()].push(e);
    }
    let batches: Vec<(usize, &[usize])> = by_players
        .iter()
        .enumerate()
        .flat_map(|(left, some)| some.chunks(ABREAST).map(move |some| (left, some)))
        .collect();
    let priced: Vec<Vec<f64>> = batches
        .par_iter()
        .map(|&(left, some)| {
            // a batch that is not full takes its last ending again
            let mut stacks = vec![[0.0; ABREAST]; left];
            for l in 0..ABREAST {
                let e = some[l.min(some.len() - 1)];
                for (row, i) in stacks.iter_mut().zip(still_in(e)) {
                    row[l] = endings[e][i];
                }
            }
            let prizes = match race {
                Some(race) => race.prizes(&stacks),
                None => prizes(&stacks, groups, payouts),
            };
            // Who is out has a place behind all the others: the reference
            // settles that, with nothing paid to anyone before.
            let mut behind = vec![0.0; left];
            behind.extend(payouts.iter().skip(left + field));
            let mut out = Vec::with_capacity(some.len() * n);
            for (l, &e) in some.iter().enumerate() {
                let mut equity = match left < n {
                    true => icm_after_hand(start, &endings[e], &[], &behind).0,
                    false => vec![0.0; n],
                };
                for (prize, i) in prizes.iter().zip(still_in(e)) {
                    equity[i] = prize[l];
                }
                out.append(&mut equity);
            }
            out
        })
        .collect();
    let mut all = vec![0.0; endings.len() * n];
    for ((_, some), priced) in batches.iter().zip(&priced) {
        for (&e, equity) in some.iter().zip(priced.chunks(n)) {
            all[e * n..][..n].copy_from_slice(equity);
        }
    }
    all
}

/// The table's part of `malmuth_harville_groups` for `ABREAST` endings at once:
/// `stacks[i][l]` is what the i-th player has in ending l. All of them add the
/// same numbers in the same order as one ending alone.
fn prizes(stacks: &[Abreast], groups: &[Group], payouts: &[f64]) -> Vec<Abreast> {
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
        // SAFETY: the processor has both
        return unsafe { prizes_avx2(stacks, groups, payouts) };
    }
    prizes_portable::<{ cfg!(target_arch = "aarch64") }>(stacks, groups, payouts)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn prizes_avx2(stacks: &[Abreast], groups: &[Group], payouts: &[f64]) -> Vec<Abreast> {
    prizes_portable::<true>(stacks, groups, payouts)
}

/// `FUSED`: the processor has a fused multiply-add, and with it a quicker way to
/// the same quotients ([`quotient`]).
#[inline(always)]
fn prizes_portable<const FUSED: bool>(
    stacks: &[Abreast],
    groups: &[Group],
    payouts: &[f64],
) -> Vec<Abreast> {
    let n = stacks.len();
    let mut table = vec![[0.0; ABREAST]; n];
    let players = n + groups.iter().map(|g| g.count).sum::<usize>();
    let trim = |pay: &mut Vec<f64>| {
        while pay.last() == Some(&0.0) {
            pay.pop();
        }
    };
    let mut pay: Vec<f64> = payouts.iter().copied().take(players).collect();
    trim(&mut pay);
    if pay.is_empty() {
        return table;
    }
    // when every place pays, everyone is sure of the last prize
    let mut floor = 0.0;
    if pay.len() == players && pay[players - 1] > 0.0 {
        floor = pay[players - 1];
        pay.iter_mut().for_each(|p| *p -= floor);
        trim(&mut pay);
    }
    let places = pay.len();
    if places == 0 {
        return table.iter().map(|x| x.map(|x| x + floor)).collect();
    }
    let ordinary = |x: f64| (1e-20..1e20).contains(&x);
    let fused = FUSED
        && stacks.iter().flatten().all(|&x| ordinary(x))
        && groups.iter().all(|g| ordinary(g.stack));

    let full = 1usize << n;
    let mut sum = vec![[0.0; ABREAST]; full];
    for mask in 1..full {
        let (others, low) = (
            sum[mask & (mask - 1)],
            stacks[mask.trailing_zeros() as usize],
        );
        sum[mask] = std::array::from_fn(|l| others[l] + low[l]);
    }
    // A block has a state for every set of the table's players that are placed.
    // The blocks count how many of each group are, the first group fastest;
    // one more of group g is `step[g]` blocks on.
    let radix: Vec<usize> = groups.iter().map(|g| g.count.min(places - 1) + 1).collect();
    let mut step = Vec::with_capacity(groups.len());
    let mut blocks = 1;
    for r in &radix {
        step.push(blocks);
        blocks *= r;
    }
    // The chance that just these players fill the top places. A block is done
    // with once it has been gone through, so the next ones take its room.
    let ring = step.last().map_or(1, |last| last + 1);
    let mut chance = vec![[0.0; ABREAST]; ring * full];
    chance[0] = [1.0; ABREAST];
    let mut placed_of = vec![0usize; groups.len()];
    for block in 0..blocks {
        let group_placed: usize = placed_of.iter().sum();
        let mut group_rest = 0.0;
        for (g, &c) in groups.iter().zip(&placed_of) {
            group_rest += (g.count - c) as f64 * g.stack;
        }
        let here = block % ring * full;
        for mask in 0..if group_placed < places { full } else { 0 } {
            let pm = std::mem::take(&mut chance[here + mask]);
            let placed = group_placed + mask.count_ones() as usize;
            if placed >= places || pm == [0.0; ABREAST] {
                continue;
            }
            // (somebody is not placed yet, so there are chips left)
            let rest: Abreast = std::array::from_fn(|l| sum[full - 1 - mask][l] + group_rest);
            let fused = fused && pm.iter().all(|&x| x == 0.0 || x > 1e-200);
            let per = if fused { rest.map(|x| 1.0 / x) } else { rest };
            let prize = pay[placed];
            let more = placed + 1 < places;
            for (i, stack) in stacks.iter().enumerate() {
                if mask & (1 << i) != 0 {
                    continue;
                }
                let x: Abreast = std::array::from_fn(|l| pm[l] * stack[l]);
                let p = if fused {
                    quotient(x, rest, per)
                } else {
                    std::array::from_fn(|l| x[l] / rest[l])
                };
                for l in 0..ABREAST {
                    table[i][l] += p[l] * prize;
                }
                if more {
                    let next = &mut chance[here + (mask | 1 << i)];
                    for l in 0..ABREAST {
                        next[l] += p[l];
                    }
                }
            }
            for (g, group) in groups.iter().enumerate() {
                let left = group.count - placed_of[g];
                if left == 0 || !more {
                    continue;
                }
                let x = pm.map(|pm| pm * left as f64 * group.stack);
                let p = if fused {
                    quotient(x, rest, per)
                } else {
                    std::array::from_fn(|l| x[l] / rest[l])
                };
                let next = &mut chance[(block + step[g]) % ring * full + mask];
                for l in 0..ABREAST {
                    next[l] += p[l];
                }
            }
        }
        for (c, &r) in placed_of.iter_mut().zip(&radix) {
            *c += 1;
            if *c < r {
                break;
            }
            *c = 0;
        }
    }
    if floor > 0.0 {
        table.iter_mut().flatten().for_each(|e| *e += floor);
    }
    table
}

/// x / by, given per = 1 / by, to the last bit: two corrections of x * per, each
/// by what is left of x, end at the nearest number (Markstein). For numbers far
/// from the smallest and the largest there are, or x = 0. A division keeps a
/// processor busy for longer than all of this.
#[inline(always)]
fn quotient(x: Abreast, by: Abreast, per: Abreast) -> Abreast {
    let mut out = [0.0; ABREAST];
    for l in 0..ABREAST {
        let mut q = x[l] * per[l];
        q = (-by[l]).mul_add(q, x[l]).mul_add(per[l], q);
        q = (-by[l]).mul_add(q, x[l]).mul_add(per[l], q);
        out[l] = q;
    }
    out
}

/// True when Malmuth–Harville prize equity is affine in chips for every chip
/// distribution among `players` remaining players (winner-take-all, heads-up,
/// or any structure where places 2..=`players` all pay the same amount).
fn payouts_affine(payouts: &[f64], players: usize) -> bool {
    if players <= 1 {
        return true;
    }
    let tail = payouts.get(1).copied().unwrap_or(0.0);
    (2..players).all(|k| payouts.get(k).copied().unwrap_or(0.0) == tail)
}

/// `IcmTables::stakes`.
fn stakes(terms: &[Term], n: usize) -> Vec<f32> {
    let apart = |endings: &[(Vec<u8>, Vec<f32>)], p: usize| {
        let worth = endings.iter().map(|ending| ending.1[p]);
        let (least, most) = worth.fold((f32::INFINITY, f32::NEG_INFINITY), |(least, most), v| {
            (least.min(v), most.max(v))
        });
        (most - least).max(0.0)
    };
    let stake = |term: &Term, p: usize| {
        let all_in = (term.stack_off.as_ref())
            .map_or((0.0, 0.0), |a| (a.weight as f32, apart(&a.outcomes, p)));
        apart(&term.outcomes, p) * (1.0 - all_in.0) + all_in.0 * all_in.1
    };
    let terms = terms.iter();
    terms
        .flat_map(|term| (0..n).map(move |p| stake(term, p)))
        .collect()
}

impl IcmTables {
    pub(super) fn build(s: &PreflopSolver, icm: &IcmConfig) -> IcmTables {
        let n = s.n;
        let start: Vec<f64> = (0..n)
            .map(|i| s.cfg.stack_of(i) + s.cfg.ante_of(i))
            .collect();
        let groups = icm.groups();
        let players = icm.players(n);
        let maybe_splits = icm.may_split(n);
        let prizes: f64 = icm.payouts.iter().take(players).sum();
        let chips = start.iter().sum::<f64>()
            + groups.iter().map(|g| g.stack * g.count as f64).sum::<f64>();
        let pool = icm.bounties.as_ref().map_or(0.0, Bounties::pool);
        let scale = chips / (prizes + pool);
        let (mut start_equity, mut group_equity) = prizes_of_all(&start, &groups, &icm.payouts);
        if pool > 0.0 {
            // before the hand every bounty is still to be won
            for (e, stack) in start_equity.iter_mut().zip(&start) {
                *e += pool * stack / chips;
            }
            for (e, g) in group_equity.iter_mut().zip(&groups) {
                *e += pool * g.stack / chips;
            }
        }

        let mut index = vec![u32::MAX; s.nodes.len()];
        let mut terms = Vec::new();
        let mut endings = Endings {
            start: &start,
            chips,
            bounties: icm.bounties.as_ref(),
            keys: HashMap::new(),
            stacks: Vec::new(),
        };
        let mut refs: Vec<Vec<Ending>> = Vec::new();
        let mut stack_off_refs: Vec<Option<Vec<Ending>>> = Vec::new();
        let mut split_refs: Vec<Option<Ending>> = Vec::new();
        for (node, nd) in s.nodes.iter().enumerate() {
            if nd.kind != KIND_FOLD_WIN && nd.kind != KIND_POT_SHARE {
                continue;
            }
            let pots = pots_of(nd);
            let (winners, term_refs) = endings.outcomes(&pots, &nd.invested);
            let mut stack_off = None;
            let mut off_refs = None;
            // what the live seats can still play for: the second largest stack behind
            let mut behind: Vec<f64> = (0..n)
                .filter(|&q| nd.live & (1 << q) != 0)
                .map(|q| s.cfg.left(q, nd.invested[q]).max(0.0))
                .collect();
            behind.sort_by(|a, b| b.partial_cmp(a).unwrap());
            let cover = behind.get(1).copied().unwrap_or(0.0);
            // Its own rate only where three can still go all in: when somebody
            // is all in already and two called, those two play on as two do.
            let rate = match icm.stack_off_3p {
                Some(k) if behind.get(2).is_some_and(|&left| left > 1e-9) => k,
                _ => icm.stack_off,
            };
            let all_in =
                maybe_splits && nd.kind == KIND_POT_SHARE && behind.len() == 2 && cover <= 1e-9;
            let split = all_in.then(|| {
                let shared: Vec<u32> = pots.iter().map(|&(_, mask)| mask).collect();
                endings.end(&pots, &nd.invested, &shared)
            });
            if nd.kind == KIND_POT_SHARE
                && nd.side_pots.is_empty()
                && rate > 0.0
                && cover > 1e-9
                && nd.pot > 0.0
            {
                let commit: Vec<f64> = (0..n)
                    .map(|q| {
                        if nd.live & (1 << q) != 0 {
                            s.cfg.left(q, nd.invested[q]).max(0.0).min(cover)
                        } else {
                            0.0
                        }
                    })
                    .collect();
                let paid: Vec<f64> = (0..n).map(|q| nd.invested[q] + commit[q]).collect();
                let a_pots = super::settle_pots(&s.cfg, &paid, nd.live)
                    .map(|(_, p)| p)
                    .filter(|p| !p.is_empty())
                    .unwrap_or_else(|| vec![(paid.iter().sum(), nd.live)]);
                let wins = (0..n)
                    .map(|q| {
                        a_pots
                            .iter()
                            .filter(|(_, m)| m & (1 << q) != 0)
                            .map(|(a, _)| a)
                            .sum()
                    })
                    .collect();
                let (a_winners, a_ids) = endings.outcomes(&a_pots, &paid);
                stack_off = Some(StackOff {
                    weight: rate / (rate + cover / nd.pot),
                    pot: nd.pot,
                    pots: a_pots,
                    outcomes: a_winners.into_iter().map(|w| (w, Vec::new())).collect(),
                    commit,
                    wins,
                });
                off_refs = Some(a_ids);
            }
            index[node] = terms.len() as u32;
            terms.push(Term {
                pots,
                outcomes: winners.into_iter().map(|w| (w, Vec::new())).collect(),
                stack_off,
                split: None,
                needs_odds: 0,
            });
            refs.push(term_refs);
            stack_off_refs.push(off_refs);
            split_refs.push(split);
        }
        let race = many_orders(n, &groups, &icm.payouts)
            .then(|| Race::new(n, start.iter().sum(), &groups, &icm.payouts));
        let equities = equities_after(
            &start,
            &endings.stacks,
            &groups,
            &icm.payouts,
            race.as_ref(),
        );
        let bal = pair_equities(s);
        let later = icm.later(s, &start, &endings.stacks, scale, &bal);
        let change = |end: &Ending, i: usize| -> f64 {
            let bounty = end.bounty.get(i).copied().unwrap_or(0.0);
            let later = later.get(end.stacks * n + i).copied().unwrap_or(0.0);
            (equities[end.stacks * n + i] + bounty - start_equity[i]) * scale + later
        };
        let price = |end: &Ending| -> Vec<f32> { (0..n).map(|i| change(end, i) as f32).collect() };
        for (t, term) in terms.iter_mut().enumerate() {
            for (outcome, end) in term.outcomes.iter_mut().zip(&refs[t]) {
                outcome.1 = price(end);
            }
            if let (Some(a), Some(ends)) = (term.stack_off.as_mut(), &stack_off_refs[t]) {
                for (outcome, end) in a.outcomes.iter_mut().zip(ends) {
                    outcome.1 = price(end);
                }
            }
            if let (Some(split), [a, b]) = (&split_refs[t], &refs[t][..]) {
                let extra: Vec<f64> = (0..n)
                    .map(|i| change(split, i) - 0.5 * (change(a, i) + change(b, i)))
                    .collect();
                let pot: f64 = term.pots.iter().map(|(amt, _)| *amt).sum();
                let tol = (1e-9 * pot).max(1e-12 * chips);
                if extra.iter().any(|x| x.abs() > tol) {
                    term.split = Some(extra.into_iter().map(|x| x as f32).collect());
                }
            }
            term.needs_odds = term_needs_odds(term, n);
        }
        let splits = terms.iter().any(|t| t.split.is_some());
        IcmTables {
            id: new_id(),
            index,
            splits,
            stakes: stakes(&terms, n),
            terms,
            scale,
            start_equity,
            groups,
            group_equity,
            bal,
            deals: s.cfg.card_removal.then(removal::weights_by_opponent),
        }
    }

    /// The same tables for a cash game with a side game: chips net of rake,
    /// and `gains[w]` when seat w wins the main pot.
    pub(super) fn build_side(s: &PreflopSolver, gains: &Gains) -> IcmTables {
        let n = s.n;
        let mut index = vec![u32::MAX; s.nodes.len()];
        let mut terms = Vec::new();
        for (node, nd) in s.nodes.iter().enumerate() {
            if nd.kind != KIND_FOLD_WIN && nd.kind != KIND_POT_SHARE {
                continue;
            }
            let rake = if nd.kind == KIND_FOLD_WIN {
                s.fold_win_rake(nd)
            } else {
                s.rake_of(nd.pot)
            };
            // rake comes off the whole pot once, shared by the size of each pot
            let kept = if nd.pot > 0.0 {
                (nd.pot - rake) / nd.pot
            } else {
                0.0
            };
            let pots = pots_of(nd);
            let mut winners = Vec::new();
            enumerate(&pots, 0, &mut Vec::new(), &mut winners);
            let outcomes: Vec<(Vec<u8>, Vec<f32>)> = winners
                .into_iter()
                .map(|w| {
                    let mut money: Vec<f64> = nd.invested.iter().map(|x| -x).collect();
                    for (&(amount, _), &q) in pots.iter().zip(&w) {
                        money[q as usize] += amount * kept;
                    }
                    for (m, g) in money.iter_mut().zip(&gains[w[0] as usize]) {
                        *m += g;
                    }
                    let money = money.into_iter().map(|x| x as f32).collect();
                    (w, money)
                })
                .collect();
            let live: Vec<usize> = (0..n).filter(|&q| nd.live & (1 << q) != 0).collect();
            let split = match live[..] {
                [a, b] if nd.kind == KIND_POT_SHARE => {
                    let left = |q: usize| s.cfg.left(q, nd.invested[q]);
                    // half a win and half a loss are the chips of a split pot already
                    (left(a).min(left(b)) <= 1e-9).then(|| {
                        (0..n)
                            .map(|i| (-0.5 * (gains[a][i] + gains[b][i])) as f32)
                            .collect()
                    })
                }
                _ => None,
            };
            index[node] = terms.len() as u32;
            let mut term = Term {
                pots,
                outcomes,
                stack_off: None,
                split,
                needs_odds: 0,
            };
            term.needs_odds = term_needs_odds(&term, n);
            terms.push(term);
        }
        let splits = terms.iter().any(|t| t.split.is_some());
        IcmTables {
            id: new_id(),
            index,
            splits,
            stakes: stakes(&terms, n),
            terms,
            scale: 1.0,
            start_equity: Vec::new(),
            groups: Vec::new(),
            group_equity: Vec::new(),
            bal: pair_equities(s),
            deals: s.cfg.card_removal.then(removal::weights_by_opponent),
        }
    }

    /// What hangs on the pots of the terminal `node` for seat `p`, in bb.
    pub(super) fn at_stake(&self, node: usize, p: usize) -> f64 {
        let n = self.stakes.len() / self.terms.len();
        self.stakes[self.index[node] as usize * n + p] as f64
    }

    /// The tables flattened for the GPU (see `gpu/icm.rs`): one entry per
    /// terminal in node order. `None` when a terminal has more than eight
    /// pots, which the packed winner words cannot hold.
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    pub(crate) fn flat(&self, s: &PreflopSolver) -> Option<IcmFlat> {
        let mut f = IcmFlat::default();
        f.pot_start.push(0);
        f.out_start.push(0);
        f.a_pot_start.push(0);
        f.a_out_start.push(0);
        let pack = |w: &[u8]| {
            w.iter()
                .enumerate()
                .fold(0u32, |acc, (k, &x)| acc | (x as u32) << (4 * k))
        };
        for (node, &ti) in self.index.iter().enumerate() {
            if ti == u32::MAX {
                continue;
            }
            let term = &self.terms[ti as usize];
            if term.pots.len() > 8 || term.stack_off.as_ref().is_some_and(|a| a.pots.len() > 8) {
                return None;
            }
            let nd = &s.nodes[node];
            // the chip kernels add the learned part of a flop on the pot before rake
            let kept = nd.pot - s.rake_of(nd.pot);
            f.gross
                .push(if kept > 0.0 { nd.pot / kept } else { 1.0 } as f32);
            if self.splits {
                if term.split.is_some() {
                    f.split_terms.push(f.nodes.len() as u32);
                }
                match &term.split {
                    Some(v) => f.split.extend_from_slice(v),
                    None => f.split.extend(std::iter::repeat_n(0.0, s.n)),
                }
            }
            f.nodes.push(node as u32);
            f.kinds.push(if nd.kind == KIND_FOLD_WIN {
                0
            } else if nd.side_pots.is_empty() {
                1
            } else {
                2
            });
            match &term.stack_off {
                Some(a) => {
                    f.weight.push(a.weight as f32);
                    f.pot.push(a.pot as f32);
                    f.commit.extend(a.commit.iter().map(|&x| x as f32));
                    f.wins.extend(a.wins.iter().map(|&x| x as f32));
                    f.a_masks.extend(a.pots.iter().map(|&(_, m)| m));
                    for (w, value) in &a.outcomes {
                        f.a_winners.push(pack(w));
                        f.a_values.extend_from_slice(value);
                    }
                }
                None => {
                    f.weight.push(0.0);
                    f.pot.push(0.0);
                    f.commit.extend(std::iter::repeat_n(0.0, s.n));
                    f.wins.extend(std::iter::repeat_n(1.0, s.n));
                }
            }
            f.a_pot_start.push(f.a_masks.len() as u32);
            f.a_out_start.push(f.a_winners.len() as u32);
            f.masks.extend(term.pots.iter().map(|&(_, m)| m));
            f.pot_start.push(f.masks.len() as u32);
            for (w, value) in &term.outcomes {
                f.winners.push(pack(w));
                f.values.extend_from_slice(value);
            }
            f.out_start.push(f.winners.len() as u32);
            f.needs_odds.push(term.needs_odds as u32);
        }
        f.bal = self.bal.clone();
        Some(f)
    }

    /// Whether all-ins between two players take split pots apart.
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    pub(crate) fn has_splits(&self) -> bool {
        self.splits
    }

    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    pub(crate) fn terminal_count(&self) -> usize {
        self.terms.len()
    }

    /// How often a terminal asks for the odds of two ranges against each other,
    /// or for the chance that they split.
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    pub(crate) fn pairs_asked(&self) -> usize {
        let asked = |t: &Term| {
            let live = t.pots[0].1.count_ones() as usize;
            let odds = (t.needs_odds != 0) as usize * live * live.saturating_sub(1) / 2;
            odds + t.split.is_some() as usize
        };
        self.terms.iter().map(asked).sum()
    }

    pub(crate) fn outcomes(&self) -> usize {
        self.terms
            .iter()
            .map(|t| t.outcomes.len() + t.stack_off.as_ref().map_or(0, |a| a.outcomes.len()))
            .sum()
    }
}

/// ICM terminals flattened for the GPU, one entry per terminal.
#[derive(Default)]
#[cfg_attr(not(feature = "card"), allow(dead_code))]
pub(crate) struct IcmFlat {
    pub nodes: Vec<u32>,
    /// 0 = fold win, 1 = one pot, 2 = side pots.
    pub kinds: Vec<i32>,
    /// Eligible-seat mask of each pot, terminal t's at `pot_start[t]..pot_start[t + 1]`.
    pub pot_start: Vec<u32>,
    pub masks: Vec<u32>,
    /// Outcomes of terminal t at `out_start[t]..out_start[t + 1]`: winner of
    /// pot k in bits 4k..4k+4, and each seat's prize change at `values[o * n + q]`.
    pub out_start: Vec<u32>,
    pub winners: Vec<u32>,
    pub values: Vec<f32>,
    pub bal: Vec<f32>,
    /// The pot before rake over the pot after it (1 without rake).
    pub gross: Vec<f32>,
    /// The stack-off all-in of each flop pot (empty ranges elsewhere): its
    /// chance, the flop pot, each seat's added chips and eligible pots
    /// (`[t * n + q]`), and its pots and outcomes laid out as above.
    pub weight: Vec<f32>,
    pub pot: Vec<f32>,
    pub commit: Vec<f32>,
    pub wins: Vec<f32>,
    pub a_pot_start: Vec<u32>,
    pub a_masks: Vec<u32>,
    pub a_out_start: Vec<u32>,
    pub a_winners: Vec<u32>,
    pub a_values: Vec<f32>,
    /// When split-pot corrections are active (non-linear ICM payouts,
    /// bounties, or a side game): what a split pot is worth to each seat
    /// beyond half a win and half a loss (`[t * n + q]`, zeros where nothing
    /// splits), and the terminals t that have one. Empty otherwise.
    pub split: Vec<f32>,
    pub split_terms: Vec<u32>,
    /// Per-terminal seat bitmask (`Term::needs_odds`).
    pub needs_odds: Vec<u32>,
}

/// What an ICM game's values mean, for API readers.
#[derive(Debug, Clone, Serialize)]
pub struct IcmSummary {
    /// Big blinds per unit of prize: EVs are prize-equity changes times this.
    pub bb_per_prize: f64,
    /// Each table seat's prize equity before the hand (its share of the
    /// bounties included), in payout units.
    pub seat_equity: Vec<f64>,
    /// With bounties: what taking each seat's bounty pays in cash, in bb.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub knockout_bb: Vec<f64>,
    /// Players at other tables as (stack, count, per-player prize equity
    /// before the hand in payout units), equal stacks grouped.
    pub field: Vec<(f64, usize, f64)>,
    /// Terminal outcomes priced when the game was built.
    pub outcomes: usize,
}

impl PreflopSolver {
    /// Present when the game pays ICM prizes rather than chips.
    pub fn icm_summary(&self) -> Option<IcmSummary> {
        let bounties = self.cfg.icm.as_ref()?.bounties.as_ref();
        let t = self.icm.as_ref()?;
        Some(IcmSummary {
            bb_per_prize: t.scale,
            seat_equity: t.start_equity.clone(),
            knockout_bb: bounties.map_or_else(Vec::new, |b| {
                b.seats.iter().map(|x| x * b.paid * t.scale).collect()
            }),
            field: t
                .groups
                .iter()
                .zip(&t.group_equity)
                .map(|(g, e)| (g.stack, g.count, *e))
                .collect(),
            outcomes: t.outcomes(),
        })
    }
}

/// Reusable per-thread scratch for `icm_terminal_value` (non-reentrant leaf
/// function) so calls pay neither heap allocations nor stack zeroing.
const MAX_ODDS_CACHE: usize = 32;

struct IcmScratch {
    ranges: Ranges,
    odds_sets: [u32; MAX_ODDS_CACHE],
    odds_vals: [[f64; 9]; MAX_ODDS_CACHE],
}

thread_local! {
    static ICM_SCRATCH: std::cell::RefCell<IcmScratch> = const {
        std::cell::RefCell::new(IcmScratch {
            ranges: Ranges::none(),
            odds_sets: [0; MAX_ODDS_CACHE],
            odds_vals: [[0.0; 9]; MAX_ODDS_CACHE],
        })
    };
}

/// The range that every seat (at most 9) had at the last terminal this thread
/// priced, and what came of it. From one terminal to the next most seats keep
/// theirs: in a check of an eight-handed final table 94 of 100 pairs of ranges
/// were weighed a moment ago. What is kept here follows from the ranges, compared
/// bit by bit, from the game's tables and the shared deck, and from nothing else.
struct Ranges {
    /// `IcmTables::id` of the game the odds and shares are for.
    tables: u64,
    reaches: [[f32; NUM_CLASSES]; 9],
    /// The same as shares of one, for the seats in `held`: the others have no hand left.
    dists: [[f32; NUM_CLASSES]; 9],
    held: u16,
    /// `pairs[w * 9 + x]`: the chance that seat w beats seat x (a bit each in
    /// `pairs_known`).
    pairs: [f64; 81],
    pairs_known: u128,
    /// Every class's share of a pot against this seat alone.
    alone: [[f64; NUM_CLASSES]; 9],
    alone_known: u16,
    /// Which cached rows used hero's blockers (two live players).
    alone_conditioned: u16,
    /// What `dists` add up to in the deck (`CoupledDeck::add_up`), 250 KB for a seat
    /// that has met two others in a pot.
    sums: [Vec<f32>; 9],
    sums_known: u16,
}

impl Ranges {
    /// Nobody has a hand.
    const fn none() -> Self {
        Self {
            tables: 0,
            reaches: [[0.0; NUM_CLASSES]; 9],
            dists: [[0.0; NUM_CLASSES]; 9],
            held: 0,
            pairs: [0.0; 81],
            pairs_known: 0,
            alone: [[0.0; NUM_CLASSES]; 9],
            alone_known: 0,
            alone_conditioned: 0,
            sums: [const { Vec::new() }; 9],
            sums_known: 0,
        }
    }

    /// Seat q comes with another range: what came of its last one is void.
    fn replace(&mut self, q: usize, reach: &[f32]) {
        self.reaches[q].copy_from_slice(reach);
        let mass = reach_mass(reach);
        self.held &= !(1 << q);
        if mass > 0.0 {
            self.held |= 1 << q;
            for (d, &r) in self.dists[q].iter_mut().zip(reach) {
                *d = r / mass;
            }
        }
        for x in 0..9 {
            self.pairs_known &= !(1 << (q * 9 + x) | 1 << (x * 9 + q));
        }
        self.alone_known &= !(1 << q);
        self.sums_known &= !(1 << q);
    }
}

/// The ranges at one terminal, looked at when somebody asks for them.
struct LazyRanges<'a> {
    reaches: &'a [Vec<f32>],
    last: &'a mut Ranges,
    /// Seats whose range in `last` is the one they have here.
    seen: u16,
}

impl<'a> LazyRanges<'a> {
    fn new(tables: &IcmTables, reaches: &'a [Vec<f32>], last: &'a mut Ranges) -> Self {
        if last.tables != tables.id {
            last.tables = tables.id;
            last.pairs_known = 0;
            last.alone_known = 0;
        }
        Self {
            reaches,
            last,
            seen: 0,
        }
    }

    /// Whether seat q has a hand left.
    fn ensure(&mut self, q: usize) -> bool {
        let bit = 1u16 << q;
        if self.seen & bit == 0 {
            self.seen |= bit;
            let (had, has) = (&self.last.reaches[q], &self.reaches[q]);
            let differ = had
                .iter()
                .zip(has)
                .fold(0, |differ, (a, b)| differ | (a.to_bits() ^ b.to_bits()));
            if differ != 0 {
                self.last.replace(q, has);
            }
        }
        self.last.held & bit != 0
    }

    /// Chance that seat w beats seat x (even when one has no hand left).
    fn odds(&mut self, tables: &IcmTables, w: usize, x: usize) -> f64 {
        let held = self.ensure(w) & self.ensure(x);
        if self.last.pairs_known & 1 << (w * 9 + x) == 0 {
            // the lower seat first: the two orders round differently
            let (lo, hi) = (w.min(x), w.max(x));
            let r = match held {
                true => {
                    PreflopSolver::icm_pair_odds(tables, &self.last.dists[lo], &self.last.dists[hi])
                }
                false => 0.5,
            };
            self.last.pairs[lo * 9 + hi] = r;
            self.last.pairs[hi * 9 + lo] = 1.0 - r;
            self.last.pairs_known |= 1 << (lo * 9 + hi) | 1 << (hi * 9 + lo);
        }
        self.last.pairs[w * 9 + x]
    }

    /// `showdown_shares` against these seats, which all have a hand, in a pot that
    /// `deck` prices.
    fn deck_shares(&mut self, deck: &CoupledDeck, seats: &[usize]) -> [f64; NUM_CLASSES] {
        let mut dists: [&[f32]; pots::OPPONENTS] = [&[]; _];
        for (to, &q) in dists.iter_mut().zip(seats) {
            *to = &self.last.dists[q];
        }
        if let Some(shares) = pots::at_hand(&dists[..seats.len()]) {
            return shares;
        }
        for &q in seats {
            if self.last.sums_known & (1 << q) == 0 {
                deck.add_up(&self.last.dists[q], &mut self.last.sums[q]);
                self.last.sums_known |= 1 << q;
            }
        }
        let mut sums: [&[f32]; 8] = [&[]; 8];
        for (to, &q) in sums.iter_mut().zip(seats) {
            *to = &self.last.sums[q];
        }
        deck.equities_from(&sums[..seats.len()])
    }
}

/// The deck, when it prices a pot against so many `opponents` and a range's sums are
/// worth keeping: with three at the table hardly a range comes back, and to add one
/// up costs more than to go through it once.
fn kept_deck(s: &PreflopSolver, opponents: usize) -> Option<&CoupledDeck> {
    if s.n < 4 || opponents < 2 || (opponents == 2 && s.three_way.is_some()) {
        return None;
    }
    let shared = CoupledDeck::the_shared();
    Arc::ptr_eq(s.multiway.as_ref()?, shared).then_some(shared)
}

impl PreflopSolver {
    /// What seat `p` loses in prize money when it wins no part of the pot the hand ends in at
    /// `node`, in bb: the average over who takes it. None in a chip game or where no hand ends.
    pub(super) fn icm_pot_lost(&self, node: usize, p: usize) -> Option<f32> {
        let tables = self.icm.as_ref()?;
        let term = tables.terms.get(tables.index[node] as usize)?;
        let lost: Vec<f32> = (term.outcomes.iter())
            .filter(|(winners, _)| !winners.contains(&(p as u8)))
            .map(|(_, change)| change[p])
            .collect();
        (!lost.is_empty()).then(|| lost.iter().sum::<f32>() / lost.len() as f32)
    }

    /// Chance that a hand from range `a` beats one from range `b` (both
    /// normalized), ties split, from the symmetrized pairwise table.
    /// Exploits `bal[j * 169 + h] + bal[h * 169 + j] == 1.0` to iterate rows
    /// over whichever range has fewer nonzero classes.
    fn icm_pair_odds(tables: &IcmTables, a: &[f32], b: &[f32]) -> f64 {
        let nnz_a = a.iter().filter(|&&x| x != 0.0).count();
        let nnz_b = b.iter().filter(|&&x| x != 0.0).count();
        if nnz_a == 0 || nnz_b == 0 {
            return 0.0;
        }
        let sum = |x: &[f32], y: &[f32]| pair_average(x, y, &tables.bal, tables.deals);
        if nnz_a < nnz_b {
            (1.0 - sum(b, a)).clamp(0.0, 1.0)
        } else {
            sum(a, b)
        }
    }

    /// Range-against-range chance of each seat in `set` holding the best
    /// hand among `set`: the product of its heads-up chances against each
    /// other seat, normalized to sum to one.
    fn icm_range_odds(
        &self,
        tables: &IcmTables,
        ranges: &mut LazyRanges<'_>,
        set: u32,
    ) -> [f64; 9] {
        let mut out = [0.0f64; 9];
        let count = set.count_ones();
        if count == 1 {
            out[set.trailing_zeros() as usize] = 1.0;
            return out;
        }
        for (w, slot) in out.iter_mut().enumerate().take(self.n) {
            if set & (1 << w) == 0 {
                continue;
            }
            let mut v = 1f64;
            for x in 0..self.n {
                if x == w || set & (1 << x) == 0 {
                    continue;
                }
                v *= ranges.odds(tables, w, x);
            }
            *slot = v;
        }
        let total: f64 = out[..self.n].iter().sum();
        if total > 0.0 {
            for x in &mut out[..self.n] {
                *x /= total;
            }
        } else if count > 0 {
            let inv = 1.0 / count as f64;
            for (w, slot) in out.iter_mut().enumerate().take(self.n) {
                if set & (1 << w) != 0 {
                    *slot = inv;
                }
            }
        }
        out
    }

    /// `chip_terminal_value` of a single pot that three or more are in, when it is
    /// the shared deck that prices it: the same steps, with its sums at hand.
    fn deck_chip_value(
        &self,
        node: usize,
        p: usize,
        reaches: &[Vec<f32>],
        prob: &[f64; NUM_CLASSES],
        ranges: &mut LazyRanges<'_>,
    ) -> Option<[f32; NUM_CLASSES]> {
        let nd = &self.nodes[node];
        let deck = kept_deck(self, nd.live.count_ones() as usize - 1)?;
        let mut seats = [0usize; 9];
        let mut count = 0;
        for q in (0..self.n).filter(|&q| q != p && nd.live & (1 << q) != 0) {
            if !ranges.ensure(q) {
                return None;
            }
            seats[count] = q;
            count += 1;
        }
        let shares = ranges.deck_shares(deck, &seats[..count]);
        let mut plain = 1f64;
        for (_, reach) in reaches.iter().enumerate().filter(|&(q, _)| q != p) {
            plain *= reach_mass(reach) as f64;
        }
        let (pot, inv) = (nd.pot - self.rake_of(nd.pot), nd.invested[p]);
        // a flop three players see: the three-player net's correction, when it is on
        let corr = self.leaf3_correction(node, p);
        Some(std::array::from_fn(|h| {
            let learned = corr.map_or(0.0, |c| nd.pot * c[h] as f64);
            let value = (plain * (pot * shares[h] + learned - inv)) as f32;
            match self.cfg.card_removal {
                true => (value as f64 / plain * prob[h]) as f32,
                false => value,
            }
        }))
    }

    /// Terminal value for traverser `p` in an ICM game, times `prob` (per
    /// class, the product of the other seats' reach mass), as
    /// `terminal_value` returns. With blockers `prob` differs by class and the
    /// chip-EV share is the one against the conditioned range (removal.rs);
    /// who else wins the pots the seat loses stays range against range.
    pub(super) fn icm_terminal_value(
        &self,
        tables: &IcmTables,
        node: usize,
        p: usize,
        reaches: &[Vec<f32>],
        prob: &[f64; NUM_CLASSES],
        out: &mut [f32],
    ) {
        let nd = &self.nodes[node];
        let term = &tables.terms[tables.index[node] as usize];
        if nd.kind == KIND_FOLD_WIN {
            let v = term.outcomes[0].1[p] as f64;
            for (x, prob) in out.iter_mut().zip(prob) {
                *x = (prob * v) as f32;
            }
            return;
        }
        ICM_SCRATCH.with(|cell| {
            let mut scratch = cell.borrow_mut();
            let IcmScratch {
                ranges,
                odds_sets,
                odds_vals,
            } = &mut *scratch;
            let mut ranges = LazyRanges::new(tables, reaches, ranges);
            let pots = &term.pots;
            let me = 1u32 << p;
            let j = pots.iter().take_while(|(_, mask)| mask & me != 0).count();

            // V[t]: average prize change given the traverser first wins pot t
            // (t = j: wins nothing), over how the other pots fall.
            let use_odds = (term.needs_odds & (1u16 << p)) != 0;
            let mut v_t = [0f64; 10];
            // What losing everything is worth to it when pot t goes to somebody who did
            // not win the pot before it, beyond losing in general (`icm_lost_later`).
            let mut later = [0f64; 10];
            let (mut base, c) = {
                let mut odds_len = 0usize;
                let mut odds_of = |set: u32| -> [f64; 9] {
                    if let Some(i) = odds_sets[..odds_len].iter().position(|&s| s == set) {
                        return odds_vals[i];
                    }
                    let v = self.icm_range_odds(tables, &mut ranges, set);
                    if odds_len < MAX_ODDS_CACHE {
                        odds_sets[odds_len] = set;
                        odds_vals[odds_len] = v;
                        odds_len += 1;
                    }
                    v
                };
                for (t, slot) in v_t.iter_mut().enumerate().take(j + 1) {
                    *slot = icm_v(pots, &term.outcomes, p, t, j, use_odds, &mut odds_of);
                }
                if use_odds {
                    for (t, slot) in later.iter_mut().enumerate().take(j).skip(1) {
                        *slot = icm_lost_later(pots, &term.outcomes, p, t, j, &mut odds_of)
                            .map_or(0.0, |v| v - v_t[j]);
                    }
                }
                // A flop pot that may end all-in: blend in the all-in's values.
                let (mut base, mut c) = if j == 0 {
                    (v_t[0], 0.0)
                } else {
                    (v_t[1], v_t[0] - v_t[1])
                };
                if let Some(a) = &term.stack_off {
                    let ja = a.pots.iter().take_while(|(_, mask)| mask & me != 0).count();
                    let w = a.weight;
                    if ja == 0 {
                        base = (1.0 - w) * base
                            + w * icm_v(&a.pots, &a.outcomes, p, 0, 0, use_odds, &mut odds_of);
                    } else {
                        let win = icm_v(&a.pots, &a.outcomes, p, 0, ja, use_odds, &mut odds_of);
                        let lose = icm_v(&a.pots, &a.outcomes, p, ja, ja, use_odds, &mut odds_of);
                        base =
                            (1.0 - w) * base + w * (lose + a.commit[p] / a.wins[p] * (win - lose));
                        c = (1.0 - w) * c + w * a.pot / a.wins[p] * (win - lose);
                    }
                }
                (base, c)
            };

            if j == 0 {
                // a folded seat: the other two's split counts range against range
                if let Some(split) = &term.split {
                    let extra = split[p] as f64;
                    if extra != 0.0 {
                        base += Self::icm_split_odds(tables, nd.live, &mut ranges) * extra;
                    }
                }
                for (x, prob) in out.iter_mut().zip(prob) {
                    *x = (prob * base) as f32;
                }
                return;
            }
            // The value is linear in b[t][h], the chance class h holds the best
            // hand among pot t's seats: V[j] + sum over t < j of b[t] (V[t] - V[t+1]),
            // and with side pots what `later` adds to V[t] and takes off it.
            // The GPU prices it with the chip-EV kernels by swapping the pot
            // amounts for those coefficients, so the two must stay identical.
            if nd.side_pots.is_empty() {
                // One pot: b is the chip-EV share, which carries the game's
                // showdown or continuation model (the pot lottery at flop leaves).
                // What the winner takes in chips: the pot, net of rake in a cash game.
                let kept = nd.pot - self.rake_of(nd.pot);
                if kept > 0.0 {
                    let deck = self.deck_chip_value(node, p, reaches, prob, &mut ranges);
                    let chip = deck.unwrap_or_else(|| {
                        let mut chip = [0f32; NUM_CLASSES];
                        self.chip_terminal_value(node, p, reaches, &mut chip);
                        chip
                    });
                    let inv = nd.invested[p];
                    let c = c.max(0.0);
                    for h in 0..NUM_CLASSES {
                        out[h] =
                            (prob[h] * base + (chip[h] as f64 + prob[h] * inv) * c / kept) as f32;
                    }
                } else {
                    for (x, pr) in out.iter_mut().zip(prob) {
                        *x = (pr * base) as f32;
                    }
                }
                self.icm_add_split(term, p, nd.live, reaches, prob, out);
                return;
            }
            let mut value = [v_t[j]; NUM_CLASSES];
            for (t, &(_, mask)) in pots[..j].iter().enumerate() {
                let mut opp_seats = [0usize; 9];
                let mut n_opp = 0usize;
                for q in 0..self.n {
                    if q != p && mask & (1 << q) != 0 && ranges.ensure(q) {
                        opp_seats[n_opp] = q;
                        n_opp += 1;
                    }
                }
                let opp_seats = &opp_seats[..n_opp];
                let computed;
                let b = match opp_seats {
                    &[q] => {
                        // The same opponent can also be the only rival in
                        // a layer of a multiway showdown. That uses the
                        // unconditioned share, so key the row by both.
                        let bit = 1 << q;
                        let blocked = self.cfg.card_removal && nd.live.count_ones() == 2;
                        let last = &mut ranges.last;
                        if last.alone_known & bit == 0
                            || (last.alone_conditioned & bit != 0) != blocked
                        {
                            last.alone[q] = if blocked {
                                last.alone_conditioned |= bit;
                                self.conditioned_showdown_shares(&last.dists[q])
                            } else {
                                last.alone_conditioned &= !bit;
                                self.showdown_shares(&[&last.dists[q]])
                            };
                            last.alone_known |= bit;
                        }
                        &last.alone[q]
                    }
                    _ => {
                        computed = match kept_deck(self, n_opp) {
                            Some(deck) => ranges.deck_shares(deck, opp_seats),
                            None => {
                                let mut opponents: [&[f32]; 9] = [&[]; 9];
                                for (dst, &q) in opponents.iter_mut().zip(opp_seats) {
                                    *dst = &ranges.last.dists[q];
                                }
                                self.showdown_shares(&opponents[..n_opp])
                            }
                        };
                        &computed
                    }
                };
                let c = v_t[t] - v_t[t + 1] - later[t] + later[t + 1];
                for h in 0..NUM_CLASSES {
                    value[h] += b[h] * c;
                }
            }
            for h in 0..NUM_CLASSES {
                out[h] = (prob[h] * value[h]) as f32;
            }
            self.icm_add_split(term, p, nd.live, reaches, prob, out);
        });
    }

    /// Chance that the two players still in split the pot, range against
    /// range (0 when either has no hand left).
    fn icm_split_odds(tables: &IcmTables, live: u32, ranges: &mut LazyRanges<'_>) -> f64 {
        let mut seats = [0usize; 2];
        let mut count = 0usize;
        for q in 0..9 {
            if live & (1 << q) != 0 && ranges.ensure(q) {
                if count == 2 {
                    return 0.0;
                }
                seats[count] = q;
                count += 1;
            }
        }
        if count != 2 {
            return 0.0;
        }
        let (a, b) = (&ranges.last.dists[seats[0]], &ranges.last.dists[seats[1]]);
        let nnz_a = a.iter().filter(|&&x| x != 0.0).count();
        let nnz_b = b.iter().filter(|&&x| x != 0.0).count();
        if nnz_a == 0 || nnz_b == 0 {
            return 0.0;
        }
        // TieTable is symmetric, so iterate rows over whichever range has fewer nonzeros.
        let (outer, inner) = if nnz_a < nnz_b { (a, b) } else { (b, a) };
        pair_average(inner, outer, &TieTable::standard().t, tables.deals)
    }

    /// Add what each hand's split pots are worth beyond half a win and half
    /// a loss, in an all-in between `p` and one other player.
    fn icm_add_split(
        &self,
        term: &Term,
        p: usize,
        live: u32,
        reaches: &[Vec<f32>],
        prob: &[f64; NUM_CLASSES],
        out: &mut [f32],
    ) {
        let Some(split) = &term.split else { return };
        let extra = split[p] as f64;
        if extra == 0.0 {
            return;
        }
        let q = (live & !(1 << p)).trailing_zeros() as usize;
        let ties = &TieTable::standard().t; // symmetric: by hero and by opponent alike
        let mut add = |h: usize, tied: f64, all: f64| {
            if all > 0.0 {
                out[h] = (out[h] as f64 + prob[h] * extra * tied / all) as f32;
            }
        };
        if self.cfg.card_removal {
            let w = removal::weights_by_opponent();
            let (all, tied) = super::pairwise::conditioned_share(&reaches[q], w, ties);
            (0..NUM_CLASSES).for_each(|h| add(h, tied[h], all[h]));
        } else {
            let all: f64 = reaches[q].iter().map(|&x| x as f64).sum();
            let tied = super::pairwise::share(&reaches[q], ties);
            (0..NUM_CLASSES).for_each(|h| add(h, tied[h] as f64, all));
        }
    }
}

/// True when `icm_v(pots, outcomes, p, t, j, _)` can depend on opponent range
/// odds (at least two structurally compatible outcomes with distinct `value[p]`).
fn call_needs_odds(
    pots: &[(f64, u32)],
    outcomes: &[(Vec<u8>, Vec<f32>)],
    p: usize,
    t: usize,
    j: usize,
) -> bool {
    let me = 1u32 << p;
    let mut first: Option<u32> = None;
    for (w, value) in outcomes {
        let mut ok = true;
        for (k, &(_, mask)) in pots.iter().enumerate() {
            let wk = w[k] as usize;
            if k > 0 && mask & (1 << w[k - 1]) != 0 {
                if w[k] != w[k - 1] {
                    ok = false;
                    break;
                }
                continue;
            }
            let cand = if mask & me != 0 {
                if k == t {
                    if wk != p {
                        ok = false;
                        break;
                    }
                    continue;
                }
                if t == j {
                    mask & !me
                } else if k < t {
                    mask & !pots[t].1 & !me
                } else {
                    0
                }
            } else {
                mask
            };
            if cand & (1 << wk) == 0 {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        let bits = value[p].to_bits();
        match first {
            None => first = Some(bits),
            Some(prev) if prev != bits => return true,
            Some(_) => {}
        }
    }
    false
}

/// Bitmask over seats `0..n` whose `icm_v` evaluations at `term` depend on
/// opponent range odds.
fn term_needs_odds(term: &Term, n: usize) -> u16 {
    let mut mask = 0u16;
    for p in 0..n {
        let me = 1u32 << p;
        let j = term.pots.iter().take_while(|(_, m)| m & me != 0).count();
        let needed = (0..=j).any(|t| call_needs_odds(&term.pots, &term.outcomes, p, t, j))
            || term.stack_off.as_ref().is_some_and(|a| {
                let ja = a.pots.iter().take_while(|(_, m)| m & me != 0).count();
                if ja == 0 {
                    call_needs_odds(&a.pots, &a.outcomes, p, 0, 0)
                } else {
                    call_needs_odds(&a.pots, &a.outcomes, p, 0, ja)
                        || call_needs_odds(&a.pots, &a.outcomes, p, ja, ja)
                }
            });
        if needed {
            mask |= 1u16 << p;
        }
    }
    mask
}

/// The traverser's average prize change when it first wins pot `t` of
/// `pots` (t = j: wins nothing, j being how many pots it is eligible for),
/// over how the other pots fall by the other seats' range odds.
fn icm_v(
    pots: &[(f64, u32)],
    outcomes: &[(Vec<u8>, Vec<f32>)],
    p: usize,
    t: usize,
    j: usize,
    use_odds: bool,
    odds_of: &mut dyn FnMut(u32) -> [f64; 9],
) -> f64 {
    let (mut num, mut den) = (0f64, 0f64);
    for (w, value) in outcomes {
        let chance = if use_odds {
            way_odds(pots, w, p, t, j, odds_of)
        } else {
            way_odds(pots, w, p, t, j, &mut |_| [1.0; 9])
        };
        if chance > 0.0 {
            if !use_odds {
                return value[p] as f64;
            }
            num += chance * value[p] as f64;
            den += chance;
        }
    }
    if den > 0.0 {
        num / den
    } else {
        0.0
    }
}

/// The traverser's average prize change when it wins nothing and the winner of
/// pot `t - 1` is not in pot `t`, so that somebody else wins that one (0 < t < j).
/// None when that cannot happen.
///
/// Only then can the traverser still win pot `t`, so the chance that it does comes
/// off this average, and not off the one over all the ways to win nothing. In other
/// words, a seat that loses a side pot as well has lost it to a hand that more often
/// won the main pot too: the short stack then won the main pot less often than by its
/// range alone, and more often busted in the same hand.
fn icm_lost_later(
    pots: &[(f64, u32)],
    outcomes: &[(Vec<u8>, Vec<f32>)],
    p: usize,
    t: usize,
    j: usize,
    odds_of: &mut dyn FnMut(u32) -> [f64; 9],
) -> Option<f64> {
    let (mut num, mut den) = (0f64, 0f64);
    for (w, value) in outcomes {
        if pots[t].1 & (1 << w[t - 1]) != 0 {
            continue;
        }
        let chance = way_odds(pots, w, p, j, j, odds_of);
        num += chance * value[p] as f64;
        den += chance;
    }
    (den > 0.0).then(|| num / den)
}

/// How likely the pots fall to the winners `w` when traverser `p` first wins pot
/// `t` of the `j` it is in, by the other seats' range odds: 0 when that does not
/// go together.
fn way_odds(
    pots: &[(f64, u32)],
    w: &[u8],
    p: usize,
    t: usize,
    j: usize,
    odds_of: &mut dyn FnMut(u32) -> [f64; 9],
) -> f64 {
    let me = 1u32 << p;
    let mut q = 1f64;
    for (k, &(_, mask)) in pots.iter().enumerate() {
        let wk = w[k] as usize;
        if k > 0 && mask & (1 << w[k - 1]) != 0 {
            if w[k] != w[k - 1] {
                return 0.0;
            }
            continue;
        }
        let cand = if mask & me != 0 {
            if k == t {
                if wk != p {
                    return 0.0;
                }
                continue;
            }
            if t == j {
                mask & !me
            } else if k < t {
                mask & !pots[t].1 & !me
            } else {
                0 // the traverser already won a larger pot it is in
            }
        } else {
            mask
        };
        if cand & (1 << wk) == 0 {
            return 0.0;
        }
        if cand.count_ones() > 1 {
            q *= odds_of(cand)[wk];
        }
        if q == 0.0 {
            return 0.0;
        }
    }
    q
}

/// Dot product in eight independent lanes, so it vectorizes.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut acc = [0f32; 8];
    let (ca, ra) = a.as_chunks::<8>();
    let (cb, rb) = b.as_chunks::<8>();
    let tail: f32 = ra.iter().zip(rb).map(|(x, y)| x * y).sum();
    for (x, y) in ca.iter().zip(cb) {
        for i in 0..8 {
            acc[i] += x[i] * y[i];
        }
    }
    acc.iter().sum::<f32>() + tail
}

/// Average equity or split rate of two nonempty, normalized ranges. With
/// blockers the two hands must fit together. Divide once for the whole pair,
/// not once per class: holding AA leaves one AA but all six KK. This is the
/// conditional price, not the chance of reaching the terminal.
fn pair_average(inner: &[f32], outer: &[f32], table: &[f32], deals: Option<&[f32]>) -> f64 {
    if let Some(w) = deals {
        let (all, value) = super::pairwise::conditioned_share(outer, w, table);
        let sum = |row: &[f64]| {
            inner
                .iter()
                .zip(row)
                .map(|(&x, y)| x as f64 * y)
                .sum::<f64>()
        };
        // Every pair of classes has at least one legal deal.
        return sum(&value) / sum(&all);
    }
    let mut total = 0f32;
    for (j, &d) in outer.iter().enumerate() {
        if d != 0.0 {
            total += d * dot(&table[j * NUM_CLASSES..(j + 1) * NUM_CLASSES], inner);
        }
    }
    total as f64
}

#[cfg(test)]
mod tests;

/// The quick ways of this file against the plain ones, to the last bit.
#[cfg(test)]
mod same_bits {
    use super::super::{
        equity::EquityTable,
        leaf3::{constant_net3, OUTPUTS3},
        KIND_ACTION,
    };
    use super::*;

    /// The same numbers every time (xorshift).
    struct Dice(u64);

    impl Dice {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        /// From 0 up to 1.
        fn unit(&mut self) -> f64 {
            (self.next() >> 11) as f64 / (1u64 << 53) as f64
        }
        fn between(&mut self, lo: f64, hi: f64) -> f64 {
            lo + (hi - lo) * self.unit()
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
        /// About `held` classes with weights that add up to 1.
        fn range(&mut self, held: usize) -> Vec<f32> {
            let mut range = vec![0f32; NUM_CLASSES];
            for _ in 0..held {
                range[self.below(NUM_CLASSES)] = self.between(1e-6, 1.0) as f32;
            }
            let mass: f32 = range.iter().sum();
            range.iter().map(|x| x / mass.max(1e-30)).collect()
        }
    }

    #[test]
    fn endings_side_by_side_are_worth_what_each_is_alone() {
        let group = |stack: f64, count: usize| Group { stack, count };
        let fields = [
            vec![],
            vec![group(25.0, 30)],
            vec![group(12.5, 3), group(40.0, 9)],
            vec![group(7.0, 1), group(90.0, 4), group(0.3, 2)],
        ];
        let falling: Vec<f64> = (0..30).map(|k| 100.0 * 0.83f64.powi(k)).collect();
        let prizes = [
            falling.clone(),
            falling[..9].to_vec(),
            vec![50.0, 30.0, 20.0],
            vec![10.0; 40],                         // all the same
            vec![1.0],                              // the winner takes it all
            vec![40.0, 25.0, 15.0, 10.0, 0.0, 0.0], // zeros at the end
            vec![10.0, 30.0, 5.0, 20.0, 7.0],       // not in order
            vec![],
        ];
        let mut dice = Dice(0x1234_5678_9abc_def1);
        let mut compared = 0;
        for n in 2..=9 {
            for (field, payouts) in fields
                .iter()
                .flat_map(|f| prizes.iter().map(move |p| (f, p)))
            {
                // More than two batches, the last one not full, with zero to all
                // but one of the players out. Equal stacks that bust together
                // share a place.
                let mut start: Vec<f64> = (0..n).map(|_| dice.between(0.5, 80.0)).collect();
                start[n - 1] = start[0];
                let endings: Vec<Vec<f64>> = (0..21)
                    .map(|e| {
                        let mut after: Vec<f64> =
                            start.iter().map(|s| s * dice.between(0.01, 3.0)).collect();
                        for _ in 0..e % (n + 1) {
                            after[dice.below(n)] = 0.0;
                        }
                        if e % 5 == 1 {
                            after[dice.below(n)] = 2e-9; // hardly still in
                        }
                        if e % 5 == 3 {
                            after[dice.below(n)] = 1e9;
                        }
                        if after.iter().all(|&x| x == 0.0) {
                            after[0] = 1.0;
                        }
                        after
                    })
                    .collect();
                let all = equities_after(&start, &endings, field, payouts, None);
                for (after, got) in endings.iter().zip(all.chunks(n)) {
                    let alone = icm_after_hand(&start, after, field, payouts).0;
                    for (a, b) in alone.iter().zip(got) {
                        assert_eq!(a.to_bits(), b.to_bits(), "{after:?} {field:?} {payouts:?}");
                        compared += 1;
                    }
                }
                // every processor gets the same, with a quick quotient or without
                let stacks: Vec<Abreast> = (0..n)
                    .map(|_| std::array::from_fn(|_| dice.between(0.01, 200.0)))
                    .collect();
                let plain = prizes_portable::<false>(&stacks, field, payouts);
                assert_eq!(prizes_portable::<true>(&stacks, field, payouts), plain);
                assert_eq!(super::prizes(&stacks, field, payouts), plain);
            }
        }
        assert!(compared > 20_000);
    }

    #[test]
    fn a_race_prices_endings_too() {
        let start = [8.0, 3.0, 12.0, 3.0];
        let field = [Group {
            stack: 20.0,
            count: 30,
        }];
        let payouts: Vec<f64> = (0..32).map(|k| 100.0 * 0.9f64.powi(k)).collect();
        let endings = [
            vec![9.5, 2.0, 11.5, 3.0],
            vec![11.0, 0.0, 12.0, 3.0],
            vec![8.0, 0.0, 18.0, 0.0],
        ];
        let race = Race::new(4, 26.0, &field, &payouts);
        let want = equities_after(&start, &endings, &field, &payouts, None);
        let got = equities_after(&start, &endings, &field, &payouts, Some(&race));
        for (got, want) in got.iter().zip(&want) {
            assert!((got - want).abs() <= 1e-6 * want, "{got} for {want}");
        }
    }

    /// A stack of its own for every player elsewhere: [`many_orders`] then asks
    /// for the race, which pays what the finishing orders pay.
    #[test]
    fn a_race_prices_a_stack_for_each_player_elsewhere() {
        let mut dice = Dice(0x5eed_0fa1_1be7_0c1a);
        let falling = |n: usize| (1..=n).map(|k| 100.0 / k as f64).collect::<Vec<_>>();
        let mut worst = 0f64;
        let tables = [(8, 9, 6), (8, 9, 17), (9, 9, 9), (6, 11, 3), (3, 15, 18)];
        for (seats, elsewhere, paid) in tables {
            let start: Vec<f64> = (0..seats).map(|_| dice.between(1.0, 60.0)).collect();
            let field: Vec<Group> = (0..elsewhere)
                .map(|_| Group {
                    stack: dice.between(0.5, 60.0),
                    count: 1,
                })
                .collect();
            let payouts = falling(paid);
            assert!(many_orders(seats, &field, &payouts));
            // a seat wins from others, some of them everything
            let endings: Vec<Vec<f64>> = (0..16)
                .map(|e| {
                    let mut after = start.clone();
                    let winner = dice.below(seats);
                    for _ in 0..=e % 3 {
                        let loser = (winner + 1 + dice.below(seats - 1)) % seats;
                        let all = dice.below(2) == 0;
                        let lost = after[loser] * if all { 1.0 } else { dice.between(0.0, 1.0) };
                        after[loser] -= lost;
                        after[winner] += lost;
                    }
                    after
                })
                .collect();
            let race = Race::new(seats, start.iter().sum(), &field, &payouts);
            let want = equities_after(&start, &endings, &field, &payouts, None);
            let got = equities_after(&start, &endings, &field, &payouts, Some(&race));
            for (got, want) in got.iter().zip(&want) {
                worst = worst.max((got - want).abs() / want.max(1e-3));
            }
        }
        assert!(worst < 1e-9, "{worst}");
        // a few of one stack go on as they did, to the last bit
        let equal = [Group {
            stack: 20.0,
            count: 7,
        }];
        assert!(!many_orders(9, &equal, &falling(16)));
    }

    #[test]
    fn a_quick_quotient_is_the_quotient() {
        let mut dice = Dice(0xfeed_beef_0bad_cafe);
        for round in 0..60_000 {
            let any = |dice: &mut Dice, lo: i32, hi: i32| {
                let e = lo + dice.below((hi - lo) as usize) as i32;
                dice.between(1.0, 2.0) * 2f64.powi(e)
            };
            let mut x: Abreast = std::array::from_fn(|_| any(&mut dice, -720, 66));
            let mut by: Abreast = std::array::from_fn(|_| any(&mut dice, -66, 100));
            if round % 4 == 0 {
                // few digits: quotients that come out even, or nearly
                x = std::array::from_fn(|_| dice.below(4000) as f64);
                by = std::array::from_fn(|_| 1.0 + dice.below(4000) as f64);
            }
            let quick = quotient(x, by, by.map(|b| 1.0 / b));
            for l in 0..ABREAST {
                let plain = x[l] / by[l];
                assert_eq!(quick[l].to_bits(), plain.to_bits(), "{} / {}", x[l], by[l]);
            }
        }
    }

    #[test]
    fn a_pot_priced_with_kept_sums_is_the_deck_s() {
        let deck = CoupledDeck::shared();
        let mut dice = Dice(0x0dd0_0dd0_0dd0_0dd0);
        // (what a seat had before is written over)
        let mut sums = vec![Vec::new(); 8];
        for round in 0..12 {
            for n in 2..=8 {
                let ranges: Vec<Vec<f32>> = (0..n)
                    .map(|q| dice.range([1, 3, 30, 150, 2000][(q + round) % 5]))
                    .collect();
                for (range, sums) in ranges.iter().zip(&mut sums) {
                    deck.add_up(range.as_slice().try_into().unwrap(), sums);
                }
                let its: Vec<&[f32]> = sums[..n].iter().map(|x| &x[..]).collect();
                let bits = |x: [f64; NUM_CLASSES]| x.map(f64::to_bits);
                assert_eq!(
                    bits(deck.equities_from(&its)),
                    bits(deck.equities(&ranges)),
                    "{n}"
                );
            }
        }
    }

    /// Whatever a thread priced before, a terminal is worth what it is worth to
    /// one that has priced nothing, and to one that asks the deck itself.
    #[test]
    fn a_terminal_is_worth_the_same_after_any_other() {
        // One tree (side pots, flops that can end all-in, folded seats beside an
        // all-in) priced in three ways: prizes; prizes with blockers, other odds and
        // the net for flops of three; a raked cash game with a side game and the
        // exact table for three.
        let game = |kind: usize| {
            let realization = ["raw", "leafnet", "raw"][kind];
            let mut cfg = serde_json::json!({
                "positions": ["HJ", "CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.0, 0.5, 1.0],
                "ante": 0.125, "stack": 20.0, "stacks": [20.0, 9.0, 14.0, 6.0, 17.0],
                "open_raises": [2.0], "raise_mults": [], "max_raises": 1, "add_allin": true,
                "realization": realization, "card_removal": kind > 0
            });
            let mut prizes = match kind {
                2 => serde_json::json!({
                    "rake_pct": 5.0, "rake_cap": 1.5,
                    "side_game": {"kind": "squid", "amount": 1.0, "held": [0, 2, 0, 1, 0]}
                }),
                _ => serde_json::json!({
                    "icm": {"payouts": [50.0, 30.0, 20.0],
                            "bounties": {"seats": [5.0, 2.0, 6.0, 8.0, 4.0], "paid": 0.5}}
                }),
            };
            let settings = cfg.as_object_mut().unwrap();
            settings.append(prizes.as_object_mut().unwrap());
            let equities = EquityTable::build([40, 60, 50][kind]);
            let cfg = serde_json::from_value(cfg).unwrap();
            let mut s = PreflopSolver::new(cfg, Arc::new(equities)).unwrap();
            if kind == 1 {
                let gains: Vec<f32> = (0..OUTPUTS3).map(|k| 0.01 + 0.0001 * k as f32).collect();
                let net = constant_net3(&gains);
                s.install_leaf3_net(Arc::new(net)).unwrap();
                assert!(s.refresh_leaf3_values().unwrap().priced > 0);
            }
            if kind == 2 {
                s.set_multiway_equity_model("three_way_table_v1").unwrap();
            }
            s
        };
        let games = [0, 1, 2].map(game);
        // The same with a deck of their own, for which no sums are kept.
        let mut copy = CoupledDeck::default();
        let deck = CoupledDeck::shared();
        copy.order.clone_from(&deck.order);
        copy.lower.clone_from(&deck.lower);
        copy.upper.clone_from(&deck.upper);
        let copy = Arc::new(copy);
        let plain = [0, 1, 2].map(|kind| {
            let mut game = game(kind);
            game.multiway = Some(copy.clone());
            game
        });
        for s in games.iter().chain(&plain) {
            assert_eq!(s.nodes.len(), games[0].nodes.len());
        }
        let ends: Vec<usize> = (0..games[0].nodes.len())
            .filter(|&node| games[0].nodes[node].kind != KIND_ACTION)
            .collect();
        let mut dice = Dice(0x5eed_5eed_5eed_5eed);
        let mut before: Vec<Vec<f32>> = vec![vec![0.0; NUM_CLASSES]];
        let mut reaches = vec![before[0].clone(); 5];
        let (mut pairs, mut shares, mut sums) = (0, 0, 0);
        let rounds: u32 = if cfg!(debug_assertions) { 400 } else { 4_000 };
        for _ in 0..rounds {
            // Up to two seats come with another range: a new one, one from
            // before, or a new one that differs in a single class.
            for _ in 0..dice.below(3) {
                let q = dice.below(5);
                reaches[q] = match dice.below(4) {
                    0 | 1 => before[dice.below(before.len())].clone(),
                    2 => {
                        let mut other = reaches[q].clone();
                        other[dice.below(NUM_CLASSES)] = dice.unit() as f32;
                        other
                    }
                    _ => {
                        let held = [1, 6, 40, 400][dice.below(4)];
                        dice.range(held).iter().map(|x| x * 0.7).collect()
                    }
                };
                if before.len() < 40 {
                    before.push(reaches[q].clone());
                }
            }
            let game = [0, 0, 0, 0, 0, 1, 2, 2][dice.below(8)];
            let (node, p) = (ends[dice.below(ends.len())], dice.below(5));
            let price = |s: &PreflopSolver| {
                let mut out = vec![0f32; NUM_CLASSES];
                s.terminal_value(node, p, &reaches, &mut out);
                out.iter().map(|x| x.to_bits()).collect::<Vec<_>>()
            };
            let ranges = |new: Ranges| {
                ICM_SCRATCH.with(|scratch| std::mem::replace(&mut scratch.borrow_mut().ranges, new))
            };
            // Any two seats' odds, an empty seat's too: the lower one is weighed
            // against the higher, as the card does it.
            if dice.below(2) == 0 {
                let tables = games[game].icm.as_ref().unwrap();
                let dist = |q: usize| {
                    let mass = reach_mass(&reaches[q]);
                    let dist: Vec<f32> = reaches[q].iter().map(|x| x / mass).collect();
                    (mass > 0.0).then_some(dist)
                };
                let mut memory = ranges(Ranges::none());
                let mut last = LazyRanges::new(tables, &reaches, &mut memory);
                for (lo, hi) in (0..5).flat_map(|hi| (0..hi).map(move |lo| (lo, hi))) {
                    let odds = match (dist(lo), dist(hi)) {
                        (Some(lo), Some(hi)) => PreflopSolver::icm_pair_odds(tables, &lo, &hi),
                        _ => 0.5,
                    };
                    let kept = [last.odds(tables, hi, lo), last.odds(tables, lo, hi)];
                    assert_eq!(kept.map(f64::to_bits), [1.0 - odds, odds].map(f64::to_bits));
                }
                ranges(memory);
            }
            let after_others = price(&games[game]);
            let memory = ranges(Ranges::none());
            let alone = price(&games[game]);
            let fresh = ranges(Ranges::none());
            let asked = price(&plain[game]);
            assert_eq!(ranges(memory).sums_known, 0);
            assert_eq!(after_others, alone, "node {node}, seat {p}");
            assert_eq!(asked, alone, "node {node}, seat {p}");
            pairs += fresh.pairs_known.count_ones();
            shares += fresh.alone_known.count_ones();
            sums += fresh.sums_known.count_ones();
        }
        assert!(
            pairs > rounds / 4 && shares > rounds / 40,
            "{pairs} {shares}"
        );
        assert!(sums > rounds / 4, "{sums}");
    }
}
