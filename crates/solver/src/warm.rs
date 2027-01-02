//! Warm starts: begin a solve from what a neighbouring solve learned.
//!
//! Two solves of the same board that differ only in a bet size (the size
//! comparison of `size_sweep`), a small part of a range or the stack (a spot
//! edited and solved again) end close to each other: most hands want the same
//! thing at most decisions. So the second solve need not start from nothing.
//! It takes the first solve's regrets, decision by decision and hand by hand,
//! and goes on from there.
//!
//! Four things make that work:
//!
//! * Only the regrets are carried. The average strategy starts empty, because
//!   an average that held the old game's play would have to be outweighed
//!   before the new answer showed.
//! * The discount clock starts at `WARM_CLOCK`, not at 0. In its first rounds
//!   DCFR cuts what it holds hard (a positive regret keeps half its size
//!   after round 1), which is right for the noise of a cold start and would
//!   throw the carried regrets away here.
//! * The carried regrets fade as those of a solve `WARM_AHEAD` rounds older
//!   do: at round 20 a solve still forgets fast (not one from the river).
//! * The two trees are walked together by action, not by node number, so they
//!   may have different shapes (a bigger bet makes a later raise all-in and
//!   the lines behind it disappear). Where the trees part, the new solve
//!   starts cold.
//!
//! A solve whose locks changed (or that a player model joined) goes on in the
//! same way, from its own last answer: see `restart_after_locks`.
//!
//! The solve that follows is an ordinary one and stops on the same measured
//! accuracy, so a warm start changes how long a solve takes, never what
//! accuracy its result has.

use std::sync::Arc;

use rayon::prelude::*;

use crate::{
    cards::permute_card,
    cfr::{Algorithm, Solver},
    game::{Dealt, Spot},
    rnr::Kept,
    store::Store,
    tree::{Action, Node, Tree, TreeConfig, KIND_ACTION, KIND_CHANCE, SENTINEL},
    without_locks::KeepsPlay,
};

/// Where the discount clock of a warm-started solve begins.
pub const WARM_CLOCK: u32 = 20;

/// How many rounds more than that the regrets of such a solve have behind them
/// (`Discounts::regrets_ahead`). Without it they fade nearly as fast as they
/// come in. Rounds to 0.3% of the pot, without it and with it (2026-12-25): 73
/// and 61 after an edit of a flop (9 edits; 98 from nothing), 54 and 47 after a
/// change of the locks on a turn (24 changes). An edit of a turn takes 56 and
/// 55 (30 edits; 76 from nothing), and 0.1% a little longer; the very same
/// turn again gets to 0.15% in 18 rounds instead of 58. Anything from 20 to 40
/// does as well.
const WARM_AHEAD: u32 = 25;

/// `WARM_AHEAD` for a solve that starts with `board_cards` on the board. On the
/// river the discounts forget less to begin with, and old regrets that stay
/// even longer stand in the way: four bet sizes of a polar river, one from the
/// other, take 260 rounds to 0.05% without it, 520 with it and 500 from nothing.
pub(crate) fn warm_ahead(board_cards: usize) -> u32 {
    if board_cards == 5 {
        0
    } else {
        WARM_AHEAD
    }
}

/// The same for a solve of three players that goes on after its locks changed.
/// Only one from the flop forgets fast at round `WARM_CLOCK` (`Discounts::multiway`).
pub(crate) fn warm_ahead_of_three(board_cards: usize) -> u32 {
    if board_cards == 3 {
        WARM_AHEAD
    } else {
        0
    }
}

/// The least two ranges must have in common (`shared_weight`) for a solve of
/// one to be a start for the other.
const RANGE_REACH: f64 = 2.0 / 3.0;

/// The stack-to-pot ratio of the next solve as a share of this one's. A much
/// shallower tree is solved so fast that the head start costs what it saves.
const DEPTH_REACH: std::ops::RangeInclusive<f64> = 2.0 / 3.0..=2.0;

/// What a restart against a player model keeps of the averages: next to
/// nothing, but a line nobody plays any more still shows how it was played.
pub(crate) const MODEL_KEEP: f32 = 1e-3;

/// What a finished solve leaves for the next one: its tree and its regrets.
pub struct WarmSource {
    spot: Arc<Spot>,
    regrets: [Store; 2],
    sym_dirty: bool,
    /// The discount clock the solve ended on.
    clock: u32,
}

impl WarmSource {
    /// The discount clock the solve ended on.
    pub fn clock(&self) -> u32 {
        self.clock
    }

