//! Compare menus at one three-player decision. The third range stays in
//! the deal after a fold, and a short stack keeps its share of each pot.
//! One or two of the players can have a model, each read from where they
//! stand on the line to the decision.
use std::sync::Arc;

use super::{
    eval::compatible_mass,
    profile::Line,
    query::{self, action_views, build_history, display_ev, walk_for_view, MwNodeView, Walk},
    tree::{St, KIND_ACTION, NP},
    MwSolver, MwSpot, MwSpotConfig,
};
use crate::{
    cards::{card_to_string, Card},
    cfr::Algorithm,
    query::{ActionView, PathStep, PlayerModel},
    resize::{
        lines::{Locks, Manual, Ranges, MOVED, NOBODY},
        Worth,
    },
    store::Storage,
    tree::{Action, BetSize},
};

pub struct MwBranch {
    config: MwSpotConfig,
    board: Vec<Card>,
    start: St,
    ranges: Ranges<NP>,
    locks: Locks,
    /// The models of the players who still decide something from here on.
    reads: Vec<Read>,
    algo: Algorithm,
    at: Walk,
    pub player: u8,
    pub pot: f64,
}

struct Read {
    villain: usize,
    model: Arc<PlayerModel>,
    /// The way to the decision, as this player reads it.
    start: Line,
}

pub struct MwResized {
    pub solver: MwSolver,
    branch: Arc<MwBranch>,
}

impl MwSolver {
    pub fn branch_at(&self, path: &[PathStep]) -> Result<MwBranch, String> {
        let spot = &*self.spot;
        let (canon, perm) = self.canonical_path_with_perm(path);
        let at = walk_for_view(self, &canon)?;
        let node = &spot.tree.nodes[at.idx as usize];
        if node.kind != KIND_ACTION {
            return Err(NOBODY.into());
        }
        if self.locks_moved() {
            return Err(MOVED.into());
        }
        let (history, _, dealt) = build_history(self, path)?;
        let held = self.profile_lock_counts();
        // Who has folded or is all-in decides nothing more: what their model
        // did so far is in the ranges.
        let reads = (0..NP)
            .filter(|&p| held[p] > 0 && self.can_act(node, p))
            .map(|villain| self.read_from(villain, path))
            .collect::<Result<Vec<_>, _>>()?;
        let mut board = spot.board.clone();
        board.extend_from_slice(dealt.as_slice());
        let ranges = Ranges::new(&spot.hands, &at.reach, &perm, &board, history)?;
        let (locks, ranges) = Locks::read(
            path,
            spot.tree.node_actions(node),
            ranges,
            if self.use_isomorphism {
                &spot.suit_perms
            } else {
                &[[0, 1, 2, 3]]
            },
            |p| self.canonical_path_with_perm(p),
            self.locks
                .iter()
                .filter(|&(&i, _)| !self.is_profile_lock(i))
                .map(|(&i, sigma)| Manual {
                    path: self.path_to_node(i),
                    player: spot.tree.nodes[i as usize].player as usize,
                    sigma,
                    label: self.lock_labels.get(&i).map_or("", String::as_str),
                }),
        )?;
        Ok(MwBranch {
            config: MwSpotConfig {
                board: board.iter().map(|&c| card_to_string(c)).collect(),
                ..spot.config.clone()
            },
            start: spot.tree.start_at(path),
            ranges,
            locks,
            reads,
            algo: self.algo,
            board,
            at,
            player: node.player,
            pot: node.put.iter().map(|&x| x as f64).sum(),
        })
    }

    fn read_from(&self, villain: usize, path: &[PathStep]) -> Result<Read, String> {
        let model = self.model_of(villain).ok_or_else(|| {
            format!(
                "This save has model locks for {} but no stats for other sizes. Apply the \
                 player model again and solve once before comparing sizes.",
                self.seat_name(villain)
            )
        })?;
        Ok(Read {
            villain,
            model: model.clone(),
            start: self.line_to(villain, model, path)?,
        })
    }

    fn shares(&self, at: &Walk) -> (Vec<ActionView>, Vec<f64>) {
        let node = &self.spot.tree.nodes[at.idx as usize];
        if node.kind != KIND_ACTION {
            return (vec![], vec![]);
        }
        let r = &at.reach[node.player as usize];
        let all: f64 = r.iter().map(|&x| x as f64).sum();
        let sigma = self.average_strategy(at.idx);
        let freqs = sigma
            .chunks_exact(r.len())
            .map(|row| {
                let takes: f64 = row.iter().zip(r).map(|(&s, &w)| s as f64 * w as f64).sum();
                if all > 0.0 {
                    takes / all
                } else {
                    0.0
                }
            })
            .collect();
        (action_views(self, at.idx), freqs)
    }

