//! Player models for three-player postflop spots: the heads-up profile locks
//! (`Solver::lock_profile` in `crate::query`) with one or two of the three
//! players modeled and the others free to answer them.
//!
//! HUD stats become a lock on every decision of the modeled player: the SOLVED
//! strategy raked to the stat targets, so which hands bet, call and fold still
//! follows the solve. The rules are the heads-up ones. A third player adds:
//!
//! * Each player has a model of their own. Putting one on or taking it off
//!   leaves the locks of the other two alone.
//! * The raise a player faces need not be of their own bet. Only one that is
//!   counts as a smaller bet (`RAISE_COUNTS`).
//! * The player with the initiative can be all-in while the other two play on.
//!   Nobody holds it then.
//! * Players fold more while all three are in (`THREE_LEFT`).
//!
//! The stats behind the locks stay with the solve (`MwSolver::model_of`), for
//! bets the tree does not have (`super::resize`).

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

use rayon::prelude::*;
use serde::Serialize;

use super::{
    solver::{Dealt, MwSolver},
    tree::{MwNode, KIND_ACTION, KIND_CHANCE, NP},
};
use crate::{
    cards::card_from_str,
    contextual_postflop::{adjust_betting, BettingHistory},
    lock_history::{MAX_BYTES, MAX_EDITS},
    query::{
        rake_to_target, PathStep, PlayerModel, PostflopPotType, PostflopStats, ProfileLockRow,
        ProfileLockSummary, ProfileRootEvidence, ALL_IN_COUNTS, PROFILE_LABEL, RAISE_COUNTS,
    },
    tree::{Action, SENTINEL},
    LockView,
};

/// Two locks that differ by less at every hand are the same model: 0.01%.
/// Rounding came to 0.0001% at most on a river and a turn.
const SAME: f32 = 1e-4;

/// While three players are in, a bet gets the folds of one this much bigger with
/// two left, by street. Counted for bets (docs/bet_sizes.md), taken to hold for
/// raises and all-ins too.
const THREE_LEFT: [f64; 3] = [1.8, 2.5, 2.8];

/// Every lock for the UI, as heads-up `LocksView`, with a count for each of the
/// three players.
#[derive(Debug, Clone, Serialize)]
pub struct MwLocksView {
    /// Every lock that is not part of a player model, in tree order.
    pub locks: Vec<LockView>,
    /// Decisions a player model holds, by player in acting order.
    pub profile: [usize; NP],
}

/// A model that was put on a player.
pub(super) struct PutOn {
    model: Arc<PlayerModel>,
    /// The locks it gave (`MwSolver::model_marks`).
    marks: Vec<u64>,
}

impl MwSolver {
    /// The seat name of player `p`, or P1 to P3 where the spot has none.
    pub fn seat_name(&self, p: usize) -> String {
        let seats = self.spot.config.seats.as_ref();
        match seats.and_then(|seats| seats.get(p)) {
            Some(name) if !name.is_empty() => name.clone(),
            _ => format!("P{}", p + 1),
        }
    }

    /// Whether the lock at `idx` came from a player model.
    pub(crate) fn is_profile_lock(&self, idx: u32) -> bool {
        let label = self.lock_labels.get(&idx);
        label.is_some_and(|l| l.starts_with(PROFILE_LABEL))
    }

    /// How many decisions of each player a model holds, in acting order.
    pub fn profile_lock_counts(&self) -> [usize; NP] {
        let mut counts = [0; NP];
        for &idx in self.locks.keys().filter(|&&idx| self.is_profile_lock(idx)) {
            counts[self.spot.tree.nodes[idx as usize].player as usize] += 1;
        }
        counts
    }

    /// The list of locks with the player models counted per seat.
    pub fn locks_view_by_seat(&self) -> MwLocksView {
        MwLocksView {
            locks: self.manual_lock_views(),
            profile: self.profile_lock_counts(),
        }
    }

    /// Take every player model off. Locks the user set stay. Returns how many
    /// locks went.
    pub fn clear_profile_locks(&mut self) -> usize {
        self.take_profile_locks(None)
    }

