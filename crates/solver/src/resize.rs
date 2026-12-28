//! Solving on from one decision: what comes after it, built and solved again
//! on its own. With other sizes for the player to act there it says which size
//! does better (`Solver::branch_at`). With the solve's own sizes it gets closer
//! than the solve (`Solver::closer_at`), which has worked little on a line that
//! is hardly ever played.
//!
//! Both players bring to the decision exactly the ranges they bring in the
//! solve, and everything else is the solve's own game: the money already in,
//! stacks, rake, prizes or a side game, and the bet sizes at every later
//! decision. The tree goes on from the middle of the street (`tree::Start`), so
//! amounts, raise limits and EVs are in the units of the whole tree and can be
//! put next to them.
//!
//! What it says holds HERE, for the ranges that get here and against a player
//! who answers it well. It is not a solve of the whole game: with another size
//! both players would get here with other ranges. So nothing in this module
//! gives an exploitability of the whole game.
//!
//! The solver the branch is read from is only read.

use std::{collections::HashMap, sync::Arc};

use crate::{
    cards::*,
    cfr::Solver,
    game::{HandInfo, Spot, SpotConfig},
    query::{ActionView, HistoryStep, NodeView, PathStep, Walk},
    store::Storage,
    tree::{Action, BetSize, Start, KIND_ACTION, KIND_CHANCE, SENTINEL},
};

/// Hands that get to the decision less than this often, against the hand that
/// does most, are left out.
const ARRIVES: f32 = 1e-5;

const NOBODY: &str = "Nobody acts here. Pick a decision in the line above.";
const FITTING: &str = "A \"Least exploitable\" lock is not finished yet. Solve again or cancel it \
                       first.";
const READ: &str = "\"Trust the read\" is below 100%, so the model's play here is mixed with a \
                    better one. Set it to 100% and solve again to solve on from here.";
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

/// A lock at the decision or after it, which a closer solve keeps.
struct Lock {
    /// The steps to it from the decision: an action's index, a card's number.
    steps: Vec<u8>,
    sigma: Vec<f32>,
    label: String,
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
    locks: Vec<Lock>,
    /// With locks, the only suits that may count as alike: those that do in
    /// the solve. Ranges that get here untouched can be alike in two more, once
    /// the turn pairs a card of the flop, and a lock on one river would then be
    /// on its twin too.
    swaps: Option<Vec<[u8; 4]>>,
    /// The decision in the solve's own tree (of like cards on the one that is
    /// solved).
    at: Walk,
    /// Who acts there, and the pot.
    pub player: u8,
    pub pot: f64,
}

/// A decision solved again.
pub struct Resized {
    pub solver: Solver,
    branch: Arc<Branch>,
}

impl Solver {
    /// Read the decision at `path` out of this solve, to give the player to
    /// act other sizes there. Refuses, in words for the user, where the ranges
    /// or the play from here on would not be the solve's own. The solve has to
    /// be whole (`ensure_symmetric`).
    pub fn branch_at(&self, path: &[PathStep]) -> Result<Branch, String> {
        self.branch(path, false, false)
    }

    /// The same, to get closer with the solve's own sizes. Every decision after
    /// this one is still there, so the locks on them come along, and with them
    /// a player model.
    pub fn closer_at(&self, path: &[PathStep]) -> Result<Branch, String> {
        self.branch(path, true, true)
    }

    /// `closer_at` without the locks, which can be as big as the solve: only to
    /// ask what the decision is worth as it is played (`Branch::worth`), never
    /// to be solved.
    pub fn look_at(&self, path: &[PathStep]) -> Result<Branch, String> {
        self.branch(path, true, false)
    }

