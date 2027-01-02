//! Undo / redo for node locks, and freezing the line that leads to a lock.
//!
//! Lock edits made from the UI (point locks, unlocks, profile compiles) run
//! inside `Solver::record_lock_edit`, which journals the value every touched
//! node had BEFORE the edit. On commit the journal becomes one history entry
//! holding both sides of each change, so undo restores the old locks
//! exactly. Replaying the old request instead would rebuild the lock from the
//! current solve, which a re-solve may have moved. A failed edit is rolled
//! back, so an edit either lands whole or not at all.
//!
//! History lives with the session only (saves don't carry it) and is bounded
//! by entry count and bytes. Lock mutations outside a recorded edit (report
//! workers, tests) are not journaled; undo checks that every node it restores
//! still holds the value the edit left and refuses (clearing the history)
//! when something else changed it in between.

use std::{collections::HashMap, sync::Arc};

use serde::Serialize;

use crate::{
    cards::card_to_string,
    cfr::Solver,
    query::{LockMode, PathStep, PROFILE_LABEL},
    tree::{KIND_ACTION, KIND_CHANCE, SENTINEL},
};

/// A node's lock state: (sigma, label), or None when unlocked.
pub(crate) type LockValue = Option<(Vec<f32>, String)>;

/// Undo + redo entries kept at most.
pub(crate) const MAX_EDITS: usize = 100;
/// Bytes of lock data history may hold. A whole-tree profile compile on a big
/// tree can exceed this on its own; it then lands without an undo entry and
/// the older entries are dropped (they would no longer replay in order).
pub(crate) const MAX_BYTES: usize = 256 << 20;

/// `M`: the player model that is on, one for each of three players.
pub(crate) struct LockEdit<M> {
    pub(crate) label: String,
    /// (node, before, after), sorted by node.
    pub(crate) changes: Vec<(u32, LockValue, LockValue)>,
    /// Two models can play the old sizes alike and a new size differently.
    pub(crate) models: [M; 2],
    pub(crate) bytes: usize,
}

#[derive(Default)]
pub struct LockHistory<M = Option<Arc<crate::query::PlayerModel>>> {
    pub(crate) undo: Vec<LockEdit<M>>,
    pub(crate) redo: Vec<LockEdit<M>>,
    /// Open edit: each touched node's value before its first change.
    pub(crate) journal: Option<HashMap<u32, LockValue>>,
}

impl<M> LockHistory<M> {
    pub(crate) fn bytes(&self) -> usize {
        self.undo.iter().chain(&self.redo).map(|e| e.bytes).sum()
    }

    pub(crate) fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// Drop the oldest undo entries until both bounds hold.
    pub(crate) fn trim(&mut self) {
        while !self.undo.is_empty()
            && (self.undo.len() + self.redo.len() > MAX_EDITS || self.bytes() > MAX_BYTES)
        {
            self.undo.remove(0);
        }
    }
}

/// What the UI needs to label its undo / redo controls.
#[derive(Debug, Clone, Serialize)]
pub struct LockHistoryView {
    /// Edit labels, most recent first.
    pub undo: Vec<String>,
    /// Undone edits that redo would re-apply, next first.
    pub redo: Vec<String>,
    /// Players (0 = OOP, 1 = IP) whose tree holds profile-generated locks.
    pub profile_players: Vec<usize>,
    /// Locked nodes in total (manual and profile).
    pub locked_nodes: usize,
    /// With two players, whether a lock has changed since the last round: what
    /// the solve shows is from before that. (With more the status says so.)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locks_moved: Option<bool>,
}