    /// Take the model off one player. The models of the other two stay, and so
    /// do the locks the user set. Returns how many locks went.
    pub fn clear_profile_locks_for(&mut self, villain: usize) -> Result<usize, String> {
        check_seat("villain", villain)?;
        Ok(self.take_profile_locks(Some(villain)))
    }

    fn take_profile_locks(&mut self, only: Option<usize>) -> usize {
        let nodes = &self.spot.tree.nodes;
        let of = |idx: u32| only.is_none_or(|p| nodes[idx as usize].player as usize == p);
        let locks = self.locks.keys().copied();
        let gone: Vec<u32> = locks
            .filter(|&idx| self.is_profile_lock(idx) && of(idx))
            .collect();
        for &idx in &gone {
            self.take_lock(idx);
        }
        if !gone.is_empty() {
            self.mark_sym_dirty();
        }
        gone.len()
    }

    /// Lock every decision of `villain` to a postflop stat profile, as heads-up
    /// `Solver::lock_profile`. Another player's model stays on: putting one on
    /// two players leaves the third to answer both. Locks the user set win and
    /// are left as they are. Putting a model on again starts from the solve and
    /// not from the last one, so it never compounds.
    ///
    /// `pf_aggressor`: who arrives with the initiative (the last preflop
    /// raiser), if any of the three does.
    pub fn lock_profile(
        &mut self,
        villain: usize,
        stats: &PostflopStats,
        pf_aggressor: Option<usize>,
    ) -> Result<ProfileLockSummary, String> {
        self.lock_profile_context(villain, stats, pf_aggressor, None)
    }

    /// `lock_profile` with the kind of preflop pot, which the evidence of a
    /// profile with `contextual_betting` is kept by.
    pub fn lock_profile_context(
        &mut self,
        villain: usize,
        stats: &PostflopStats,
        pf_aggressor: Option<usize>,
        pot_type: Option<PostflopPotType>,
    ) -> Result<ProfileLockSummary, String> {
        let model = PlayerModel {
            stats: stats.clone(),
            aggressor: pf_aggressor,
            pot_type,
        };
        let root = Line::first(&model, self.spot.tree.root_street);
        let summary = self.profile_from(villain, &model, root)?;
        self.keep_model(villain, model);
        Ok(summary)
    }

    /// Lock every decision of `villain` to `model`. A branch can start after a
    /// check, facing a bet, or on a later street: `start` is the way to its
    /// root, as this player reads it (`line_to`).
    pub(super) fn profile_from(
        &mut self,
        villain: usize,
        model: &PlayerModel,
        start: Line,
    ) -> Result<ProfileLockSummary, String> {
        check_seat("villain", villain)?;
        check_model(model)?;
        if self.iteration == 0 {
            return Err("solve the spot first — the profile distorts the solved strategy".into());
        }
        let reach = &self.spot.weights[villain];
        if reach.iter().sum::<f32>() <= 0.0 {
            return Err("villain range is empty".into());
        }
        // The walk reads the solve and the user's locks, never an older model
        // of this player: nothing goes before all of the new one is there.
        let walk = ProfileWalk::new(self, villain, model);
        let mut found = ProfileLocks::default();
        walk.node(0, reach, start, &mut found);

        let rows = found.rows(model.stats.contextual_betting.is_some());
        let locked = found.locks.len();
        // Once the others have answered a model, the same one comes out the
        // same but for the rounding (the averages were scaled meanwhile). That
        // is no change: their answer and its accuracy still hold. A label-only
        // difference updates labels in place without invalidating the solve.
        let sigma_same = self.profile_lock_counts()[villain] == locked
            && found.locks.iter().all(|(idx, sigma, _)| {
                self.is_profile_lock(*idx)
                    && self.locks.get(idx).is_some_and(|on| {
                        on.len() == sigma.len()
                            && on.iter().zip(sigma).all(|(a, b)| (a - b).abs() < SAME)
                    })
            });
        if sigma_same {
            for (idx, _, label) in found.locks {
                if self.lock_labels.get(&idx) != Some(&label) {
                    let keep = self.locks[&idx].clone();
                    self.put_lock(idx, keep, label);
                }
            }
        } else {
            self.clear_profile_locks_for(villain)?;
            for (idx, sigma, label) in found.locks {
                self.put_lock(idx, sigma, label);
            }
            self.mark_sym_dirty();
        }
        Ok(ProfileLockSummary {
            locked,
            rows,
            root_evidence: found.root_evidence,
        })
    }