    fn branch(&self, path: &[PathStep], closer: bool, locks: bool) -> Result<Branch, String> {
        let spot = &*self.spot;
        let walk = self.walk_path(path)?;
        let node = &spot.tree.nodes[walk.node_idx as usize];
        // A lock sits on the branch of its group of like cards that is solved.
        // What the decision is worth is asked there too: a best reply on a twin
        // would find no lock and beat it.
        let at = self.walk_path(&self.canonical_path(path))?;
        let no = if node.kind != KIND_ACTION {
            Some(NOBODY)
        } else if self.has_fits() {
            Some(FITTING)
        } else if closer && self.rnr_active().is_some() {
            Some(READ)
        } else if !closer && self.read_villain().is_some() {
            Some(MODEL)
        } else if !closer && (self.locked_from(walk.node_idx) || self.locked_from(at.node_idx)) {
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
        board.extend(&walk.dealt.cards[..walk.dealt.len as usize]);
        let dead = board.iter().fold(0u64, |m, &c| m | card_mask(c));

        let mut hands: [Vec<HandInfo>; 2] = Default::default();
        let mut scale = [0f32; 2];
        for p in 0..2 {
            let most = walk.reach[p].iter().copied().fold(0f32, f32::max);
            if !(most > 0.0 && most.is_finite()) {
                return Err("No hands get to this decision in the solve.".into());
            }
            scale[p] = most;
            for (h, &r) in spot.hands[p].iter().zip(&walk.reach[p]) {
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
        let locks = match locks {
            true => self.locks_from(path, &hands)?,
            false => Vec::new(),
        };
        let swaps = (!locks.is_empty()).then(|| match self.use_isomorphism {
            true => spot.perms_fixing(&walk.dealt).into_iter(),
            false => vec![0].into_iter(),
        });
        Ok(Branch {
            config: SpotConfig {
                board: board.iter().map(|&c| card_to_string(c)).collect(),
                ..spot.config.clone()
            },
            start,
            locks,
            swaps: swaps.map(|own| own.map(|k| spot.suit_perms[k]).collect()),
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

    /// The locks at the decision at `path` and after it, for the hands that
    /// get there. A lock holds on every branch of its group of like cards but
    /// sits on the one that is solved, so the walk goes down that one:
    /// `suits` turns the cards asked about into its cards.
    fn locks_from(
        &self,
        path: &[PathStep],
        hands: &[Vec<HandInfo>; 2],
    ) -> Result<Vec<Lock>, String> {
        let mut out = Vec::new();
        if self.locks.is_empty() {
            return Ok(out);
        }
        let tree = &self.spot.tree;
        let (canon, suits) = self.canonical_path_with_perm(path);
        let at = self.walk_path(&canon)?;
        // where each combo is among the solve's hands
        let place = [0, 1].map(|p| {
            let mut place = [0usize; 1326];
            for (i, h) in self.spot.hands[p].iter().enumerate() {
                place[combo_index(h.c1, h.c2)] = i;
            }
            place
        });
        let mut todo = vec![(at.node_idx, at.dealt, suits, Vec::new())];
        while let Some((i, dealt, suits, steps)) = todo.pop() {
            let n = &tree.nodes[i as usize];
            let child = |k: u8| tree.children[n.children_start as usize + k as usize];
            let then = |s: u8| steps.iter().copied().chain([s]).collect::<Vec<u8>>();
            if n.kind == KIND_CHANCE {
                for c in 0..52 {
                    let mut suits = suits;
                    let solved = self.canonical_card(c, &dealt, &mut suits);
                    if child(solved) != SENTINEL && !dealt.contains(solved) {
                        todo.push((child(solved), dealt.push(solved), suits, then(c)));
                    }
                }
            } else if n.kind == KIND_ACTION {
                todo.extend((0..n.num_children).map(|a| (child(a), dealt, suits, then(a))));
                let Some(held) = self.locks.get(&i) else {
                    continue;
                };
                let p = n.player as usize;
                let from: Vec<usize> = hands[p]
                    .iter()
                    .map(|h| [h.c1, h.c2].map(|c| permute_card(c, &suits)))
                    .map(|[c1, c2]| place[p][combo_index(c1, c2)])
                    .collect();
                out.push(Lock {
                    steps,
                    sigma: held
                        .chunks_exact(self.spot.hands[p].len())
                        .flat_map(|action| from.iter().map(|&h| action[h]))
                        .collect(),
                    label: self.lock_labels.get(&i).cloned().unwrap_or_default(),
                });
            }
        }
        Ok(out)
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

    /// Memory the solve's locks take up in the branch.
    pub fn lock_bytes(&self) -> u64 {
        self.locks.iter().map(|l| l.sigma.len() as u64 * 4).sum()
    }

    /// Refuses, in words for the user, a size that is no bet or raise here,
    /// and any where the locks came along (`closer_at`).
    pub fn takes(&self, sizes: &[BetSize]) -> Result<(), String> {
        if !self.locks.is_empty() {
            return Err(LOCKED.into());
        }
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
            self.swaps.as_deref(),
            &self.start,
            sizes,
            max_nodes,
        )
    }

    /// The branch on `spot` (one of `Branch::spot`), ready to be solved.
    pub fn solver(self: &Arc<Self>, spot: Spot, storage: Storage) -> Resized {
        let mut solver = Solver::with_storage(Arc::new(spot), storage);
        // with locks the spot has the solve's own sizes: the same steps lead
        // to the same decisions
        for lock in &self.locks {
            let tree = &solver.spot.tree;
            let node = lock.steps.iter().fold(0u32, |n, &s| {
                tree.children[tree.nodes[n as usize].children_start as usize + s as usize]
            });
            solver.put_lock(node, lock.sigma.clone(), lock.label.clone());
        }
        Resized {
            solver,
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