    /// Bytes of regret data held.
    pub fn bytes(&self) -> u64 {
        self.regrets.iter().map(Store::bytes).sum()
    }
}

/// How much of a new tree a warm start covered.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WarmStats {
    /// Decisions of the new tree that took regrets from the old one.
    pub decisions: usize,
    /// Share of the regret entries the new solve walks that were carried, 0
    /// to 1 (a solve that shares branches between cards alike by suit walks
    /// one card of each group).
    pub share: f64,
}

/// Where one action of a new decision starts from.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Link {
    /// The old action (`NONE`: no counterpart).
    old: u8,
    /// How many new actions start from that old one.
    sharing: u8,
}

impl Link {
    const COLD: Link = Link {
        old: NONE,
        sharing: 0,
    };

    fn to(old: usize) -> Link {
        Link {
            old: old as u8,
            sharing: 1,
        }
    }
}

/// One decision of the new tree and the old decision it starts from.
struct Pair {
    old: u32,
    new: u32,
    /// Where each new action starts from. `None` when the two decisions have
    /// the same actions in the same order.
    links: Option<Box<[Link]>>,
}

const NONE: u8 = u8::MAX;

/// Whether action `i` of `node` puts the actor all-in.
fn is_all_in(tree: &Tree, node: &Node, i: usize) -> bool {
    let child = tree.children[node.children_start as usize + i];
    let p = node.player as usize;
    let put = tree.nodes[child as usize].put[p];
    put - tree.config.starting_pot / 2.0 >= tree.config.effective_stack - 1e-6
}

/// Size of bet or raise `i` of `node`, as a share of the pot it goes into.
fn pot_share(tree: &Tree, node: &Node, i: usize) -> f64 {
    let child = tree.children[node.children_start as usize + i];
    let p = node.player as usize;
    (tree.nodes[child as usize].put[p] - node.put[p]) / (node.put[0] + node.put[1])
}

/// Match the actions of two decisions of the same player: fold with fold,
/// check with check, call with call, all-in with all-in. The other bets or
/// raises go together in order of size when there are as many on both sides.
/// When there are not, each new one starts from the old one nearest in size,
/// and new ones that start from the same old one share its regret.
fn match_actions(old: &Tree, a: &Node, new: &Tree, b: &Node) -> Vec<Link> {
    fn acts<'t>(t: &'t Tree, n: &Node) -> &'t [Action] {
        &t.actions[n.actions_start as usize..n.actions_start as usize + n.num_children as usize]
    }
    let (oa, na) = (acts(old, a), acts(new, b));
    let mut links = vec![Link::COLD; na.len()];
    let passive = |x: &Action, y: &Action| {
        matches!(
            (x, y),
            (Action::Fold, Action::Fold)
                | (Action::Check, Action::Check)
                | (Action::Call(_), Action::Call(_))
        )
    };
    for (j, y) in na.iter().enumerate() {
        if let Some(i) = oa.iter().position(|x| passive(x, y)) {
            links[j] = Link::to(i);
        }
    }
    // bets and raises come last and in size order: the very last is the biggest
    let aggressive = |acts: &[Action]| {
        let first = acts.iter().position(Action::is_aggressive);
        first.unwrap_or(acts.len())..acts.len()
    };
    let (mut old_agg, mut new_agg) = (aggressive(oa), aggressive(na));
    if !old_agg.is_empty() && !new_agg.is_empty() {
        let (i, j) = (oa.len() - 1, na.len() - 1);
        if is_all_in(old, a, i) && is_all_in(new, b, j) {
            links[j] = Link::to(i);
            (old_agg.end, new_agg.end) = (i, j);
        }
    }
    if old_agg.len() == new_agg.len() {
        for (i, j) in old_agg.zip(new_agg) {
            links[j] = Link::to(i);
        }
    } else if !old_agg.is_empty() {
        for j in new_agg.clone() {
            let far = |i: usize| (pot_share(old, a, i) / pot_share(new, b, j)).ln().abs();
            let near = (old_agg.clone()).min_by(|&x, &y| far(x).total_cmp(&far(y)));
            links[j] = Link::to(near.expect("a list with bets"));
        }
        for j in new_agg.clone() {
            let same = |k: &usize| links[*k].old == links[j].old;
            links[j].sharing = new_agg.clone().filter(same).count() as u8;
        }
    }
    links
}