    /// Keep the stats of `model`, which gave player `p` the locks that are on.
    pub(super) fn keep_model(&mut self, p: usize, model: PlayerModel) {
        let marks = self.model_marks(p);
        if marks.is_empty() {
            return;
        }
        let known = &mut self.models[p];
        known.retain(|old| old.marks != marks);
        let model = Arc::new(model);
        known.push(PutOn { model, marks });
        // Undo brings back no more edits than that, beside the one that is on,
        // and a mark is less than a quarter of its lock there.
        let bytes = |known: &[PutOn]| known.iter().map(|put| put.marks.len() * 8).sum::<usize>();
        while known.len() > 1 && (known.len() > MAX_EDITS + 1 || bytes(known) > MAX_BYTES / 4) {
            known.remove(0);
        }
    }

    /// The model that holds decisions of player `p`, as heads-up
    /// `Solver::model`. None without one, and where nobody knows its stats: a
    /// save from before they were in it.
    ///
    /// It is told by its locks. Undo and redo bring back those of an earlier
    /// model, and one of the user's own can stand in the place of some: the
    /// model on is the one that gave all that are left. Of two that gave those
    /// alike it is the one put on last.
    pub(super) fn model_of(&self, p: usize) -> Option<&Arc<PlayerModel>> {
        let on = self.model_marks(p);
        if on.is_empty() {
            return None;
        }
        let gave_all = |put: &&PutOn| on.iter().all(|m| put.marks.binary_search(m).is_ok());
        let put = self.models[p].iter().rev().find(gave_all)?;
        Some(&put.model)
    }

    /// A number for each lock that a model holds of player `p`, in ascending
    /// order. It goes by the decision, the play to the last bit and the label.
    fn model_marks(&self, p: usize) -> Vec<u64> {
        let nodes = &self.spot.tree.nodes;
        let mark = |(idx, sigma): (&u32, &Vec<f32>)| {
            let theirs = nodes[*idx as usize].player as usize == p && self.is_profile_lock(*idx);
            theirs.then(|| {
                let mut hasher = DefaultHasher::new();
                (idx, self.lock_labels.get(idx)).hash(&mut hasher);
                for x in sigma {
                    hasher.write_u32(x.to_bits());
                }
                hasher.finish()
            })
        };
        let mut marks: Vec<u64> = self.locks.par_iter().filter_map(mark).collect();
        marks.sort_unstable();
        marks
    }

    /// The way of `villain` down `path`, a line of this tree, for a branch that
    /// begins there: the cards on it are part of the branch's board.
    pub(super) fn line_to(
        &self,
        villain: usize,
        model: &PlayerModel,
        path: &[PathStep],
    ) -> Result<Line, String> {
        let tree = &self.spot.tree;
        let walk = ProfileWalk::new(self, villain, model);
        let mut line = Line::first(model, tree.root_street);
        let mut node = &tree.nodes[0];
        for step in path {
            let child = match step {
                PathStep::Action { index } => {
                    let child = tree.child(node, *index);
                    line = walk.play(line, node, &tree.node_actions(node)[*index], child);
                    child
                }
                PathStep::Card { card } => {
                    let c = card_from_str(card)?;
                    line = walk.deal(line, node, c, 1);
                    tree.child(node, c as usize)
                }
            };
            node = &tree.nodes[child as usize];
        }
        Ok(Line {
            dealt: Dealt::default(),
            chance: 1.0,
            ..line
        })
    }

    /// What player `p` has in the pot with every chip in it.
    fn all_in(&self, p: usize) -> f64 {
        let tree = &self.spot.tree;
        tree.root_put() + tree.config.stacks[p]
    }

    /// Whether `p` is in the hand at `node` with chips left. (Nodes keep the
    /// money in as f32: nearer to all of it is not told.)
    pub(super) fn can_act(&self, node: &MwNode, p: usize) -> bool {
        node.live & (1 << p) != 0 && (node.put[p] as f64) < self.all_in(p) * (1.0 - 1e-6)
    }
}