/// One locked decision, for the UI's list of locks.
#[derive(Debug, Clone, Serialize)]
pub struct LockView {
    /// Path to the locked node (the branch the solver visits, so a turn or
    /// river card may be the suit-equivalent of the one the user browsed).
    /// None when it could not be traced; the lock is still listed.
    pub path: Option<Vec<PathStep>>,
    /// The label the lock was stored with.
    pub label: String,
    /// The actions taken to get there ("Check", "Bet 4.25 (50%)", a card).
    pub line: Vec<String>,
    /// 0 = OOP, 1 = IP: whose decision it is.
    pub player: u8,
    pub street: u8,
    /// "manual": set by the user. "kept": frozen as solved because it leads
    /// to another lock. "fit": the result of a least-exploitable fit.
    pub kind: &'static str,
    /// Action labels at the node.
    pub actions: Vec<String>,
    /// How often the locked range takes each action, weighted by how often
    /// each hand gets there now (by range weight when no hand does).
    pub freqs: Vec<f32>,
}

/// GET /api/locks/list.
#[derive(Debug, Clone, Serialize)]
pub struct LocksView {
    /// Every lock that is not part of a player profile, in tree order.
    pub locks: Vec<LockView>,
    /// Decisions locked by a player profile, for [OOP, IP].
    pub profile: [usize; 2],
}

pub(crate) fn value_bytes(v: &LockValue) -> usize {
    v.as_ref().map_or(0, |(s, l)| s.len() * 4 + l.len())
}

impl Solver {
    /// Insert or replace a lock. Every lock mutation goes through this or
    /// `take_lock` so an open edit can journal it.
    pub(crate) fn put_lock(&mut self, idx: u32, sigma: Vec<f32>, label: String) {
        self.journal_lock(idx);
        // a hard lock replaces a running fit at the node
        self.fits.remove(&idx);
        self.locks_moved |= self.locks.get(&idx) != Some(&sigma);
        self.locks.insert(idx, sigma);
        self.lock_labels.insert(idx, label);
    }

    /// Remove a lock; true if the node was locked.
    pub(crate) fn take_lock(&mut self, idx: u32) -> bool {
        self.journal_lock(idx);
        self.lock_labels.remove(&idx);
        let was_locked = self.locks.remove(&idx).is_some();
        self.locks_moved |= was_locked;
        was_locked
    }

    fn journal_lock(&mut self, idx: u32) {
        if self
            .lock_history
            .journal
            .as_ref()
            .is_some_and(|j| !j.contains_key(&idx))
        {
            let before = self.lock_value(idx);
            self.lock_history
                .journal
                .as_mut()
                .unwrap()
                .insert(idx, before);
        }
    }

    fn lock_value(&self, idx: u32) -> LockValue {
        self.locks.get(&idx).map(|s| {
            (
                s.clone(),
                self.lock_labels.get(&idx).cloned().unwrap_or_default(),
            )
        })
    }

    /// Whether node `idx` holds `v` right now (compares without cloning).
    fn lock_holds(&self, idx: u32, v: &LockValue) -> bool {
        match v {
            None => !self.locks.contains_key(&idx),
            Some((sigma, label)) => {
                self.locks.get(&idx) == Some(sigma)
                    && self.lock_labels.get(&idx).map_or("", String::as_str) == label
            }
        }
    }

    /// Set a node's lock state directly, bypassing the journal.
    fn restore_lock(&mut self, idx: u32, v: LockValue) {
        self.locks_moved = true;
        match v {
            Some((sigma, label)) => {
                // a hard lock replaces a running fit at the node
                self.fits.remove(&idx);
                self.locks.insert(idx, sigma);
                self.lock_labels.insert(idx, label);
            }
            None => {
                self.locks.remove(&idx);
                self.lock_labels.remove(&idx);
            }
        }
    }