/// Go through a tree from `root`: `step` takes one place, puts the places below
/// it on the list and says what it found. The first lines are walked here, the
/// branches below them on all threads, and the finds always come in one order.
fn walk<P: Send, T: Send>(root: P, step: impl Fn(P, &mut Vec<P>) -> Option<T> + Sync) -> Vec<T> {
    let (mut todo, mut found) = (vec![root], Vec::new());
    while (1..500).contains(&todo.len()) {
        for place in std::mem::take(&mut todo) {
            found.extend(step(place, &mut todo));
        }
    }
    let step = &step;
    found.par_extend(todo.into_par_iter().flat_map_iter(|place| {
        let mut todo = vec![place];
        std::iter::from_fn(move || {
            while let Some(place) = todo.pop() {
                let find = step(place, &mut todo);
                if find.is_some() {
                    return find;
                }
            }
            None
        })
    }));
    found
}

/// Walk the two trees together from their roots and list the decisions that
/// correspond. With `shared` (the new solve's spot, when it solves one card
/// of each group of cards its suit symmetries make alike), only the branches
/// that solve really walks are followed: the others hold nothing until
/// `ensure_symmetric` fills them from their twin.
fn pair_nodes(old: &Tree, new: &Tree, shared: Option<&Spot>) -> Vec<Pair> {
    walk((0u32, 0u32, Dealt::default()), |(o, n, dealt), todo| {
        let (a, b) = (&old.nodes[o as usize], &new.nodes[n as usize]);
        if a.kind != b.kind || a.street != b.street {
            return None;
        }
        match a.kind {
            KIND_CHANCE => {
                let valid = shared.map(|spot| (spot, spot.perms_fixing(&dealt)));
                for card in 0..52u8 {
                    let co = old.children[a.children_start as usize + card as usize];
                    let cn = new.children[b.children_start as usize + card as usize];
                    // a card already on the board has a branch no solve walks
                    if co == SENTINEL || cn == SENTINEL || dealt.contains(card) {
                        continue;
                    }
                    let twin = valid
                        .as_ref()
                        .is_some_and(|(spot, valid)| has_lower_twin(spot, valid, card));
                    if !twin {
                        todo.push((co, cn, dealt.push(card)));
                    }
                }
                None
            }
            KIND_ACTION if a.player == b.player => {
                let links = match_actions(old, a, new, b);
                for (j, link) in links.iter().enumerate() {
                    if link.old != NONE {
                        todo.push((
                            old.children[a.children_start as usize + link.old as usize],
                            new.children[b.children_start as usize + j],
                            dealt,
                        ));
                    }
                }
                let same = a.num_children == b.num_children
                    && links.iter().enumerate().all(|(j, l)| *l == Link::to(j));
                (a.has_data() && b.has_data()).then(|| Pair {
                    old: o,
                    new: n,
                    links: (!same).then(|| links.into_boxed_slice()),
                })
            }
            _ => None,
        }
    })
}

/// Where player `p`'s hands of the `new` spot are in the `old` one
/// (`SENTINEL`: not there), or `None` when both hold the same hands.
fn old_hands(old: &Spot, new: &Spot, p: usize) -> Option<Vec<u32>> {
    let (from, to) = (&old.hands[p], &new.hands[p]);
    let same = from.len() == to.len()
        && from
            .iter()
            .zip(to)
            .all(|(h, g)| (h.c1, h.c2) == (g.c1, g.c2));
    if same {
        return None;
    }
    let at: std::collections::HashMap<(u8, u8), u32> = (from.iter().enumerate())
        .map(|(i, h)| ((h.c1, h.c2), i as u32))
        .collect();
    Some(
        to.iter()
            .map(|h| at.get(&(h.c1, h.c2)).copied().unwrap_or(SENTINEL))
            .collect(),
    )
}

/// `old_hands` in stretches of hands that follow each other in both spots: the
/// place of the first one in the new spot and in the old one, and how many.
fn stretches(old_hands: &[u32]) -> Vec<(usize, usize, usize)> {
    let mut all: Vec<(usize, usize, usize)> = Vec::new();
    for (j, &i) in old_hands.iter().enumerate() {
        match all.last_mut() {
            _ if i == SENTINEL => {}
            Some((to, from, n)) if (*to + *n, *from + *n) == (j, i as usize) => *n += 1,
            _ => all.push((j, i as usize, 1)),
        }
    }
    all
}

/// How much of the wider of two ranges of player `p` both spots hold, 0 to 1
/// (weights counted, so half of a hand is half in common).
fn shared_weight(a: &Spot, b: &Spot, p: usize) -> f64 {
    let sum = |s: &Spot| s.weights[p].iter().map(|&w| w as f64).sum::<f64>();
    let map = old_hands(a, b, p);
    let both: f64 = (b.weights[p].iter().enumerate())
        .map(|(j, &w)| {
            let i = map.as_ref().map_or(j as u32, |m| m[j]);
            if i == SENTINEL {
                0.0
            } else {
                w.min(a.weights[p][i as usize]) as f64
            }
        })
        .sum();
    both / sum(a).max(sum(b))
}

