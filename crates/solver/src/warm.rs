//! Warm starts: begin a solve from what a neighbouring solve learned.
//!
//! Two solves of the same board and ranges whose trees differ only in a bet
//! size (the size comparison of `size_sweep`) end close to each other: most
//! hands want the same thing at most decisions. So the second solve need not
//! start from nothing. It takes the first solve's regrets, decision by
//! decision, and goes on from there.
//!
//! Three things make that work:
//!
//! * Only the regrets are carried. The average strategy starts empty, because
//!   an average that held the old game's play would have to be outweighed
//!   before the new answer showed.
//! * The discount clock starts at `WARM_CLOCK`, not at 0. In its first rounds
//!   DCFR cuts what it holds hard (a positive regret keeps half its size
//!   after round 1), which is right for the noise of a cold start and would
//!   throw the carried regrets away here.
//! * The two trees are walked together by action, not by node number, so they
//!   may have different shapes (a bigger bet makes a later raise all-in and
//!   the lines behind it disappear). Where the trees part, the new solve
//!   starts cold.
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
    store::Store,
    tree::{Action, Node, Tree, KIND_ACTION, KIND_CHANCE, SENTINEL},
};

/// Where the discount clock of a warm-started solve begins.
pub const WARM_CLOCK: u32 = 20;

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

/// One decision of the new tree and the old decision it starts from.
struct Pair {
    old: u32,
    new: u32,
    /// `map[new action] = old action` (`NONE`: no counterpart). `None` when
    /// the two decisions have the same actions in the same order.
    map: Option<Box<[u8]>>,
}

const NONE: u8 = u8::MAX;

/// Whether action `i` of `node` puts the actor all-in.
fn is_all_in(tree: &Tree, node: &Node, i: usize) -> bool {
    let child = tree.children[node.children_start as usize + i];
    let p = node.player as usize;
    let put = tree.nodes[child as usize].put[p];
    put - tree.config.starting_pot / 2.0 >= tree.config.effective_stack - 1e-6
}

/// Match the actions of two decisions of the same player: fold with fold,
/// check with check, call with call, all-in with all-in, and the other bets
/// or raises in order of size. Writes `map[new action] = old action`.
fn match_actions(old: &Tree, a: &Node, new: &Tree, b: &Node, map: &mut Vec<u8>) {
    fn acts<'t>(t: &'t Tree, n: &Node) -> &'t [Action] {
        &t.actions[n.actions_start as usize..n.actions_start as usize + n.num_children as usize]
    }
    let (oa, na) = (acts(old, a), acts(new, b));
    map.clear();
    map.resize(na.len(), NONE);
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
            map[j] = i as u8;
        }
    }
    // bets and raises come in size order, so the last one is the biggest
    let mut old_agg = (0..oa.len()).filter(|&i| oa[i].is_aggressive());
    let mut new_agg = (0..na.len()).filter(|&j| na[j].is_aggressive());
    let (old_last, new_last) = (old_agg.clone().next_back(), new_agg.clone().next_back());
    let mut all_in = false;
    if let (Some(i), Some(j)) = (old_last, new_last) {
        if is_all_in(old, a, i) && is_all_in(new, b, j) {
            map[j] = i as u8;
            all_in = true;
        }
    }
    while let (Some(i), Some(j)) = (old_agg.next(), new_agg.next()) {
        if all_in && (Some(i) == old_last || Some(j) == new_last) {
            break;
        }
        map[j] = i as u8;
    }
}

/// Walk the two trees together from their roots and list the decisions that
/// correspond. With `shared` (the new solve's spot, when it solves one card
/// of each group of cards its suit symmetries make alike), only the branches
/// that solve really walks are followed: the others hold nothing until
/// `ensure_symmetric` fills them from their twin.
fn pair_nodes(old: &Tree, new: &Tree, shared: Option<&Spot>) -> Vec<Pair> {
    let mut pairs = Vec::new();
    let mut map = Vec::new();
    let mut todo = vec![(0u32, 0u32, Dealt::default())];
    while let Some((o, n, dealt)) = todo.pop() {
        let (a, b) = (&old.nodes[o as usize], &new.nodes[n as usize]);
        if a.kind != b.kind || a.street != b.street {
            continue;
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
            }
            KIND_ACTION if a.player == b.player => {
                match_actions(old, a, new, b, &mut map);
                for (j, &i) in map.iter().enumerate() {
                    if i != NONE {
                        todo.push((
                            old.children[a.children_start as usize + i as usize],
                            new.children[b.children_start as usize + j],
                            dealt,
                        ));
                    }
                }
                let same = a.num_children == b.num_children
                    && map.iter().enumerate().all(|(j, &i)| i as usize == j);
                pairs.push(Pair {
                    old: o,
                    new: n,
                    map: (!same).then(|| map.clone().into_boxed_slice()),
                });
            }
            _ => {}
        }
    }
    pairs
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
    let mut total = 0;
    let mut todo = vec![(0u32, Dealt::default())];
    while let Some((n, dealt)) = todo.pop() {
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
            }
            KIND_ACTION => {
                total += node.num_children as u64 * nh[node.player as usize];
                for i in 0..node.num_children as usize {
                    todo.push((tree.children[node.children_start as usize + i], dealt));
                }
            }
            _ => {}
        }
    }
    total
}