    /// Run `edit` as one undoable lock edit. The closure returns its result
    /// and the label the history shows for it. An edit that changes nothing
    /// adds no entry; one that fails is rolled back. Nested calls fold into
    /// the outer edit.
    pub fn record_lock_edit<R>(
        &mut self,
        edit: impl FnOnce(&mut Solver) -> Result<(R, String), String>,
    ) -> Result<R, String> {
        if self.lock_history.journal.is_some() {
            return edit(self).map(|(r, _)| r);
        }
        self.lock_history.journal = Some(HashMap::new());
        let model = self.model.clone();
        let out = edit(self);
        let journal = self.lock_history.journal.take().unwrap_or_default();
        let (result, label) = match out {
            Ok(x) => x,
            Err(e) => {
                self.model = model;
                if !journal.is_empty() {
                    for (idx, before) in journal {
                        self.restore_lock(idx, before);
                    }
                    self.mark_sym_dirty();
                }
                return Err(e);
            }
        };
        let mut changes: Vec<(u32, LockValue, LockValue)> = journal
            .into_iter()
            .filter(|(idx, before)| !self.lock_holds(*idx, before))
            .map(|(idx, before)| (idx, before, self.lock_value(idx)))
            .collect();
        if changes.is_empty() && model == self.model {
            return Ok(result);
        }
        changes.sort_unstable_by_key(|c| c.0);
        let bytes = label.len()
            + changes
                .iter()
                .map(|(_, b, a)| value_bytes(b) + value_bytes(a))
                .sum::<usize>();
        let h = &mut self.lock_history;
        h.redo.clear();
        if bytes > MAX_BYTES {
            h.undo.clear();
        } else {
            h.undo.push(LockEdit {
                label,
                changes,
                models: [model, self.model.clone()],
                bytes,
            });
            h.trim();
        }
        Ok(result)
    }

    /// Undo the most recent recorded lock edit. Ok(None) when there is
    /// nothing to undo; Ok(Some(label)) names the edit undone.
    pub fn undo_lock_edit(&mut self) -> Result<Option<String>, String> {
        self.step_history(true)
    }

    /// Re-apply the most recently undone lock edit.
    pub fn redo_lock_edit(&mut self) -> Result<Option<String>, String> {
        self.step_history(false)
    }

    fn step_history(&mut self, undo: bool) -> Result<Option<String>, String> {
        let h = &mut self.lock_history;
        let Some(edit) = (if undo { h.undo.pop() } else { h.redo.pop() }) else {
            return Ok(None);
        };
        // the state this step starts from: what the edit left (undo) or
        // what it found (redo)
        let current_ok = edit
            .changes
            .iter()
            .all(|(idx, before, after)| self.lock_holds(*idx, if undo { after } else { before }));
        if !current_ok || self.model != edit.models[usize::from(undo)] {
            self.lock_history.clear();
            return Err("locks changed outside the edit history since this edit; \
                        the history has been cleared"
                .to_string());
        }
        self.model = edit.models[usize::from(!undo)].clone();
        for (idx, before, after) in &edit.changes {
            self.restore_lock(*idx, if undo { before.clone() } else { after.clone() });
        }
        self.mark_sym_dirty();
        let label = edit.label.clone();
        let h = &mut self.lock_history;
        if undo {
            h.redo.push(edit)
        } else {
            h.undo.push(edit)
        }
        Ok(Some(label))
    }

    pub fn lock_history(&self) -> LockHistoryView {
        let mut profile = [false; 2];
        for (idx, label) in &self.lock_labels {
            if label.starts_with(PROFILE_LABEL) {
                profile[self.spot.tree.nodes[*idx as usize].player as usize] = true;
            }
        }
        let h = &self.lock_history;
        LockHistoryView {
            undo: h.undo.iter().rev().map(|e| e.label.clone()).collect(),
            redo: h.redo.iter().rev().map(|e| e.label.clone()).collect(),
            profile_players: (0..2).filter(|&p| profile[p]).collect(),
            locked_nodes: self.locks.len(),
            locks_moved: Some(self.locks_moved),
        }
    }