/// Whether a solve leaves `card` to its twin: a suit symmetry in `valid`
/// maps it to a lower card (the solver's own choice of the card it walks).
fn has_lower_twin(spot: &Spot, valid: &[usize], card: u8) -> bool {
    valid
        .iter()
        .any(|&k| permute_card(card, &spot.suit_perms[k]) < card)
}

/// Regret entries of the decisions a solve of `spot` walks: every card that
/// can still come, and with `shared` only the one card solved of each group.
fn walked_entries(spot: &Spot, shared: bool) -> u64 {
    let tree = &spot.tree;
    let nh = [spot.hands[0].len() as u64, spot.hands[1].len() as u64];
    let step = |(n, dealt): (u32, Dealt), todo: &mut Vec<(u32, Dealt)>| -> u64 {
        let node = &tree.nodes[n as usize];
        match node.kind {
            KIND_CHANCE => {
                let valid = if shared {
                    spot.perms_fixing(&dealt)
                } else {
                    Vec::new()
                };
                for card in 0..52u8 {
                    let child = tree.children[node.children_start as usize + card as usize];
                    if child != SENTINEL
                        && !dealt.contains(card)
                        && !has_lower_twin(spot, &valid, card)
                    {
                        todo.push((child, dealt.push(card)));
                    }
                }
                0
            }
            KIND_ACTION => {
                for i in 0..node.num_children as usize {
                    todo.push((tree.children[node.children_start as usize + i], dealt));
                }
                if node.has_data() {
                    node.num_children as u64 * nh[node.player as usize]
                } else {
                    0
                }
            }
            _ => 0,
        }
    };
    let (mut todo, mut top) = (vec![(0u32, Dealt::default())], 0u64);
    while (1..500).contains(&todo.len()) {
        for place in std::mem::take(&mut todo) {
            top += step(place, &mut todo);
        }
    }
    let rest: u64 = todo
        .into_par_iter()
        .map(|place| {
            let (mut stack, mut sum) = (vec![place], 0u64);
            while let Some(p) = stack.pop() {
                sum += step(p, &mut stack);
            }
            sum
        })
        .sum();
    top + rest
}

impl Solver {
    /// Multiply every regret by `k` (> 0). The strategy the regrets stand for
    /// does not change; how fast new rounds can move it does.
    pub fn scale_regrets(&mut self, k: f32) {
        for store in self.regrets.iter_mut() {
            store.scale_by(k);
        }
    }

    /// Multiply the sums behind every average strategy by `k` (> 0): the
    /// averages stay as they are, later rounds outweigh them sooner.
    pub fn scale_averages(&mut self, k: f32) {
        let free = self.free_arenas.as_deref_mut().map(|f| &mut f.strat);
        for store in self.strat.iter_mut().chain(free) {
            store.scale_by(k);
        }
    }

    /// Whether a lock was set, changed or removed since the last solve step
    /// (or a fit was started, which ends in a lock).
    pub fn locks_moved(&self) -> bool {
        self.locks_moved
    }

    /// The change of the locks needs no restart: the solve goes on as it is.
    pub fn accept_locks(&mut self) {
        self.took_in_locks();
    }

    /// What the averages hold answers the locks there are now.
    pub(crate) fn took_in_locks(&mut self) {
        self.locks_moved = false;
        self.solved_with_locks = self.has_locks();
    }

    /// Mark locks as pending a restart (used if a device update refuses them
    /// and the solve falls back to the CPU).
    pub fn mark_locks_moved(&mut self) {
        self.locks_moved = true;
    }

