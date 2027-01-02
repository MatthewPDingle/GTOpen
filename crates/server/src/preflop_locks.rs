//! Direct edits of one preflop decision. A path is only meaningful in the
//! game that rendered it, with the strategies that the player was looking at.
use std::sync::atomic::AtomicU64;
use std::time::{SystemTime, UNIX_EPOCH};

use super::*;
use serde_json::{json, Value};
use solver::preflop::{BucketPolicy, FrequencyLock, PreflopSolver};

#[derive(Clone, Serialize)]
pub(super) struct PfLockState {
    session_id: String,
    pub revision: u64,
    pub locks_moved: bool,
    /// They did not: the game is from a save that was solved with other values.
    old_values: bool,
    pub rnr_active: bool,
    /// A status response can arrive before the list of locks. Confirmation
    /// must cover every lock at the revision that BUILD or LOAD will replace.
    pub lock_count: usize,
    can_undo: bool,
    can_redo: bool,
}

impl Default for PfLockState {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            session_id: format!(
                "{:x}-{}",
                now.as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ),
            revision: 0,
            locks_moved: false,
            old_values: false,
            rnr_active: false,
            lock_count: 0,
            can_undo: false,
            can_redo: false,
        }
    }
}

impl PfLockState {
    /// Whether the play on screen is an old solve, and of what kind.
    pub(super) fn mirror(&mut self, s: &PreflopSolver) {
        self.locks_moved = s.locks_moved();
        // (in hero mode it can be the table's alone, which waits behind the hero's solve)
        self.old_values = self.locks_moved && s.old_values();
    }
}

fn stale_game() -> ApiError {
    (
        StatusCode::CONFLICT,
        "The preflop game changed. Refresh the tree before editing it.".into(),
    )
}

impl PreflopStatus {
    pub(super) fn check_idle(&self, expected: Option<&str>) -> Result<(), ApiError> {
        if self.state == "running" {
            return Err((
                StatusCode::CONFLICT,
                "a solve is running — STOP it or let it finish before changing the table".into(),
            ));
        }
        self.check_edit(expected)
    }

    pub(super) fn check_edit(&self, expected: Option<&str>) -> Result<(), ApiError> {
        if self.writing {
            return Err((
                StatusCode::CONFLICT,
                "The preflop game is being updated. Try again when it finishes.".into(),
            ));
        }
        if expected
            .is_some_and(|e| e != format!("{}.{}", self.locks.session_id, self.locks.revision))
        {
            return Err(stale_game());
        }
        Ok(())
    }
}

/// Reserve this game before waiting for its solver. A solve joins its
/// previous worker under the session mutex, and the worker's exit guard
/// can still need the solver. Never take the session mutex under the solver.
/// Status and STOP remain responsive while an EV fit or a save runs.
pub(super) struct PfWrite {
    solver: Arc<Mutex<PreflopSolver>>,
    pub(super) status: Arc<Mutex<PreflopStatus>>,
    revision: u64,
}

impl PfWrite {
    pub(super) fn begin(state: &AppState, expected: Option<&str>) -> Result<Self, ApiError> {
        let session = lock_unpoisoned(&state.preflop);
        let game = session
            .as_ref()
            .ok_or_else(|| bad_request("no preflop game built yet"))?;
        let mut st = lock_unpoisoned(&game.status);
        st.check_idle(expected)?;
        st.writing = true;
        Ok(Self {
            solver: game.solver.clone(),
            status: game.status.clone(),
            revision: st.locks.revision,
        })
    }

    pub(super) fn solver(&self) -> Result<std::sync::MutexGuard<'_, PreflopSolver>, ApiError> {
        let s = pf_solver_lock(&self.solver);
        // Never mutate if the revision changed while waiting for the solver.
        if lock_unpoisoned(&self.status).locks.revision != self.revision {
            return Err(stale_game());
        }
        Ok(s)
    }

    /// The game was written to `path`. Returns the name of that save.
    pub(super) fn saved(&self, path: &std::path::Path) -> Option<String> {
        let save = PfSave::at(path, self.revision);
        let name = save.as_ref().and_then(|s| s.name(self.revision));
        lock_unpoisoned(&self.status).save = save;
        name
    }
}

impl Drop for PfWrite {
    fn drop(&mut self) {
        lock_unpoisoned(&self.status).writing = false;
    }
}

/// Check twice: before stopping the old game, and again at the actual swap.
/// An edit made while a large tree was building was never confirmed for discard.
pub(super) fn pf_check_replace(
    session: &Option<PreflopSession>,
    expected: Option<&str>,
) -> Result<(), ApiError> {
    match session {
        Some(s) => lock_unpoisoned(&s.status).check_edit(expected),
        None if expected.is_some_and(|e| e != "empty") => Err(stale_game()),
        None => Ok(()),
    }
}