fn check_seat(what: &str, p: usize) -> Result<(), String> {
    if p >= NP {
        return Err(format!("{what} must be 0, 1 or 2 (in acting order)"));
    }
    Ok(())
}

/// `PlayerModel::validate` for three players: any of them can have bet last.
pub(super) fn check_model(model: &PlayerModel) -> Result<(), String> {
    if let Some(p) = model.aggressor {
        check_seat("aggressor", p)?;
    }
    model.stats.validate()
}

/// The walk behind [`MwSolver::lock_profile`]. It only reads the solve; the
/// caller installs what it finds.
struct ProfileWalk<'a> {
    solver: &'a MwSolver,
    villain: usize,
    /// The name of the villain's seat, for the labels.
    who: String,
    stats: &'a PostflopStats,
    eps: f32,
    pot_type: Option<PostflopPotType>,
}

/// The way to a node.
#[derive(Clone, Copy)]
pub(super) struct Line {
    dealt: Dealt,
    /// How likely the dealt cards are for who holds two others, with the
    /// suits they stand for.
    chance: f64,
    history: BettingHistory,
    /// The last bet or raise of the street: what its maker put in, as far as
    /// the villain can call it, against the pot it went into.
    size: f64,
    /// The villain has bet or raised on this street.
    own: bool,
}

impl Line {
    /// Before anybody has acted in a spot that starts on `street`.
    fn first(model: &PlayerModel, street: u8) -> Line {
        Line {
            dealt: Dealt::default(),
            chance: 1.0,
            history: BettingHistory::new(model.aggressor, street),
            size: 0.0,
            own: false,
        }
    }
}

/// What one locked node adds to a row of the summary: the mass that arrives,
/// and of it the part that should take the action and the part that does.
#[derive(Default, Clone, Copy)]
struct Played {
    row: usize,
    mass: f64,
    wanted: f64,
    done: f64,
}

/// What the walk found below a node, in the order of the walk, so sums come
/// out the same however the work was shared.
#[derive(Default)]
struct ProfileLocks {
    /// Node, strategy and label of each lock.
    locks: Vec<(u32, Vec<f32>, String)>,
    played: Vec<Played>,
    root_evidence: Option<ProfileRootEvidence>,
}

/// Rows of the summary: 0-2 bet with the initiative by street, 3-5 fold to a
/// bet by street, then these.
const RAISE: usize = 6;
const LEAD: usize = 7;
const STAB: usize = 8;

impl ProfileLocks {
    fn append(&mut self, mut below: ProfileLocks) {
        self.locks.append(&mut below.locks);
        self.played.append(&mut below.played);
    }

    /// Target against achieved per situation, labelled as heads-up.
    fn rows(&self, contextual: bool) -> Vec<ProfileLockRow> {
        let mut sums = [Played::default(); STAB + 1];
        for p in &self.played {
            let sum = &mut sums[p.row];
            sum.mass += p.mass;
            sum.wanted += p.wanted;
            sum.done += p.done;
        }
        let no_initiative = match contextual {
            true => "bet (no initiative)",
            false => "lead (into the raiser)",
        };
        [
            (0, "flop bet (initiative)"),
            (3, "flop fold vs bet"),
            (1, "turn bet (initiative)"),
            (4, "turn fold vs bet"),
            (2, "river bet (initiative)"),
            (5, "river fold vs bet"),
            (RAISE, "raise vs bet"),
            (LEAD, no_initiative),
            (STAB, "stab (after a check)"),
        ]
        .into_iter()
        .filter(|&(row, _)| sums[row].mass > 0.0)
        .map(|(row, label)| ProfileLockRow {
            label: label.into(),
            target: (sums[row].wanted / sums[row].mass * 100.0) as f32,
            achieved: (sums[row].done / sums[row].mass * 100.0) as f32,
        })
        .collect()
    }
}