    /// The path from the root to node `target`. Nodes are numbered parent
    /// first, then each child's whole subtree in turn, so the way down is
    /// always the child with the largest index not above the target.
    pub(crate) fn path_to_node(&self, target: u32) -> Option<Vec<PathStep>> {
        let tree = &self.spot.tree;
        let mut idx = 0u32;
        let mut path = Vec::new();
        while idx != target {
            let node = tree.nodes.get(idx as usize)?;
            let slots = match node.kind {
                KIND_ACTION => node.num_children as usize,
                KIND_CHANCE => 52,
                _ => return None,
            };
            let (slot, child) = (0..slots)
                .map(|k| (k, tree.children[node.children_start as usize + k]))
                .filter(|&(_, c)| c != SENTINEL && c <= target)
                .max_by_key(|&(_, c)| c)?;
            path.push(if node.kind == KIND_ACTION {
                PathStep::Action { index: slot }
            } else {
                PathStep::Card {
                    card: card_to_string(slot as u8),
                }
            });
            idx = child;
        }
        Some(path)
    }

    /// Every lock, described for the UI: where it is, whose decision, and how
    /// often the locked range takes each action. Profile locks can number in
    /// the hundreds, so they are only counted.
    pub fn locks_view(&self) -> LocksView {
        let spot = &*self.spot;
        let mut profile = [0usize; 2];
        let mut idxs: Vec<u32> = Vec::new();
        for &idx in self.locks.keys() {
            let node = &spot.tree.nodes[idx as usize];
            if self
                .lock_labels
                .get(&idx)
                .is_some_and(|l| l.starts_with(PROFILE_LABEL))
            {
                profile[(node.player as usize).min(1)] += 1;
            } else {
                idxs.push(idx);
            }
        }
        idxs.sort_unstable();
        let locks = idxs
            .into_iter()
            .map(|idx| {
                let node = &spot.tree.nodes[idx as usize];
                let p = (node.player as usize).min(1);
                let na = node.num_children as usize;
                let nh = spot.hands[p].len();
                let sigma = &self.locks[&idx];
                let label = self.lock_labels.get(&idx).cloned().unwrap_or_default();
                let path = self.path_to_node(idx);
                let walk = path.as_ref().and_then(|p| self.walk_path(p).ok());
                let mut line = Vec::new();
                if let Some(path) = &path {
                    let mut at = 0u32;
                    for step in path {
                        let n = &spot.tree.nodes[at as usize];
                        let slot = match step {
                            PathStep::Action { index } => {
                                line.push(
                                    self.action_views(at)
                                        .get(*index)
                                        .map(|a| a.label.clone())
                                        .unwrap_or_default(),
                                );
                                *index
                            }
                            PathStep::Card { card } => {
                                line.push(card.clone());
                                crate::cards::card_from_str(card).unwrap_or(0) as usize
                            }
                        };
                        at = spot.tree.children[n.children_start as usize + slot];
                    }
                }
                // weight each hand by how often it gets here; when none does
                // (a line nobody takes), by its weight in the starting range
                let reach = walk.as_ref().map(|w| &w.reach[p]);
                let by_reach =
                    reach.is_some_and(|r| r.iter().map(|&x| x as f64).sum::<f64>() > 1e-9);
                let mut freqs = vec![0f64; na];
                let mut total = 0f64;
                for i in 0..nh {
                    let w = if by_reach {
                        reach.unwrap()[i]
                    } else {
                        spot.weights[p][i]
                    } as f64;
                    total += w;
                    for (a, f) in freqs.iter_mut().enumerate() {
                        *f += w * sigma[a * nh + i] as f64;
                    }
                }
                let kind = if label.contains(" (frozen on the line to ") {
                    "kept"
                } else if label.ends_with(" (least exploitable)") {
                    "fit"
                } else {
                    "manual"
                };
                LockView {
                    path,
                    label,
                    line,
                    player: p as u8,
                    street: node.street,
                    kind,
                    actions: self
                        .action_views(idx)
                        .into_iter()
                        .map(|a| a.label)
                        .collect(),
                    freqs: freqs
                        .iter()
                        .map(|&f| if total > 0.0 { (f / total) as f32 } else { 0.0 })
                        .collect(),
                }
            })
            .collect();
        LocksView { locks, profile }
    }

    /// Remove every lock and running fit. Returns how many locks went. Call
    /// inside `record_lock_edit` to make it one undoable edit.
    pub fn clear_all_locks(&mut self) -> usize {
        let n = self.locks.len();
        self.clear_locks();
        n
    }