// Older scripts can still send exactly their original requests. The page
// sends this query on every edit, including bodyless Clear, Undo and Redo.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PfExpected {
    pub(super) expected: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PfPointLockRequest {
    path: Vec<usize>,
    policy: Option<BucketPolicy>,
    strategy: Option<Vec<f32>>,
    // Omission means Freeze. A malformed target (including null) must
    // never silently turn a failed frequency edit into a new lock.
    #[serde(default, deserialize_with = "present_target")]
    target: Option<FrequencyLock>,
}

fn present_target<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<FrequencyLock>, D::Error> {
    FrequencyLock::deserialize(d).map(Some)
}

enum Edit {
    Lock(Box<PfPointLockRequest>),
    Unlock(Vec<usize>),
    Clear,
    Step { redo: bool },
}

impl Edit {
    fn apply(self, s: &mut PreflopSolver) -> Result<(bool, Option<Value>), ApiError> {
        match self {
            Self::Lock(req) => {
                let before = s
                    .point_lock(&req.path)
                    .map_err(bad_request)?
                    .map(<[_]>::to_vec);
                match (req.policy, req.strategy, req.target) {
                    (None, None, Some(target)) => s.lock_point_frequencies(&req.path, target),
                    (None, Some(strategy), None) => s.lock_point_strategy(&req.path, strategy),
                    (policy, None, None) => s.lock_point(&req.path, policy),
                    _ => return Err(bad_request("send only one of policy, strategy or target")),
                }
                .map_err(bad_request)?;
                let changed = s.point_lock(&req.path).map_err(bad_request)? != before.as_deref();
                Ok((changed, None))
            }
            Self::Unlock(path) => {
                let removed = s.unlock_point(&path).map_err(bad_request)?;
                Ok((removed, Some(json!(removed))))
            }
            Self::Clear => {
                let removed = s.clear_point_locks();
                Ok((removed > 0, Some(json!(removed))))
            }
            Self::Step { redo } => Ok((s.step_point_locks(redo), None)),
        }
    }
}

async fn edit_locks(
    state: Arc<AppState>,
    guard: PfExpected,
    edit: Edit,
) -> Result<Json<Value>, ApiError> {
    let write = PfWrite::begin(&state, guard.expected.as_deref())?;
    tokio::task::spawn_blocking(move || {
        let mut s = write.solver()?;
        let (changed, removed) = edit.apply(&mut s)?;
        let locks = s.point_locks_view();
        let lock_state = {
            let mut st = lock_unpoisoned(&write.status);
            if changed {
                st.invalidate_accuracy(s.iteration);
                st.refresh_gpu_policy_size(&s);
                st.locks.revision += 1;
                st.locks.mirror(&s);
                st.locks.lock_count = locks.len();
                st.locks.can_undo = s.can_undo_point_lock();
                st.locks.can_redo = s.can_redo_point_lock();
            }
            st.locks.clone()
        };
        let mut reply =
            json!({"ok":true, "changed":changed, "locks":locks, "lock_state":lock_state});
        if let Some(removed) = removed {
            reply["removed"] = removed;
        }
        Ok(Json(reply))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
}

pub(super) async fn pf_lock(
    State(state): State<Arc<AppState>>,
    Query(guard): Query<PfExpected>,
    Json(req): Json<PfPointLockRequest>,
) -> Result<Json<Value>, ApiError> {
    edit_locks(state, guard, Edit::Lock(Box::new(req))).await
}

pub(super) async fn pf_unlock(
    State(state): State<Arc<AppState>>,
    Query(guard): Query<PfExpected>,
    Json(req): Json<PfPathRequest>,
) -> Result<Json<Value>, ApiError> {
    edit_locks(state, guard, Edit::Unlock(req.path)).await
}

pub(super) async fn pf_locks(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let (solver, _, status) = pf_session(&state)?;
    let out = tokio::task::spawn_blocking(move || {
        let s = pf_solver_lock(&solver);
        let locks = s.point_locks_view();
        json!({"locks": locks, "lock_state": lock_unpoisoned(&status).locks})
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(out))
}

pub(super) async fn pf_locks_clear(
    State(state): State<Arc<AppState>>,
    Query(guard): Query<PfExpected>,
) -> Result<Json<Value>, ApiError> {
    edit_locks(state, guard, Edit::Clear).await
}

pub(super) async fn pf_locks_undo(
    State(state): State<Arc<AppState>>,
    Query(guard): Query<PfExpected>,
) -> Result<Json<Value>, ApiError> {
    edit_locks(state, guard, Edit::Step { redo: false }).await
}

pub(super) async fn pf_locks_redo(
    State(state): State<Arc<AppState>>,
    Query(guard): Query<PfExpected>,
) -> Result<Json<Value>, ApiError> {
    edit_locks(state, guard, Edit::Step { redo: true }).await
}