    /// Go on after the locks changed. What the solve learned is a good start
    /// for the new game, but its averages answer the old one and by now hold
    /// `rounds` rounds of it (this solve's own count, or that of the card
    /// solving it), which the new answer would have to outweigh. So the old
    /// answer counts as `WARM_CLOCK` rounds from here on, and the discount
    /// clock goes back to there with it.
    ///
    /// With a player's whole game locked (a player model) only the other one
    /// learns, and he learns his best answer sooner from nothing than from
    /// regrets that speak for an equilibrium: his start again at 0.
    ///
    /// Does nothing to a solve so young that there is nothing to outweigh, or
    /// to one that does not run DCFR.
    pub fn restart_after_locks(&mut self, rounds: u32) {
        if rounds > WARM_CLOCK && self.algo == Algorithm::Dcfr {
            if self.rnr_active().is_some() {
                // the trust dial's two villains restart as `set_trust` does it
                self.restart_averages();
            } else if let Some(villain) = self.read_villain() {
                let kept = Kept {
                    averages: MODEL_KEEP,
                    forgot: Some(1 - villain),
                };
                self.restart(0, kept);
            } else {
                let kept = Kept {
                    averages: WARM_CLOCK as f32 / rounds as f32,
                    forgot: None,
                };
                self.restart(WARM_CLOCK, kept);
                self.regrets_ahead = warm_ahead(self.spot.board.len());
            }
        }
        self.took_in_locks();
    }

    /// Bytes of this solve's regret data: what a warm source of it holds.
    pub fn regret_bytes(&self) -> u64 {
        self.regrets.iter().map(Store::bytes).sum()
    }

    /// Leave this solve's regrets for the next solve to start from. The
    /// solver is used up: call it once everything has been read from it.
    pub fn into_warm_source(self) -> WarmSource {
        WarmSource {
            sym_dirty: self.is_sym_dirty(),
            clock: self.iteration,
            spot: self.spot,
            regrets: self.regrets,
        }
    }

    /// A copy of this solve's regrets for the next solve to start from. The
    /// solver stays as it is. Costs the memory of one more regret arena.
    pub fn warm_source(&self) -> WarmSource {
        WarmSource {
            sym_dirty: self.is_sym_dirty(),
            clock: self.iteration,
            spot: self.spot.clone(),
            regrets: [self.regrets[0].duplicate(), self.regrets[1].duplicate()],
        }
    }

    /// Whether this solve's answer is a better start for a solve of `next`
    /// than nothing is: the same board, at least two thirds of both ranges in
    /// common, a stack at most twice as deep and at least two thirds as deep.
    /// Any bet sizes will do, but a very different range plays every hand
    /// differently and has more to unlearn than to learn.
    pub fn is_near(&self, next: &Spot) -> bool {
        let (a, b) = (&self.spot.config.tree, &next.config.tree);
        let depth = |t: &TreeConfig| t.effective_stack / t.starting_pot;
        self.algo == Algorithm::Dcfr
            && (self.iteration >= WARM_CLOCK || self.carried)
            && self.locks.is_empty()
            && !self.has_fits()
            && self.trust().is_none()
            && self.spot.board == next.board
            && a.icm.is_none()
            && b.icm.is_none()
            && a.side_gains == b.side_gains
            && a.seven_deuce == b.seven_deuce
            && DEPTH_REACH.contains(&(depth(b) / depth(a)))
            && (0..2).all(|p| shared_weight(&self.spot, next, p) >= RANGE_REACH)
    }

    /// Whether this (new, unsolved) solver may start from `from`: the same
    /// board and street, plain DCFR, nothing locked. The bet sizes, the stack
    /// and the ranges may differ (a hand the old solve did not have starts
    /// cold).
    pub fn can_warm_start(&self, from: &WarmSource) -> Result<(), String> {
        if self.iteration != 0 {
            return Err("the solve has already started".into());
        }
        if self.algo != Algorithm::Dcfr || self.has_preds() {
            return Err("warm starts are for plain DCFR solves".into());
        }
        if !self.locks.is_empty() || self.has_fits() || self.trust().is_some() {
            return Err("the solve has locks, a fit or the trust dial set".into());
        }
        if self.spot.board != from.spot.board {
            return Err("the two solves are of different boards".into());
        }
        if from.sym_dirty && self.spot.suit_perms != from.spot.suit_perms {
            return Err("the old solve holds only one card of each group alike by suit".into());
        }
        if self.spot.tree.root_street != from.spot.tree.root_street {
            return Err("the two solves start on different streets".into());
        }
        // the regrets are in the units of the payoffs
        if self.spot.config.tree.icm.is_some() != from.spot.config.tree.icm.is_some() {
            return Err("one solve pays prizes and the other chips".into());
        }
        let side = |t: &TreeConfig| (t.side_gains.clone(), t.seven_deuce);
        if side(&self.spot.config.tree) != side(&from.spot.config.tree) {
            return Err("the side games of the two solves differ".into());
        }
        Ok(())
    }

    /// Start this new solve from the regrets `from` holds, with the discount
    /// clock at `clock` (see the module notes; `WARM_CLOCK` is the tested
    /// value). The solver must be new: see `can_warm_start`.
    pub fn warm_start(&mut self, from: &WarmSource, clock: u32) -> Result<WarmStats, String> {
        let stats = self.carry_regrets(from)?;
        self.begin_at(clock);
        Ok(stats)
    }

