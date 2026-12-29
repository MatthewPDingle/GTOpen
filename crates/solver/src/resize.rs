//! Other bet sizes at one decision: what comes after a decision, built and
//! solved again on its own with other sizes for the player to act there.
//!
//! Both players bring to the decision exactly the ranges they bring in the
//! solve (`Solver::branch_at` reads them), and everything else is the solve's
//! own game: the money already in, stacks, rake, prizes or a side game, and
//! the bet sizes at every later decision. The tree goes on from the middle of
//! the street (`tree::Start`), so amounts, raise limits and EVs are in the
//! units of the whole tree and can be put next to them.
//!
//! What it says is which size does better HERE against a player who answers
//! it well. It is not a solve of the whole game with that size: with it both
//! players would get here with other ranges. So nothing in this module gives
//! an exploitability of the whole game.
//!
//! The solver the branch is read from is only read.

use std::sync::Arc;

pub(crate) mod lines;
use lines::{Locks, Manual, Ranges, MOVED, NOBODY};

use crate::{
    cards::*,
    cfr::{Algorithm, Solver},
    contextual_postflop::BettingHistory,
    game::{Spot, SpotConfig},
    query::{ActionView, NodeView, PathStep, PlayerModel, Walk},
    store::Storage,
    tree::{BetSize, Start, KIND_ACTION},
};

const FITTING: &str = "A \"Least exploitable\" lock is not finished yet. Solve again or cancel it \
                       to compare sizes here.";
const MODEL: &str =
    "This save has model locks but no stats for other sizes. Apply the player model \
                     again and solve once before comparing sizes.";

/// What a decision is worth to both players, in the units of `/api/node`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Worth<const N: usize = 2> {
    /// Average EV of each player's range, counted from giving up the pot.
    pub ev: [f64; N],
    /// How much a perfect opponent could still gain from here on, in chips
    /// (both players' average, as `Solver::exploitability`).
    pub gap: f64,
}

impl<const N: usize> Worth<N> {
    /// From what the decision is worth to a player's range as played and,
    /// `true`, at its best against the other's play.
    pub(crate) fn of(
        mut value: impl FnMut(usize, bool) -> Result<f64, String>,
    ) -> Result<Self, String> {
        let (mut ev, mut gap) = ([0f64; N], 0f64);
        for (p, ev) in ev.iter_mut().enumerate() {
            *ev = value(p, false)?;
            gap += (value(p, true)? - *ev).max(0.0) / N as f64;
        }
        Ok(Worth { ev, gap })
    }
}

/// One decision of a solve, with everything needed to solve on from it.
pub struct Branch {
    config: SpotConfig,
    board: Vec<Card>,
    start: Start,
    ranges: Ranges<2>,
    algo: Algorithm,
    locks: Locks,
    read: Option<Read>,
    /// The decision in the solve's own tree.
    at: Walk,
    /// Who acts there, and the pot.
    pub player: u8,
    pub pot: f64,
}

struct Read {
    model: Arc<PlayerModel>,
    villain: usize,
    trust: Option<f32>,
    history: BettingHistory,
    size: f64,
}

/// A decision solved again with other sizes.
pub struct Resized {
    pub solver: Solver,
    branch: Arc<Branch>,
}

impl Solver {
    /// Read the decision at `path` out of this solve. Refuses, in words for
    /// the user, where the ranges or the play from here on would not be the
    /// solve's own. The solve has to be whole (`ensure_symmetric`).
    pub fn branch_at(&self, path: &[PathStep]) -> Result<Branch, String> {
        let spot = &*self.spot;
        let (canon, perm) = self.canonical_path_with_perm(path);
        let at = self.walk_path(&canon)?;
        let node = &spot.tree.nodes[at.node_idx as usize];
        let no = if node.kind != KIND_ACTION {
            Some(NOBODY)
        } else if self.has_fits() {
            Some(FITTING)
        } else if self.locks_moved() {
            Some(MOVED)
        } else {
            None
        };
        if let Some(no) = no {
            return Err(no.into());
        }
        let start = spot
            .tree
            .start_at(path.iter().map(|s| match s {
                PathStep::Action { index } => Some(*index),
                PathStep::Card { .. } => None,
            }))
            .ok_or("path step does not match node type")?;
        let mut board = spot.board.clone();
        let mut read = self
            .read_villain()
            .map(|villain| {
                let model = self.model.clone().ok_or(MODEL)?;
                Ok::<_, String>(Read {
                    history: BettingHistory::new(model.aggressor, spot.tree.root_street),
                    size: 0.0,
                    villain,
                    trust: self.trust(),
                    model,
                })
            })
            .transpose()?;
        let mut idx = 0;
        for step in path {
            let parent = &spot.tree.nodes[idx as usize];
            let slot = match step {
                PathStep::Action { index } => *index,
                PathStep::Card { card } => {
                    let c = card_from_str(card)?;
                    board.push(c);
                    c as usize
                }
            };
            idx = spot.tree.children[parent.children_start as usize + slot];
            if let Some(r) = &mut read {
                if parent.kind == KIND_ACTION {
                    let actor = parent.player as usize;
                    let action = &spot.tree.actions[parent.actions_start as usize + slot];
                    r.history = r.history.after(actor, action);
                    if action.is_aggressive() {
                        r.size = self.counts_as(parent, spot.tree.nodes[idx as usize].put[actor]);
                    }
                } else {
                    r.history = r.history.next_street();
                    r.size = 0.0;
                }
            }
        }
        let ranges = Ranges::new(
            &spot.hands,
            &at.reach,
            &perm,
            &board,
            self.build_history(path)?,
        )?;
        let a = node.actions_start as usize;
        let (locks, ranges) = Locks::read(
            path,
            &spot.tree.actions[a..a + node.num_children as usize],
            ranges,
            if self.use_isomorphism {
                &spot.suit_perms
            } else {
                &[[0, 1, 2, 3]]
            },
            |p| self.canonical_path_with_perm(p),
            self.locks
                .iter()
                .filter(|&(&i, _)| !self.is_read_lock(i))
                .map(|(&i, sigma)| Manual {
                    path: self.path_to_node(i),
                    player: spot.tree.nodes[i as usize].player as usize,
                    sigma,
                    label: self.lock_labels.get(&i).map_or("", String::as_str),
                }),
        )?;
        Ok(Branch {
            config: SpotConfig {
                board: board.iter().map(|&c| card_to_string(c)).collect(),
                ..spot.config.clone()
            },
            start,
            ranges,
            locks,
            algo: self.algo,
            read,
            player: node.player,
            pot: node.put[0] + node.put[1],
            board,
            at,
        })
    }