impl Solver {
    /// Multiply every regret by `k` (> 0). The strategy the regrets stand for
    /// does not change; how fast new rounds can move it does.
    pub fn scale_regrets(&mut self, k: f32) {
        for store in self.regrets.iter_mut() {
            match store {
                Store::F32(b) => b.as_mut_slice().par_iter_mut().for_each(|x| *x *= k),
                Store::I16 { scale, .. } => scale.as_mut_slice().iter_mut().for_each(|x| *x *= k),
                Store::U16 { scale, .. } => scale.as_mut_slice().iter_mut().for_each(|x| *x *= k),
            }
        }
    }

    /// Bytes of this solve's regret data: what a warm source of it holds.
    pub fn regret_bytes(&self) -> u64 {
        self.regrets.iter().map(Store::bytes).sum()
    }

    /// Leave this solve's regrets for the next solve to start from. The
    /// solver is used up: call it once everything has been read from it.
    pub fn into_warm_source(self) -> WarmSource {
        assert!(self.has_arenas(), "a warm source needs host arenas");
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
        assert!(self.has_arenas(), "a warm source needs host arenas");
        WarmSource {
            sym_dirty: self.is_sym_dirty(),
            clock: self.iteration,
            spot: self.spot.clone(),
            regrets: [self.regrets[0].duplicate(), self.regrets[1].duplicate()],
        }
    }

    /// Whether this (new, unsolved) solver may start from `from`: the same
    /// board and the same hands for both players, plain DCFR, nothing locked.
    pub fn can_warm_start(&self, from: &WarmSource) -> Result<(), String> {
        if !self.has_arenas() {
            return Err("the solve keeps no host arenas (Solver::without_arenas)".into());
        }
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
        for p in 0..2 {
            let (x, y) = (&self.spot.hands[p], &from.spot.hands[p]);
            if x.len() != y.len() || x.iter().zip(y).any(|(h, g)| (h.c1, h.c2) != (g.c1, g.c2)) {
                return Err("the two solves are of different ranges".into());
            }
        }
        if self.spot.tree.root_street != from.spot.tree.root_street {
            return Err("the two solves start on different streets".into());
        }
        Ok(())
    }

    /// Start this new solve from the regrets `from` holds, with the discount
    /// clock at `clock` (see the module notes; `WARM_CLOCK` is the tested
    /// value). The solver must be new: see `can_warm_start`.
    pub fn warm_start(&mut self, from: &WarmSource, clock: u32) -> Result<WarmStats, String> {
        self.can_warm_start(from)?;
        let (old, new) = (&from.spot.tree, &self.spot.tree);
        // a solve that shares branches between cards alike by suit walks one
        // card of each group: only those branches are filled (the source
        // holds them whether or not it was made whole), and the others stay
        // empty until `ensure_symmetric`, as in any such solve
        let shared = self.use_isomorphism && self.spot.suit_perms.len() > 1;
        let pairs = pair_nodes(old, new, shared.then_some(&*self.spot));
        let nh = [self.spot.hands[0].len(), self.spot.hands[1].len()];
        let regrets = &self.regrets;
        let carried: u64 = pairs
            .par_iter()
            .map(|pair| {
                let (a, b) = (&old.nodes[pair.old as usize], &new.nodes[pair.new as usize]);
                let p = b.player as usize;
                let h = nh[p];
                let (src, dst) = (&from.regrets[p], &regrets[p]);
                let n_new = b.num_children as usize * h;
                // SAFETY: every new decision is in at most one pair (a tree
                // walk reaches a node once) and node blocks never overlap, so
                // no two threads write the same range; the source is read only.
                unsafe {
                    match &pair.map {
                        None => match (src, dst) {
                            (Store::F32(s), Store::F32(d)) => d
                                .slice(b.data_offset, n_new)
                                .copy_from_slice(s.slice(a.data_offset, n_new)),
                            (Store::I16 { q: sq, scale: ss }, Store::I16 { q: dq, scale: ds }) => {
                                dq.slice(b.data_offset, n_new)
                                    .copy_from_slice(sq.slice(a.data_offset, n_new));
                                ds.write_at(pair.new as usize, ss.read_at(pair.old as usize));
                            }
                            _ => {
                                let mut buf = vec![0f32; n_new];
                                src.read_f32(pair.old, a.data_offset, n_new, &mut buf);
                                dst.write_f32(pair.new, b.data_offset, n_new, &buf);
                            }
                        },
                        Some(map) => {
                            let n_old = a.num_children as usize * h;
                            let mut from_buf = vec![0f32; n_old];
                            src.read_f32(pair.old, a.data_offset, n_old, &mut from_buf);
                            let mut buf = vec![0f32; n_new];
                            let mut kept = 0u64;
                            for (j, &i) in map.iter().enumerate() {
                                if i != NONE {
                                    let i = i as usize;
                                    buf[j * h..(j + 1) * h]
                                        .copy_from_slice(&from_buf[i * h..(i + 1) * h]);
                                    kept += h as u64;
                                }
                            }
                            dst.write_f32(pair.new, b.data_offset, n_new, &buf);
                            return kept;
                        }
                    }
                }
                n_new as u64
            })
            .sum();
        let total = walked_entries(&self.spot, shared).max(1);
        self.iteration = clock;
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
        match &root.map {
            Some(m) => m.to_vec(),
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
}
