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

use std::{collections::HashMap, sync::Arc};

use crate::{
    cards::*,
    cfr::Solver,
    game::{HandInfo, Spot, SpotConfig},
    query::{ActionView, HistoryStep, NodeView, PathStep, Walk},
    store::Storage,
    tree::{Action, BetSize, Start, KIND_ACTION, SENTINEL},
};

/// Hands that get to the decision less than this often, against the hand that
/// does most, are left out.
const ARRIVES: f32 = 1e-5;

const NOBODY: &str = "Nobody acts here. Pick a decision in the line above.";
const FITTING: &str = "A \"Least exploitable\" lock is not finished yet. Solve again or cancel it \
                       to compare sizes here.";
const MODEL: &str = "A player model is on. It plays at the decisions of this solve only, and \
                     other sizes lead to new ones. Remove the model to compare sizes here.";
const LOCKED: &str = "This decision, or one after it, is locked. With other sizes the lock would \
                      have no place to go, so remove it to compare sizes here.";
const MOVED: &str = "A lock changed after this was solved. Solve again first: both players can \
                     get here with other hands now.";
const NO_BET: &str = "There is no bet or raise to make here: the stacks are in, or the raises for \
                      this street are used up.";
const MULTIPLE: &str = "A size like 3x raises a bet, and nobody has bet here yet. Give percent of \
                        the pot instead, like 75.";

/// What a decision is worth to both players, in the units of `/api/node`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Worth {
    /// Average EV of each player's range, counted from giving up the pot.
    pub ev: [f64; 2],
    /// How much a perfect opponent could still gain from here on, in chips
    /// (both players' average, as `Solver::exploitability`).
    pub gap: f64,
}

impl Worth {
    /// From what the decision is worth to a player's range as played and,
    /// `true`, at its best against the other's play.
    fn of(mut value: impl FnMut(usize, bool) -> Result<f64, String>) -> Result<Worth, String> {
        let (mut ev, mut gap) = ([0f64; 2], 0f64);
        for (p, ev) in ev.iter_mut().enumerate() {
            *ev = value(p, false)?;
            gap += (value(p, true)? - *ev) / 2.0;
        }
        Ok(Worth { ev, gap })
    }
}

/// One decision of a solve, with everything needed to solve on from it.
pub struct Branch {
    config: SpotConfig,
    board: Vec<Card>,
    start: Start,
    hands: [Vec<HandInfo>; 2],
    /// Reach was divided by this, so the ranges solve at a normal size.
    scale: [f32; 2],
    /// Range weight at the root of the whole tree, by combo.
    weights: [HashMap<usize, f32>; 2],
    /// The line's steps up to the decision.
    history: Vec<HistoryStep>,
    /// The decision in the solve's own tree.
    at: Walk,
    /// Who acts there, and the pot.
    pub player: u8,
    pub pot: f64,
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
        let at = self.walk_path(path)?;
        let node = &spot.tree.nodes[at.node_idx as usize];
        // a lock sits on the branch of its group of like cards that is solved
        let canon = self.walk_path(&self.canonical_path(path))?.node_idx;
        let no = if node.kind != KIND_ACTION {
            Some(NOBODY)
        } else if self.has_fits() {
            Some(FITTING)
        } else if self.read_villain().is_some() {
            Some(MODEL)
        } else if self.locked_from(at.node_idx) || self.locked_from(canon) {
            Some(LOCKED)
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
        board.extend(&at.dealt.cards[..at.dealt.len as usize]);
        let dead = board.iter().fold(0u64, |m, &c| m | card_mask(c));

        let mut hands: [Vec<HandInfo>; 2] = Default::default();
        let mut scale = [0f32; 2];
        for p in 0..2 {
            let most = at.reach[p].iter().copied().fold(0f32, f32::max);
            if !(most > 0.0 && most.is_finite()) {
                return Err("No hands get to this decision in the solve.".into());
            }
            scale[p] = most;
            for (h, &r) in spot.hands[p].iter().zip(&at.reach[p]) {
                let weight = r / most;
                if weight > ARRIVES && h.mask & dead == 0 {
                    hands[p].push(HandInfo {
                        weight,
                        ..h.clone()
                    });
                }
            }
        }
        let mut history = self.build_history(path)?;
        history.truncate(path.len());
        Ok(Branch {
            config: SpotConfig {
                board: board.iter().map(|&c| card_to_string(c)).collect(),
                ..spot.config.clone()
            },
            start,
            hands,
            scale,
            weights: [0, 1].map(|p| {
                spot.hands[p]
                    .iter()
                    .map(|h| (combo_index(h.c1, h.c2), h.weight))
                    .collect()
            }),
            history,
            player: node.player,
            pot: node.put[0] + node.put[1],
            board,
            at,
        })
    }

    /// Whether a decision at or below `node_idx` is locked.
    fn locked_from(&self, node_idx: u32) -> bool {
        if self.locks.is_empty() {
            return false;
        }
        let tree = &self.spot.tree;
        let mut todo = vec![node_idx];
        while let Some(i) = todo.pop() {
            if self.locks.contains_key(&i) {
                return true;
            }
            let n = &tree.nodes[i as usize];
            let from = n.children_start as usize;
            todo.extend(
                tree.children[from..from + n.num_children as usize]
                    .iter()
                    .filter(|&&c| c != SENTINEL),
            );
        }
        false
    }

    /// What the decision `at` is worth to `p`'s range on average, counted
    /// from giving up there: as played or, with `best`, by the best play
    /// against the other's.
    fn value_at(&self, at: &Walk, p: usize, best: bool) -> Result<f64, String> {
        let (own, other) = (&at.reach[p], &at.reach[1 - p]);
        let valid = self.valid_opp_sum(p, other);
        let ev = self.display_ev(at.node_idx, p, other);
        let cfv = if best {
            self.traverse_br(at.node_idx, p, other, at.dealt)
        } else {
            self.traverse_avg(at.node_idx, p, other, at.dealt)
        };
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

    /// Refuses, in words for the user, a size that is no bet or raise here.
    pub fn takes(&self, sizes: &[BetSize]) -> Result<(), String> {
        let bets = |size: BetSize| {
            let now = self.start.actions(&self.config.tree, &[size]);
            now.iter().any(Action::is_aggressive)
        };
        if !bets(BetSize::AllIn) {
            return Err(NO_BET.into());
        }
        if !sizes.iter().all(|&s| bets(s)) {
            return Err(MULTIPLE.into());
        }
        Ok(())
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
            self.hands.clone(),
            &self.start,
            sizes,
            max_nodes,
        )
    }

    /// The branch on `spot` (one of `Branch::spot`), ready to be solved.
    pub fn solver(self: &Arc<Self>, spot: Spot, storage: Storage) -> Resized {
        Resized {
            solver: Solver::with_storage(Arc::new(spot), storage),
            branch: self.clone(),
        }
    }
}

impl Resized {
    /// How far the play is from the best against it, in chips.
    pub fn gap(&self) -> f64 {
        self.solver.exploitability()
    }

    pub fn worth(&self) -> Result<Worth, String> {
        let at = self.solver.walk_path(&[])?;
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
        let b = &*self.branch;
        for (p, player) in v.players.iter_mut().enumerate() {
            for h in &mut player.hands {
                h.reach *= b.scale[p];
                h.valid *= b.scale[1 - p];
                if let Some(&w) = b.weights[p].get(&combo_index(h.c1, h.c2)) {
                    h.weight = w;
                }
            }
        }
        let own = std::mem::take(&mut v.history);
        v.history = b.history.iter().cloned().chain(own).collect();
        Ok(v)
    }
}