    fn value_from_cfv(&self, at: &Walk, p: usize, cfv: &[f32]) -> Result<f64, String> {
        let (own, other) = (&at.reach[p], &at.reach[1 - p]);
        let valid = self.valid_opp_sum(p, other);
        let ev = self.display_ev(at.node_idx, p, other);
        let (mut sum, mut pairs) = (0f64, 0f64);
        for (i, (&r, &v)) in own.iter().zip(&valid).enumerate() {
            // (the bound of `node_view`: a hand nobody can be held beside)
            if r > 0.0 && v > 1e-9 {
                sum += r as f64 * v * ev(cfv[i], i, v);
                pairs += r as f64 * v;
            }
        }
        if pairs <= 0.0 || !sum.is_finite() {
            return Err("The hands that get here cannot be held together.".into());
        }
        Ok(sum / pairs)
    }

    /// What the decision `at` is worth to `p`'s range on average, counted
    /// from giving up there: as played or, with `best`, by the best play
    /// against the other's.
    fn value_at(&self, at: &Walk, p: usize, best: bool) -> Result<f64, String> {
        let other = &at.reach[1 - p];
        let cfv = if best {
            self.traverse_br(at.node_idx, p, other, at.dealt)
        } else {
            self.traverse_avg(at.node_idx, p, other, at.dealt)
        };
        self.value_from_cfv(at, p, &cfv)
    }

    /// Local convergence error of the partial-trust game starting at `at`, in
    /// the same units as `value_at` (matching `rnr_exploitability` at the root
    /// instead of measuring the structural trust-hedge cost against the read).
    fn rnr_gap_at(&self, at: &Walk, r: &crate::rnr::Trust) -> Result<f64, String> {
        let (v, h) = (r.villain, 1 - r.villain);
        let ro = crate::rnr::stacked(&at.reach[v]);
        let mut br_hero = vec![0f32; self.spot.hands[h].len()];
        let mut ev_hero = vec![0f32; self.spot.hands[h].len()];
        self.eval_mix_into(at.node_idx, h, &ro, at.dealt, true, r.trust, &mut br_hero);
        self.eval_mix_into(at.node_idx, h, &ro, at.dealt, false, r.trust, &mut ev_hero);
        let gap_h = (self.value_from_cfv(at, h, &br_hero)?
            - self.value_from_cfv(at, h, &ev_hero)?)
        .max(0.0);
        let oh = &at.reach[h];
        let br_free = self.traverse_br_view(at.node_idx, v, oh, at.dealt, true);
        let ev_free = self.traverse_avg_view(at.node_idx, v, oh, at.dealt, true);
        let br_read = self.traverse_br_view(at.node_idx, v, oh, at.dealt, false);
        let ev_read = self.traverse_avg_view(at.node_idx, v, oh, at.dealt, false);
        let gap_free = (self.value_from_cfv(at, v, &br_free)?
            - self.value_from_cfv(at, v, &ev_free)?)
        .max(0.0);
        let gap_read = (self.value_from_cfv(at, v, &br_read)?
            - self.value_from_cfv(at, v, &ev_read)?)
        .max(0.0);
        let p = r.trust as f64;
        Ok((gap_h + p * gap_read + (1.0 - p) * gap_free) / 2.0)
    }
}

impl Branch {
    /// What the decision is worth as the solve it was read from plays it. On
    /// a wide flop that is as much work as Browse's own request for it, so
    /// it comes in four parts: `part` hands what it is given to `value`, and
    /// can let others at the solver in between.
    pub fn worth(
        &self,
        part: impl FnMut(usize, bool) -> Result<f64, String>,
    ) -> Result<Worth, String> {
        Worth::of(part)
    }