impl<'a> ProfileWalk<'a> {
    fn new(solver: &'a MwSolver, villain: usize, model: &'a PlayerModel) -> ProfileWalk<'a> {
        let root_mass: f32 = solver.spot.weights[villain].iter().sum();
        ProfileWalk {
            solver,
            villain,
            who: solver.seat_name(villain),
            stats: &model.stats,
            eps: root_mass * 1e-6,
            pot_type: model.pot_type,
        }
    }

    /// Every lock from node `idx` down, where the villain arrives with `reach`
    /// (that of the dealt board: with the odds of the cards in it, deep rivers
    /// would fall under `eps`). The cards of a street are walked side by side.
    fn node(&self, idx: u32, reach: &[f32], line: Line, found: &mut ProfileLocks) {
        let spot = &*self.solver.spot;
        let node = &spot.tree.nodes[idx as usize];
        // Once the villain has folded or is all-in, the others play on without them.
        if !self.solver.can_act(node, self.villain) || reach.iter().sum::<f32>() < self.eps {
            return;
        }
        match node.kind {
            KIND_CHANCE => {
                // The branches `MwSolver::chance_node` goes down, and how many
                // cards each of them stands for.
                let child = |c: u8| spot.tree.child(node, c as usize);
                let valid = match self.solver.use_isomorphism {
                    true => spot.perms_fixing(line.dealt.as_slice()),
                    false => Vec::new(),
                };
                let mut stands_for = [0u8; 52];
                for c in (0..52u8).filter(|&c| child(c) != SENTINEL && !line.dealt.contains(c)) {
                    stands_for[spot.card_rep(c, &valid).0 as usize] += 1;
                }
                let cards: Vec<u8> = (0..52u8).filter(|&c| stands_for[c as usize] > 0).collect();
                let below: Vec<ProfileLocks> = cards
                    .into_par_iter()
                    .map(|c| {
                        let mut reach = reach.to_vec();
                        for (r, h) in reach.iter_mut().zip(&spot.hands[self.villain]) {
                            if h.mask & (1u64 << c) != 0 {
                                *r = 0.0;
                            }
                        }
                        let line = self.deal(line, node, c, stands_for[c as usize]);
                        let mut part = ProfileLocks::default();
                        self.node(child(c), &reach, line, &mut part);
                        part
                    })
                    .collect();
                for part in below {
                    found.append(part);
                }
            }
            KIND_ACTION => {
                let nh = reach.len();
                let sigma = (node.player as usize == self.villain)
                    .then(|| self.lock_node(idx, reach, line, found));
                for (a, act) in spot.tree.node_actions(node).iter().enumerate() {
                    let child = spot.tree.child(node, a);
                    let line = self.play(line, node, act, child);
                    match &sigma {
                        Some(sigma) => {
                            let played = &sigma[a * nh..(a + 1) * nh];
                            let reach: Vec<f32> =
                                reach.iter().zip(played).map(|(r, s)| r * s).collect();
                            self.node(child, &reach, line, found);
                        }
                        None => self.node(child, reach, line, found),
                    }
                }
            }
            _ => {}
        }
    }

    /// `line` after the player at `node` takes `act`, which leads to `child`.
    fn play(&self, line: Line, node: &MwNode, act: &Action, child: u32) -> Line {
        let actor = node.player as usize;
        let mut next = Line {
            history: line.history.after(actor, act),
            ..line
        };
        if act.is_aggressive() {
            let cap = self.solver.all_in(self.villain);
            let put = self.solver.spot.tree.nodes[child as usize].put[actor] as f64;
            let risk = (put.min(cap) - (node.put[actor] as f64).min(cap)).max(0.0);
            if risk > 1e-9 {
                let main_pot: f64 = node.put.iter().map(|&x| (x as f64).min(cap)).sum();
                next.size = risk / main_pot.max(1e-9);
            }
            next.own |= actor == self.villain;
        }
        next
    }

    /// `line` after card `c` comes at `node`, which stands for `cards` cards.
    fn deal(&self, line: Line, node: &MwNode, c: u8, cards: u8) -> Line {
        let history = line.history;
        Line {
            dealt: line.dealt.push(c),
            chance: line.chance * cards as f64 / (48 - node.street as i32) as f64,
            history: BettingHistory {
                // checked by all who could, and that need not be two players
                previous_checked_through: !history.bet_this_street && history.checked != 0,
                // who is all-in bets no more: there is nobody to lead into
                aggressor: history.aggressor.filter(|&p| self.solver.can_act(node, p)),
                ..history.next_street()
            },
            size: 0.0,
            own: false,
        }
    }

    /// What the bet or raise the villain faces at `node` counts as; `call` is the
    /// node that calling it leads to. As counted in tools/phh/bet_sizes.py: a
    /// raise is a smaller bet for who has bet on this street, not for who comes
    /// in cold. A bet is for the last chips when a call leaves the villain without
    /// any, or everybody else.
    fn counts_as(&self, line: &Line, node: &MwNode, call: &MwNode) -> f64 {
        let mut size = line.size;
        if line.own {
            size *= RAISE_COUNTS;
        }
        let others = (0..NP).any(|p| p != self.villain && self.solver.can_act(call, p));
        if !others || !self.solver.can_act(call, self.villain) {
            size *= ALL_IN_COUNTS;
        }
        if node.live.count_ones() as usize == NP {
            size *= THREE_LEFT[(node.street as usize).min(2)];
        }
        size
    }

    /// The solved strategy at `idx`, the same for hands that are mirror images:
    /// the solver plays them alike, and what follows treats equals alike.
    fn solved(&self, idx: u32, dealt: Dealt) -> Vec<f32> {
        let spot = &*self.solver.spot;
        let na = spot.tree.nodes[idx as usize].num_children as usize;
        let mut sigma = vec![0f32; na * spot.hands[self.villain].len()];
        self.solver.solved_strategy_into(idx, &mut sigma);
        self.solver
            .symmetrize_lock(self.villain, dealt, na, &mut sigma);
        sigma
    }

    /// Build the lock for one decision of the villain; returns what they play
    /// there (the fresh lock, or one the user set).
    fn lock_node(&self, idx: u32, reach: &[f32], line: Line, found: &mut ProfileLocks) -> Vec<f32> {
        let (solver, villain, stats) = (self.solver, self.villain, self.stats);
        // the user's own lock wins (point read > profile), as heads-up
        if let Some(own) = solver.locks.get(&idx) {
            if !solver.is_profile_lock(idx) {
                return own.clone();
            }
        }
        let tree = &solver.spot.tree;
        let node = &tree.nodes[idx as usize];
        let acts = tree.node_actions(node);
        let (na, nh) = (acts.len(), reach.len());
        let st = (node.street as usize).min(2);
        let street = ["flop", "turn", "river"][st];
        let mut sigma = self.solved(idx, line.dealt);
        let arrives: f64 = reach.iter().map(|&w| w as f64).sum();
        let mass = arrives * line.chance;

        // The actions: fold, or no bet to face; check or call; bets or raises
        // with their size in percent of the pot, a raise against the pot once
        // the bet is called, as the menu states them.
        let fold = acts.iter().position(|a| matches!(a, Action::Fold));
        let passive = acts
            .iter()
            .position(|a| matches!(a, Action::Check | Action::Call(_)))
            .expect("every decision has a check or a call");
        let call = &tree.nodes[tree.child(node, passive) as usize];
        let owed = call.put[villain] as f64 - node.put[villain] as f64;
        let call_to = match acts[passive] {
            Action::Call(to) => to,
            _ => 0.0,
        };
        let sizes: Vec<(usize, f64)> = acts
            .iter()
            .enumerate()
            .filter_map(|(a, act)| match act {
                Action::Bet(to) | Action::Raise(to) => {
                    Some((a, (to - call_to) / (pot(node) + owed).max(1e-9) * 100.0))
                }
                _ => None,
            })
            .collect();

        let history = line.history;
        let initiative = history.aggressor == Some(villain);
        let contextual = stats.contextual_betting.as_ref();
        if let Some(data) = contextual.filter(|_| fold.is_none() && !(initiative && history.known))
        {
            // Bounded tilts of ALL solved bet sizes, not a rake to a pooled
            // frequency or to one size. Heads-up only the first to act can bet
            // before the player with the initiative; here anyone who sits
            // before them can, and bets the same way.
            let before = history.aggressor.is_some_and(|p| villain < p);
            let kind = history.kind(if before { 0 } else { villain }, node.street);
            let evidence = adjust_betting(
                &mut sigma,
                acts,
                reach,
                data,
                kind,
                node.street,
                self.pot_type,
            );
            if !sizes.is_empty() {
                found.played.push(Played {
                    row: LEAD,
                    mass,
                    wanted: mass * evidence.target as f64 / 100.0,
                    done: mass * evidence.achieved as f64 / 100.0,
                });
            }
            let label = format!(
                "{PROFILE_LABEL} {} {street} {} {:.1}% ({} observations; bounded, solved hand/size mix)",
                self.who, evidence.kind, evidence.achieved, evidence.opportunities
            );
            found.locks.push((idx, sigma.clone(), label));
            if idx == 0 {
                found.root_evidence = Some(evidence);
            }
            return sigma;
        }

        let pref = stats.preferred_size(&sizes);
        let mut target = vec![0f32; na];
        // (row of the summary, share wanted), for the folds and for the bets
        let mut wanted: [Option<(usize, f64)>; 2] = [None; 2];
        let label = if let Some(fold) = fold {
            let size = self.counts_as(&line, node, call);
            let folds = stats.fold_at(st, size);
            // facing an all-in: no raise exists, that part calls
            let raises = pref.map_or(0.0, |_| stats.raise_at(st, size));
            target[fold] = folds as f32;
            target[passive] = (1.0 - folds - raises).max(0.0) as f32;
            if let Some(raise) = pref {
                target[raise] = raises as f32;
                wanted[1] = Some((RAISE, raises));
            }
            wanted[0] = Some((3 + st, folds));
            format!("fold {:.0}% / raise {:.0}%", folds * 100.0, raises * 100.0)
        } else {
            let leading = history.leads_into(villain);
            let (row, what, pct) = match (initiative, leading) {
                (true, _) => (st, "c-bet", stats.cbet[st]),
                (_, true) => (LEAD, "lead", stats.no_initiative_pct(true)),
                _ => (STAB, "stab", stats.no_initiative_pct(false)),
            };
            let bets = match pref {
                Some(_) => (pct as f64 / 100.0).clamp(0.0, 1.0),
                None => 0.0,
            };
            target[passive] = 1.0 - bets as f32;
            if let Some(bet) = pref {
                target[bet] = bets as f32;
                // only where a bet EXISTS: a street without a size cannot meet
                // any target, and averaging it in would mislead
                wanted[1] = Some((row, bets));
            }
            format!("{what} {:.0}%", bets * 100.0)
        };

        // A usual bet size names one size, often one the solve hardly uses.
        // Each hand first moves all its betting onto that size, so who bets
        // still comes from how much the solve bets the hand at any size.
        if let (Some(_), Some(one)) = (stats.bet_pct, pref) {
            for h in 0..nh {
                let all: f32 = sizes.iter().map(|&(a, _)| sigma[a * nh + h]).sum();
                for &(a, _) in &sizes {
                    sigma[a * nh + h] = 0.0;
                }
                sigma[one * nh + h] = all;
            }
        }
        rake_to_target(&mut sigma, na, nh, reach, &target);

        let share = |a: usize| -> f64 {
            let row = &sigma[a * nh..(a + 1) * nh];
            let taken = reach.iter().zip(row).map(|(&w, &s)| w as f64 * s as f64);
            taken.sum::<f64>() / arrives.max(1e-12)
        };
        let done = [
            fold.map_or(0.0, share),
            sizes.iter().map(|&(a, _)| share(a)).sum(),
        ];
        for (wanted, done) in wanted.into_iter().zip(done) {
            if let Some((row, wanted)) = wanted {
                found.played.push(Played {
                    row,
                    mass,
                    wanted: mass * wanted,
                    done: mass * done,
                });
            }
        }
        let label = format!("{PROFILE_LABEL} {} {street} {label}", self.who);
        found.locks.push((idx, sigma.clone(), label));
        sigma
    }
}

/// Every chip in the middle at `node`.
fn pot(node: &MwNode) -> f64 {
    node.put.iter().map(|&x| x as f64).sum()
}