    /// The first round of an unsolved solver is about to run: one that holds
    /// another solve's regrets starts its discount clock at `WARM_CLOCK`. Those
    /// regrets are DCFR's, so another algorithm starts from nothing.
    pub fn begin_carried(&mut self) {
        if !self.carried || self.iteration != 0 {
            return;
        }
        if self.algo == Algorithm::Dcfr {
            self.begin_at(WARM_CLOCK);
        } else {
            self.carried = false;
            self.regrets.iter_mut().for_each(Store::clear);
        }
    }

    fn begin_at(&mut self, clock: u32) {
        self.carried = false;
        self.iteration = clock;
        self.regrets_ahead = warm_ahead(self.spot.board.len());
    }

    /// Copy the regrets `from` holds into this new solver, which stays
    /// unsolved (its strategies are still empty) until `begin_carried`.
    pub fn carry_regrets(&mut self, from: &WarmSource) -> Result<WarmStats, String> {
        self.can_warm_start(from)?;
        let (old, new) = (&from.spot.tree, &self.spot.tree);
        // a solve that shares branches between cards alike by suit walks one
        // card of each group: only those branches are filled (the source
        // holds them whether or not it was made whole), and the others stay
        // empty until `ensure_symmetric`, as in any such solve
        let shared = self.use_isomorphism && self.spot.suit_perms.len() > 1;
        let pairs = pair_nodes(old, new, shared.then_some(&*self.spot));
        let nh = [self.spot.hands[0].len(), self.spot.hands[1].len()];
        let old_nh = [from.spot.hands[0].len(), from.spot.hands[1].len()];
        let moved = [0, 1].map(|p| old_hands(&from.spot, &self.spot, p));
        let hands = [0, 1].map(|p| match &moved[p] {
            None => vec![(0, 0, nh[p])],
            Some(old_hands) => stretches(old_hands),
        });
        // regrets are in chips: the same play in a pot twice the size has
        // twice the regret
        let unit = (new.config.starting_pot / old.config.starting_pot) as f32;
        let regrets = &self.regrets;
        let carried: u64 = pairs
            .par_iter()
            .map_init(<(Vec<f32>, Vec<f32>)>::default, |(held, buf), pair| {
                let (a, b) = (&old.nodes[pair.old as usize], &new.nodes[pair.new as usize]);
                let p = b.player as usize;
                let (h, old_h) = (nh[p], old_nh[p]);
                let (src, dst) = (&from.regrets[p], &regrets[p]);
                let n_new = b.num_children as usize * h;
                // SAFETY: every new decision is in at most one pair (a tree
                // walk reaches a node once) and node blocks never overlap, so
                // no two threads write the same range; the source is read only
                // via shared `read_slice`.
                unsafe {
                    if pair.links.is_none() && moved[p].is_none() && unit == 1.0 {
                        match (src, dst) {
                            (Store::F32(s), Store::F32(d)) => d
                                .slice(b.data_offset, n_new)
                                .copy_from_slice(s.read_slice(a.data_offset, n_new)),
                            (Store::I16 { q: sq, scale: ss }, Store::I16 { q: dq, scale: ds }) => {
                                dq.slice(b.data_offset, n_new)
                                    .copy_from_slice(sq.read_slice(a.data_offset, n_new));
                                ds.write_at(pair.new as usize, ss.read_at(pair.old as usize));
                            }
                            _ => {
                                buf.resize(n_new, 0.0);
                                src.read_f32(pair.old, a.data_offset, n_new, buf);
                                dst.write_f32(pair.new, b.data_offset, n_new, buf);
                            }
                        }
                        return n_new as u64;
                    }
                    held.resize(a.num_children as usize * old_h, 0.0);
                    src.read_f32(pair.old, a.data_offset, held.len(), held);
                    buf.clear();
                    buf.resize(n_new, 0.0);
                    let mut kept = 0u64;
                    for (j, row) in buf.chunks_exact_mut(h).enumerate() {
                        let link = pair.links.as_ref().map_or(Link::to(j), |l| l[j]);
                        if link.old == NONE {
                            continue;
                        }
                        let old_row = &held[link.old as usize * old_h..][..old_h];
                        // new actions that start from one old action split
                        // what speaks for it, so that together they are
                        // played as often as it was
                        let share = unit / link.sharing as f32;
                        for &(to, first, n) in &hands[p] {
                            let old = &old_row[first..first + n];
                            for (y, &x) in row[to..to + n].iter_mut().zip(old) {
                                *y = x * if x > 0.0 { share } else { unit };
                            }
                            kept += n as u64;
                        }
                    }
                    dst.write_f32(pair.new, b.data_offset, n_new, buf);
                    kept
                }
            })
            .sum();
        let total = walked_entries(&self.spot, shared).max(1);
        self.carried = true;
        if shared || from.sym_dirty {
            self.mark_sym_dirty();
        }
        Ok(WarmStats {
            decisions: pairs.len(),
            share: carried as f64 / total as f64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        tree::{parse_sizes, StreetSizing, TreeConfig},
        SpotConfig,
    };

    /// A river spot with pot 100 and 100 behind, OOP betting `bet`.
    fn river(bet: &str) -> Spot {
        let sizing = |bet: &str| StreetSizing {
            bet: parse_sizes(bet).unwrap(),
            raise: parse_sizes("100").unwrap(),
            donk: vec![],
        };
        Spot::new(SpotConfig {
            board: "Ks9h5d3c2s".to_string(),
            range_oop: "AA,KK,99,AK,KQ,QJ,JT".to_string(),
            range_ip: "AK,KQ,KJ,QQ,JJ,TT,99".to_string(),
            tree: TreeConfig {
                starting_pot: 100.0,
                effective_stack: 100.0,
                oop: [sizing(""), sizing(""), sizing(bet)],
                ip: [sizing(""), sizing(""), sizing("50")],
                ..Default::default()
            },
        })
        .unwrap()
    }

    /// The root's action map between two river trees (identity when `None`).
    fn root_map(old: &str, new: &str) -> Vec<u8> {
        let (a, b) = (river(old), river(new));
        let pairs = pair_nodes(&a.tree, &b.tree, None);
        let root = pairs.iter().find(|p| p.new == 0).unwrap();
        assert_eq!(root.old, 0);
        match &root.links {
            Some(l) => l.iter().map(|l| l.old).collect(),
            None => (0..b.tree.nodes[0].num_children).collect(),
        }
    }

    #[test]
    fn bets_match_by_size_order_and_all_in_with_all_in() {
        // check, bet 30 <- check, bet 50
        assert_eq!(root_map("50", "30"), vec![0, 1]);
        // bet 90 of a 100 stack is all-in; the old tree's only bet is 50:
        // the one bet of each tree goes together
        assert_eq!(root_map("50", "90"), vec![0, 1]);
        // old: check, 50, all-in; new: check, 30: the small bets go together
        assert_eq!(root_map("50,a", "30"), vec![0, 1]);
        // old: check, 50, all-in; new: check, all-in: all-in with all-in
        assert_eq!(root_map("50,a", "90"), vec![0, 2]);
        // old: check, all-in; new: check, 30, all-in: the 30 starts cold
        assert_eq!(root_map("90", "30,a"), vec![0, NONE, 1]);
        // two sizes each, in order
        assert_eq!(root_map("30,60", "40,70"), vec![0, 1, 2]);
        // more sizes than before, or fewer: each starts from the nearest
        assert_eq!(root_map("50", "30,50,70"), vec![0, 1, 1, 1]);
        assert_eq!(root_map("30,70", "25,35,75"), vec![0, 1, 1, 2]);
        assert_eq!(root_map("20,50,80", "55"), vec![0, 2]);
    }

    #[test]
    fn every_new_decision_is_paired_at_most_once() {
        let (a, b) = (river("50,a"), river("30"));
        let pairs = pair_nodes(&a.tree, &b.tree, None);
        let mut seen = std::collections::HashSet::new();
        for p in &pairs {
            assert!(seen.insert(p.new), "decision {} paired twice", p.new);
            let (x, y) = (&a.tree.nodes[p.old as usize], &b.tree.nodes[p.new as usize]);
            assert_eq!((x.kind, x.player, x.street), (y.kind, y.player, y.street));
        }
        assert!(pairs.len() > 1);
    }

    /// The spot of `river("50,a")` one street earlier, or two, and changed.
    fn earlier(streets: usize, change: impl FnOnce(&mut SpotConfig)) -> Spot {
        let mut config = river("50,a").config;
        config.board.truncate(10 - 2 * streets);
        for side in [&mut config.tree.oop, &mut config.tree.ip] {
            side[0] = side[2].clone();
            side[1] = side[2].clone();
        }
        change(&mut config);
        Spot::new(config).unwrap()
    }

    /// Behind the first few lines the trees are walked by all threads, each a
    /// part of them: together they still find every decision once.
    #[test]
    fn a_tree_goes_with_itself_decision_by_decision() {
        let turn = earlier(1, |c| c.tree.effective_stack = 1000.0);
        for spot in [&turn, &earlier(2, |_| {})] {
            let tree = &spot.tree;
            let pairs = pair_nodes(tree, tree, None);
            assert!(pairs.iter().all(|p| p.old == p.new && p.links.is_none()));
            let mut found: Vec<u32> = pairs.iter().map(|p| p.new).collect();
            found.sort_unstable();
            found.dedup();
            assert_eq!(found.len(), pairs.len());
            assert!(found.len() > 1000, "{} are few", found.len());
            if spot.board.len() == 4 {
                // (behind a flop there are also cards that cannot come twice)
                let nodes = (0..).zip(&tree.nodes);
                let decisions: Vec<u32> = nodes.filter(|n| n.1.has_data()).map(|n| n.0).collect();
                assert_eq!(found, decisions);
            }
            let entries = found.iter().map(|&n| {
                let node = &tree.nodes[n as usize];
                node.num_children as u64 * spot.hands[node.player as usize].len() as u64
            });
            assert_eq!(walked_entries(spot, false), entries.sum::<u64>());
        }
    }

    /// Every regret of an edited spot is the one its hand had for the action it
    /// goes with, in the new chips and shared out, and 0 where there was none.
    #[test]
    fn each_regret_comes_from_its_own_action_and_hand() {
        let old = Arc::new(earlier(1, |_| {}));
        let new = Arc::new(earlier(1, |c| {
            c.range_oop = "AA,QQ,KK,AK,KQ,JT,T9s".into();
            c.range_ip = c.range_ip.replace(",KJ", "");
            c.tree.oop[1].bet = parse_sizes("30,60,a").unwrap();
            c.tree.ip[1].raise = parse_sizes("40,a").unwrap();
            c.tree.ip[2].bet = parse_sizes("a").unwrap();
            (c.tree.starting_pot, c.tree.effective_stack) = (250.0, 300.0);
        }));
        fn all(store: &Store) -> &[f32] {
            match store {
                Store::F32(all) => all.as_slice(),
                _ => panic!("not in full numbers"),
            }
        }
        let mut from = Solver::new(old.clone());
        for store in &mut from.regrets {
            let Store::F32(all) = store else { panic!() };
            for (i, x) in all.as_mut_slice().iter_mut().enumerate() {
                *x = (i as u32).wrapping_mul(2_654_435_761) as i32 as f32;
            }
        }
        let mut to = Solver::new(new.clone());
        let from = from.into_warm_source();
        let stats = to.carry_regrets(&from).unwrap();

        let mut wanted = [0, 1].map(|p| vec![0f32; all(&to.regrets[p]).len()]);
        let mut carried = 0;
        let pairs = pair_nodes(&old.tree, &new.tree, None);
        for pair in &pairs {
            let (a, b) = (
                &old.tree.nodes[pair.old as usize],
                &new.tree.nodes[pair.new as usize],
            );
            let p = b.player as usize;
            for j in 0..b.num_children as usize {
                let link = pair.links.as_ref().map_or(Link::to(j), |l| l[j]);
                for (h, hand) in new.hands[p].iter().enumerate() {
                    let same = |g: &crate::game::HandInfo| (g.c1, g.c2) == (hand.c1, hand.c2);
                    let Some(g) = old.hands[p].iter().position(same) else {
                        continue;
                    };
                    if link.old == NONE {
                        continue;
                    }
                    let at = a.data_offset as usize + link.old as usize * old.hands[p].len() + g;
                    let x = all(&from.regrets[p])[at];
                    let share = if x > 0.0 { link.sharing as f32 } else { 1.0 };
                    wanted[p][b.data_offset as usize + j * new.hands[p].len() + h] =
                        x * (2.5 / share);
                    carried += 1;
                }
            }
        }
        assert!(wanted == [0, 1].map(|p| all(&to.regrets[p]).to_vec()));
        assert_eq!(stats.decisions, pairs.len());
        assert_eq!(
            stats.share,
            carried as f64 / walked_entries(&new, false) as f64
        );
        // (new hands, actions with nothing to start from, actions that share)
        assert!((0.5..1.0).contains(&stats.share), "{stats:?}");
        let links = || pairs.iter().filter_map(|p| p.links.as_deref()).flatten();
        assert!(links().any(|l| l.old == NONE) && links().any(|l| l.sharing > 1));
    }
}