    /// A part of `worth`. `solver`: the one the branch was read from.
    pub fn value(&self, solver: &Solver, p: usize, best: bool) -> Result<f64, String> {
        solver.value_at(&self.at, p, best)
    }

    /// Local convergence error at this decision under partial trust (`trust < 1`).
    pub fn rnr_gap(&self, solver: &Solver, r: &crate::rnr::Trust) -> Result<f64, String> {
        solver.rnr_gap_at(&self.at, r)
    }

    /// Refuses, in words for the user, a size that is no bet or raise here.
    pub fn takes(&self, sizes: &[BetSize]) -> Result<(), String> {
        self.locks.takes(sizes, self.pot, |s| {
            self.start.actions(&self.config.tree, s)
        })
    }

    pub fn has_model(&self) -> bool {
        self.read.is_some()
    }

    /// The arenas, manual locks, and an upper bound for a model's locks
    /// and second villain. The tree itself is counted separately.
    pub fn solve_bytes(&self, spot: &Spot, storage: Storage) -> u64 {
        let bytes = spot.arena_bytes_for(storage);
        let mut total = bytes + self.locks.bytes();
        if self.algo == Algorithm::PcfrPlus {
            total += bytes / 2;
        }
        if let Some(r) = &self.read {
            total += spot.tree.data_size[r.villain] * 4;
            if r.trust.is_some_and(|t| t < 1.0) {
                total += bytes;
            }
        }
        total
    }

    /// Everything after the decision, unsolved, with `sizes` (and no others)
    /// for the player to act there; `None` keeps the solve's own sizes. The
    /// build stops at `max_nodes`.
    pub fn spot(
        &self,
        sizes: Option<&[BetSize]>,
        max_nodes: Option<usize>,
    ) -> Result<Spot, String> {
        if let Some(sizes) = sizes {
            self.takes(sizes)?;
        }
        Spot::from_start(
            self.config.clone(),
            self.board.clone(),
            self.ranges.hands.clone(),
            &self.start,
            sizes,
            max_nodes,
        )
    }

    /// The branch on `spot` (one of `Branch::spot`), ready to be solved.
    pub fn solver(self: &Arc<Self>, spot: Spot, storage: Storage) -> Resized {
        let mut solver = Solver::with_storage(Arc::new(spot), storage);
        solver.algo = self.algo;
        solver.use_isomorphism = self.locks.use_iso(&solver.spot.suit_perms);
        let tree = &solver.spot.tree;
        let menu = tree.actions[..tree.nodes[0].num_children as usize].to_vec();
        self.locks.apply(&menu, |path, sigma, label| {
            if solver.canonical_path(path) == path {
                let idx = solver.walk_path(path).expect("same continuation").node_idx;
                solver.put_lock(idx, sigma, label);
            }
        });
        solver.accept_locks();
        Resized {
            solver,
            branch: self.clone(),
        }
    }
}

impl Resized {
    /// The baseline strategy of a player model is still being learned.
    pub fn preparing_model(&self) -> bool {
        self.branch.has_model() && self.solver.read_villain().is_none()
    }

    /// After solving this menu once, apply the read to its own strategy
    /// and price the new bets with the same rules as Play as model.
    /// Returns true if there is an answer to learn.
    pub fn apply_model(&mut self) -> Result<bool, String> {
        let Some(r) = &self.branch.read else {
            return Ok(false);
        };
        let s = &mut self.solver;
        let summary = s.profile_from(r.villain, &r.model, r.history, r.size)?;
        if summary.locked == 0 {
            return Ok(false);
        }
        s.set_trust(r.trust)?;
        // A change of trust already restarts both villains.
        s.restart_after_locks(s.iteration);
        Ok(true)
    }

    /// How far the play is from the best against it, in chips.
    pub fn gap(&self) -> f64 {
        self.solver.exploitability()
    }

    pub fn worth(&self) -> Result<Worth, String> {
        let at = self.solver.walk_path(&[])?;
        if let Some(r) = self.solver.rnr_active() {
            return Ok(Worth {
                ev: [
                    self.solver.value_at(&at, 0, false)?,
                    self.solver.value_at(&at, 1, false)?,
                ],
                gap: self.solver.rnr_gap_at(&at, &r)?,
            });
        }
        Worth::of(|p, best| self.solver.value_at(&at, p, best))
    }

    /// The first decision's actions and how often the range takes each.
    pub fn plays(&self) -> Result<(Vec<ActionView>, Vec<f64>), String> {
        self.solver.action_shares(&[], &[])
    }

    /// The node `path` leads to from the decision, as `/api/node` gives it
    /// for the whole tree: how often hands get here, their weights and the
    /// line are the whole tree's.
    pub fn view(&self, path: &[PathStep]) -> Result<NodeView, String> {
        let mut v = self.solver.node_view(path)?;
        self.branch.ranges.restore(&mut v.players, &mut v.history);
        Ok(v)
    }
}
