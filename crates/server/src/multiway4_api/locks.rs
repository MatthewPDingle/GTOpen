//! The solver owns the actual strategies. The session keeps the corresponding
//! public lines and bounded undo/redo entries. A redo after another solve must
//! restore the original frequencies, not freeze the newly solved strategy.

use super::{history as ribbon, lock_unpoisoned, with_game, ApiError, Game, NodeRequest, Status};
use crate::multiway_api::{mw_lock_edit_label, MwLockRequest};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use solver::{
    cards::{card_from_str, card_mask, cards_to_string, combo_to_string, parse_cards},
    multiway4::Mw4Solver,
    query::{HandEdit, HistoryStep, LockMode, PathStep},
    LockHistoryView, LockView, LocksView,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

/// At each public node either an action or a card is legal, never both.
/// Use card indices so different spellings name the same lock.
type Key = Vec<usize>;

fn key(path: &[PathStep]) -> Result<Key, String> {
    path.iter()
        .map(|step| match step {
            PathStep::Action { index } => Ok(*index),
            PathStep::Card { card } => Ok(card_from_str(card)? as usize),
        })
        .collect()
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Label {
    pub path: Vec<PathStep>,
    pub label: String,
    pub kept: bool,
}

struct Point {
    label: Label,
    // Action-major, as in GTO4PF01. Include zero-reach hands so editing
    // an ancestor later cannot change the play that was locked here.
    sigma: Vec<f32>,
}

type Entry = Option<Arc<Point>>;

struct Change {
    key: Key,
    before: Entry,
    after: Entry,
}

struct Edit {
    label: String,
    changes: Vec<Change>,
    bytes: usize,
}

#[derive(Default)]
pub(super) struct LockBook {
    active: BTreeMap<Key, Arc<Point>>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
}

fn line(steps: &[HistoryStep]) -> Vec<String> {
    steps
        .iter()
        .filter_map(|s| {
            s.card
                .clone()
                .or_else(|| s.chosen.map(|i| s.actions[i].label.clone()))
        })
        .collect()
}

fn canonical_board(s: &Mw4Solver) -> String {
    parse_cards(&s.spot().config().board)
        .map(|cards| cards_to_string(&cards))
        .unwrap_or_else(|_| s.spot().config().board.clone())
}

fn description_on(board: &str, steps: &[HistoryStep]) -> String {
    let labels = line(steps);
    if labels.is_empty() {
        format!("{board} root")
    } else {
        format!("{board} {}", labels.join(" > "))
    }
}

fn description(s: &Mw4Solver, steps: &[HistoryStep]) -> String {
    description_on(&canonical_board(s), steps)
}

impl Point {
    fn capture(s: &Mw4Solver, label: Label, actor: usize) -> Result<Self, String> {
        // A best response at a locked decision is the lock itself, including
        // hands not played on this line. Only this one seat needs pricing.
        let v = s.exploit_view(&label.path, actor)?;
        let nh = v.hands.len();
        let mut sigma = vec![0.0; nh * v.actions.len()];
        for (i, h) in v.hands.into_iter().enumerate() {
            for (a, f) in h
                .br_strategy
                .ok_or("missing locked strategy")?
                .into_iter()
                .enumerate()
            {
                sigma[a * nh + i] = f;
            }
        }
        Ok(Self { label, sigma })
    }

    fn restore(&self, s: &mut Mw4Solver) -> Result<(), String> {
        let path = &self.label.path;
        let steps = ribbon(s.spot(), path)?;
        let actor = steps
            .last()
            .and_then(|step| step.player)
            .ok_or("expected a decision")? as usize;
        let hands = &s.spot().hands()[actor];
        let mut blocked = 0;
        for card in steps.iter().filter_map(|h| h.card.as_deref()) {
            blocked |= card_mask(card_from_str(card)?);
        }
        let edits = hands
            .iter()
            .enumerate()
            .filter(|(_, h)| h.mask & blocked == 0)
            .map(|(i, h)| HandEdit {
                combo: combo_to_string(h.c1, h.c2),
                freqs: self.sigma[i..]
                    .iter()
                    .step_by(hands.len())
                    .copied()
                    .collect(),
            })
            .collect();
        s.lock_node(path, LockMode::Hands { edits })
    }

    fn view(&self, s: &Mw4Solver) -> Result<LockView, String> {
        let path = &self.label.path;
        let mut steps = ribbon(s.spot(), path)?;
        let here = steps.pop().ok_or("missing decision")?;
        let player = here.player.ok_or("expected a decision")?;
        let p = player as usize;
        // Only a second decision by the same seat needs the player's own
        // action reach. At a first decision use its root weights directly.
        let reach = if steps.iter().any(|h| h.player == Some(player)) {
            s.exploit_view(path, p)?
                .hands
                .into_iter()
                .map(|h| f64::from(h.reach))
                .collect()
        } else {
            s.spot().reach()[p].to_vec()
        };
        let valid = s.compatible_mass(path, p)?;
        let mut weights: Vec<f64> = reach.iter().zip(valid).map(|(r, v)| r * v).collect();
        let mut total = weights.iter().sum::<f64>();
        if total == 0.0 {
            let mut blocked = 0;
            for card in steps.iter().filter_map(|h| h.card.as_deref()) {
                blocked |= card_mask(card_from_str(card)?);
            }
            weights = s.spot().hands()[p]
                .iter()
                .map(|h| {
                    if h.mask & blocked == 0 {
                        f64::from(h.weight)
                    } else {
                        0.0
                    }
                })
                .collect();
            total = weights.iter().sum();
        }
        let freqs = self
            .sigma
            .chunks_exact(weights.len())
            .map(|row| {
                if total == 0.0 {
                    return 0.0;
                }
                (row.iter()
                    .zip(&weights)
                    .map(|(&v, w)| f64::from(v) * w)
                    .sum::<f64>()
                    / total) as f32
            })
            .collect();
        Ok(LockView {
            path: Some(path.clone()),
            label: self.label.label.clone(),
            line: line(&steps),
            player,
            street: here.street,
            kind: if self.label.kept { "kept" } else { "manual" },
            actions: here.actions.into_iter().map(|a| a.label).collect(),
            freqs,
        })
    }
}

impl LockBook {
    pub(super) fn len(&self) -> usize {
        self.active.len()
    }

    pub(super) fn labels(&self) -> Vec<Label> {
        self.active.values().map(|p| p.label.clone()).collect()
    }

    pub(super) fn from_save(
        s: &Mw4Solver,
        labels: Vec<Label>,
        points: Vec<(Vec<PathStep>, Vec<f32>)>,
    ) -> Result<Self, String> {
        let mut book = Self::default();
        let mut names = BTreeMap::new();
        for l in labels {
            names.insert(key(&l.path)?, l);
        }
        for (path, sigma) in points {
            let k = key(&path)?;
            let label = match names.remove(&k) {
                Some(l) => Label { path, ..l },
                None => Label {
                    label: description(s, &ribbon(s.spot(), &path)?),
                    path,
                    kept: false,
                },
            };
            book.active.insert(k, Arc::new(Point { label, sigma }));
        }
        Ok(book)
    }

    fn history(&self) -> LockHistoryView {
        let labels = |edits: &[Edit]| edits.iter().rev().map(|e| e.label.clone()).collect();
        LockHistoryView {
            undo: labels(&self.undo),
            redo: labels(&self.redo),
            profile_players: vec![],
            locked_nodes: self.len(),
        }
    }

    fn record(&mut self, label: String, changes: Vec<Change>) {
        if changes.is_empty() {
            return;
        }
        let bytes = changes
            .iter()
            .flat_map(|c| [c.before.as_ref(), c.after.as_ref()])
            .flatten()
            .map(|p| {
                p.sigma.len() * 4 + p.label.label.len() + p.label.path.len() * size_of::<PathStep>()
            })
            .sum();
        self.redo.clear();
        self.undo.push(Edit {
            label,
            changes,
            bytes,
        });
        while self.undo.len() > 100 || self.undo.iter().map(|e| e.bytes).sum::<usize>() > 256 << 20
        {
            self.undo.remove(0);
        }
    }

    fn change(&mut self, k: Key, after: Entry) -> Change {
        let before = match &after {
            Some(p) => self.active.insert(k.clone(), p.clone()),
            None => self.active.remove(&k),
        };
        Change {
            key: k,
            before,
            after,
        }
    }

    fn restore(&mut self, s: &mut Mw4Solver, changes: &[Change], undo: bool) -> Result<(), String> {
        for c in changes {
            let (to, from) = if undo {
                (&c.before, &c.after)
            } else {
                (&c.after, &c.before)
            };
            if let Some(point) = to {
                point.restore(s)?;
                self.active.insert(c.key.clone(), point.clone());
            } else if let Some(point) = from {
                s.unlock_node(&point.label.path)?;
                self.active.remove(&c.key);
            }
        }
        Ok(())
    }

    fn apply(&mut self, s: &mut Mw4Solver, req: MwLockRequest) -> Result<usize, String> {
        let steps = ribbon(s.spot(), &req.path)?;
        let who = steps
            .last()
            .and_then(|h| h.player)
            .ok_or("expected a decision")?;
        let board = canonical_board(s);
        let at = if req.label.is_empty() {
            description_on(&board, &steps)
        } else {
            req.label
        };
        let mut changes = vec![];
        // Validate and apply the requested lock before touching any ancestor.
        let mut put = |label: Label, actor: u8, mode: LockMode| -> Result<(), String> {
            let k = key(&label.path)?;
            if label.kept && self.active.contains_key(&k) {
                return Ok(());
            }
            s.lock_node(&label.path, mode)?;
            let after = Arc::new(Point::capture(s, label, actor as usize)?);
            changes.push(self.change(k, Some(after)));
            Ok(())
        };
        put(
            Label {
                path: req.path.clone(),
                label: at.clone(),
                kept: false,
            },
            who,
            req.mode.clone(),
        )?;
        if req.lock_path || req.lock_path_own {
            for (i, h) in steps[..req.path.len()].iter().enumerate() {
                let Some(p) = h.player else { continue };
                if req.lock_path_own && p != who {
                    continue;
                }
                let desc = description_on(&board, &steps[..i]);
                let label = format!("{desc} (frozen on the line to {at})");
                if let Err(e) = put(
                    Label {
                        path: req.path[..i].to_vec(),
                        label,
                        kept: true,
                    },
                    p,
                    LockMode::Freeze,
                ) {
                    self.restore(s, &changes, true)?;
                    return Err(e);
                }
            }
        }
        let frozen = changes.len() - 1;
        self.record(mw_lock_edit_label(&req.mode, &at, frozen), changes);
        Ok(frozen)
    }
}

fn edited(game: &Game, status: &Mutex<Status>) {
    let mut st = lock_unpoisoned(status);
    st.lock_count = game.locks.len();
    st.locks_moved = true;
    st.invalidate_accuracy();
}

pub(super) async fn lock(Json(req): Json<MwLockRequest>) -> Result<Json<Value>, ApiError> {
    with_game(true, move |g, st| {
        let frozen = g.locks.apply(&mut g.solver, req)?;
        edited(g, st);
        Ok(json!({"ok": true, "frozen": frozen, "history": g.locks.history()}))
    })
    .await
}

pub(super) async fn unlock(Json(req): Json<NodeRequest>) -> Result<Json<Value>, ApiError> {
    with_game(true, move |g, st| {
        let removed = g.solver.unlock_node(&req.path)?;
        if removed {
            let change = g.locks.change(key(&req.path)?, None);
            let name = description(&g.solver, &ribbon(g.solver.spot(), &req.path)?);
            g.locks.record(format!("Unlock · {name}"), vec![change]);
            edited(g, st);
        }
        Ok(json!({"ok": true, "removed": removed, "history": g.locks.history()}))
    })
    .await
}

pub(super) async fn clear() -> Result<Json<Value>, ApiError> {
    with_game(true, |g, st| {
        let removed = g.locks.len();
        if removed > 0 {
            let mut changes = Vec::with_capacity(removed);
            for (k, point) in std::mem::take(&mut g.locks.active) {
                g.solver.unlock_node(&point.label.path)?;
                changes.push(Change {
                    key: k,
                    before: Some(point),
                    after: None,
                });
            }
            g.locks.record("Clear all locks".into(), changes);
            edited(g, st);
        }
        Ok(json!({"ok": true, "removed": removed, "history": g.locks.history()}))
    })
    .await
}

pub(super) async fn list() -> Result<Json<Vec<String>>, ApiError> {
    with_game(false, |g, _| {
        Ok(g.locks
            .active
            .values()
            .map(|p| p.label.label.clone())
            .collect())
    })
    .await
}

pub(super) async fn detail() -> Result<Json<LocksView>, ApiError> {
    with_game(false, |g, _| {
        let locks = g
            .locks
            .active
            .values()
            .map(|p| p.view(&g.solver))
            .collect::<Result<_, _>>()?;
        Ok(LocksView {
            locks,
            profile: [0; 2],
        })
    })
    .await
}

pub(super) async fn history() -> Result<Json<LockHistoryView>, ApiError> {
    with_game(false, |g, _| Ok(g.locks.history())).await
}

async fn step(undo: bool) -> Result<Json<Value>, ApiError> {
    with_game(true, move |g, st| {
        let book = &mut g.locks;
        let edit = if undo {
            book.undo.pop()
        } else {
            book.redo.pop()
        };
        let label = if let Some(edit) = edit {
            book.restore(&mut g.solver, &edit.changes, undo)?;
            let label = edit.label.clone();
            if undo {
                book.redo.push(edit);
            } else {
                book.undo.push(edit);
            }
            edited(g, st);
            Some(label)
        } else {
            None
        };
        Ok(json!({"ok": true, "label": label, "history": g.locks.history()}))
    })
    .await
}

pub(super) async fn undo() -> Result<Json<Value>, ApiError> {
    step(true).await
}
pub(super) async fn redo() -> Result<Json<Value>, ApiError> {
    step(false).await
}