    /// Readable description of a path, in the style the UI labels locks
    /// with: the flop, then each action label or dealt card ("Ks7d2c Check >
    /// Bet 3.3 (33%)"); "<flop> root" for the empty path.
    pub fn path_description(&self, path: &[PathStep]) -> Result<String, String> {
        let canon = self.canonical_path(path);
        let board: String = self.spot.board.iter().map(|&c| card_to_string(c)).collect();
        let mut parts = Vec::with_capacity(path.len());
        for (i, step) in path.iter().enumerate() {
            match step {
                PathStep::Card { card } => parts.push(card.clone()),
                PathStep::Action { index } => {
                    let node = self.walk_path(&canon[..i])?.node_idx;
                    let label = self
                        .action_views(node)
                        .get(*index)
                        .map(|a| a.label.clone())
                        .ok_or_else(|| format!("action index {index} out of range"))?;
                    parts.push(label);
                }
            }
        }
        Ok(if parts.is_empty() {
            format!("{board} root")
        } else {
            format!("{board} {}", parts.join(" > "))
        })
    }

    /// Lock the node at `path`; with `freeze_path`, also freeze (lock as
    /// solved) every earlier decision on the line that is not locked yet, so
    /// a re-solve can't shift the play leading up to the lock. Existing locks
    /// on the line are kept. Returns how many earlier decisions were frozen.
    /// Call inside `record_lock_edit` to make it one undoable edit.
    pub fn lock_node_on_line(
        &mut self,
        path: &[PathStep],
        mode: LockMode,
        label: String,
        freeze_path: bool,
    ) -> Result<usize, String> {
        // the target first: a refused lock must not leave frozen ancestors
        // behind when this runs outside a recorded edit
        self.lock_node(path, mode, label.clone())?;
        if !freeze_path {
            return Ok(0);
        }
        self.freeze_line(path, &label)
    }

    /// Freeze (lock as solved) every unlocked decision on the line leading
    /// to `path`, labelled as frozen on the line to `label`. Existing locks
    /// are kept. Returns how many decisions were frozen. Call inside
    /// `record_lock_edit` to make it part of one undoable edit.
    pub fn freeze_line(&mut self, path: &[PathStep], label: &str) -> Result<usize, String> {
        self.freeze_line_of(path, label, None)
    }

    /// Like `freeze_line`, but only the decisions of the player who acts at
    /// `path`: how that player gets to the lock stays as solved, while the
    /// other player's earlier play is left free to answer it.
    pub fn freeze_own_line(&mut self, path: &[PathStep], label: &str) -> Result<usize, String> {
        let walk = self.walk_path(&self.canonical_path(path))?;
        let node = &self.spot.tree.nodes[walk.node_idx as usize];
        if node.kind != KIND_ACTION {
            return Err("only action nodes can be locked".to_string());
        }
        self.freeze_line_of(path, label, Some(node.player))
    }

    fn freeze_line_of(
        &mut self,
        path: &[PathStep],
        label: &str,
        only: Option<u8>,
    ) -> Result<usize, String> {
        let mut frozen = 0;
        for (i, step) in path.iter().enumerate() {
            if !matches!(step, PathStep::Action { .. }) {
                continue;
            }
            let prefix = &path[..i];
            let walk = self.walk_path(&self.canonical_path(prefix))?;
            debug_assert_eq!(
                self.spot.tree.nodes[walk.node_idx as usize].kind,
                KIND_ACTION
            );
            if self.locks.contains_key(&walk.node_idx) {
                continue;
            }
            if only.is_some_and(|p| self.spot.tree.nodes[walk.node_idx as usize].player != p) {
                continue;
            }
            let desc = self.path_description(prefix)?;
            self.lock_node(
                prefix,
                LockMode::Freeze,
                format!("{desc} (frozen on the line to {label})"),
            )?;
            frozen += 1;
        }
        Ok(frozen)
    }
}