    /// The units and blockers of Browse even on a large tree where a
    /// normal node request would skip EVs. With prizes the price of folding
    /// can depend on which two opponents remain and who wins thereafter.
    fn value_at(&self, at: &Walk, p: usize, best: bool) -> Result<f64, String> {
        let spot = &*self.spot;
        let node = &spot.tree.nodes[at.idx as usize];
        if node.live & (1 << p) == 0 {
            return Ok(0.0); // no further choice, zero contribution to the gap
        }
        let rr = at.reach.each_ref().map(Vec::as_slice);
        let mut mass = vec![0.0; rr[p].len()];
        compatible_mass(spot, p, rr, &mut mass);
        let cfv = self.node_values(at.idx, p, rr, at.dealt, best);
        let mut actions = Vec::new();
        if spot.icm.is_some() && node.player as usize == p {
            if let Some(a) = spot
                .tree
                .node_actions(node)
                .iter()
                .position(|a| *a == Action::Fold)
            {
                actions.resize_with(a + 1, Vec::new);
                actions[a] = self.node_values(spot.tree.child(node, a), p, rr, at.dealt, false);
            }
        }
        let ev = display_ev(self, node, at.ev_live, p, &mass, &actions);
        let (mut sum, mut triples) = (0.0, 0.0);
        for (i, &r) in rr[p].iter().enumerate() {
            if let Some(v) = ev(cfv[i], i) {
                let w = r as f64 * mass[i] as f64;
                sum += w * v as f64;
                triples += w;
            }
        }
        if triples <= 0.0 || !sum.is_finite() {
            return Err("The hands that get here cannot be held together.".into());
        }
        Ok(sum / triples)
    }
}

impl MwBranch {
    pub fn worth(
        &self,
        part: impl FnMut(usize, bool) -> Result<f64, String>,
    ) -> Result<Worth<NP>, String> {
        Worth::of(part)
    }

    pub fn value(&self, solver: &MwSolver, p: usize, best: bool) -> Result<f64, String> {
        solver.value_at(&self.at, p, best)
    }

    pub fn plays(&self, solver: &MwSolver) -> (Vec<ActionView>, Vec<f64>) {
        solver.shares(&self.at)
    }

    pub fn takes(&self, sizes: &[BetSize]) -> Result<(), String> {
        self.locks.takes(sizes, self.pot, |s| {
            self.start.actions(&self.config.tree, s)
        })
    }

    pub fn spot(
        &self,
        sizes: Option<&[BetSize]>,
        max_nodes: Option<usize>,
    ) -> Result<MwSpot, String> {
        if let Some(sizes) = sizes {
            self.takes(sizes)?;
        }
        MwSpot::from_start(
            self.config.clone(),
            self.board.clone(),
            self.ranges.hands.clone(),
            &self.start,
            sizes,
            max_nodes,
        )
    }

    pub fn has_model(&self) -> bool {
        !self.reads.is_empty()
    }

    /// The arenas, manual locks, and an upper bound for the locks of each
    /// model. The tree itself is counted separately.
    pub fn solve_bytes(&self, spot: &MwSpot, storage: Storage) -> u64 {
        let bytes = spot.arena_bytes(storage);
        let mut total = bytes + self.locks.bytes();
        if self.algo == Algorithm::PcfrPlus {
            total += bytes / 2;
        }
        for r in &self.reads {
            total += spot.tree.data_size[r.villain] * 4;
        }
        total
    }

    pub fn solver(self: &Arc<Self>, spot: MwSpot, storage: Storage) -> MwResized {
        let mut solver = MwSolver::new(Arc::new(spot), storage);
        solver.algo = self.algo;
        solver.use_isomorphism = self.locks.use_iso(&solver.spot.suit_perms);
        let tree = &solver.spot.tree;
        let menu = tree.node_actions(&tree.nodes[0]).to_vec();
        self.locks.apply(&menu, |path, sigma, label| {
            if solver.canonical_path(path) == path {
                let idx = walk_for_view(&solver, path).expect("same continuation").idx;
                solver.put_lock(idx, sigma, label);
            }
        });
        solver.accept_locks();
        MwResized {
            solver,
            branch: self.clone(),
        }
    }
}

impl MwResized {
    /// The play that the models read is still being learned.
    pub fn preparing_model(&self) -> bool {
        self.branch.has_model() && self.solver.profile_lock_counts() == [0; NP]
    }

    /// After solving this menu once, put every model on its own play here
    /// and price the new bets with the same rules as Play as model.
    /// Returns true if there is an answer to learn.
    pub fn apply_model(&mut self) -> Result<bool, String> {
        let s = &mut self.solver;
        let mut locked = 0;
        for r in &self.branch.reads {
            locked += s.profile_from(r.villain, &r.model, r.start)?.locked;
        }
        if locked == 0 {
            return Ok(false);
        }
        s.restart_after_locks(s.iteration);
        Ok(true)
    }

    pub fn worth(&self) -> Result<Worth<NP>, String> {
        let at = walk_for_view(&self.solver, &[])?;
        Worth::of(|p, best| self.solver.value_at(&at, p, best))
    }

    pub fn plays(&self) -> Result<(Vec<ActionView>, Vec<f64>), String> {
        Ok(self.solver.shares(&walk_for_view(&self.solver, &[])?))
    }

    pub fn view(&self, path: &[PathStep]) -> Result<MwNodeView, String> {
        let mut v = query::node_view(&self.solver, path)?;
        self.branch.ranges.restore(&mut v.players, &mut v.history);
        Ok(v)
    }
}
