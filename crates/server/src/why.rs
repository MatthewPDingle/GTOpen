//! Browse's WHY view: what a bet gains over a check for every hand, split by
//! what the other player holds and how they answer (`solver::reasons`).
//!
//! The split runs the EV traversal once per piece of the other player's
//! range, so on a flop it takes minutes. The work is done in short turns with
//! the solver unlocked in between, so Browse keeps answering while it runs,
//! and `GET /api/why/progress` says how far it is. Only the newest request is
//! worked on: an older one ends as soon as a newer one arrives.

use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, Weak,
};

use axum::{extract::State, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use solver::{query::PathStep, reasons::ReasonsView, Solver};

use crate::{bad_request, lock_unpoisoned, ApiError, AppState};

/// Finished splits kept for a return to the same decision.
const CACHE: usize = 8;

#[derive(Default)]
pub(crate) struct WhyState {
    /// Id of the newest request; a job that is not the newest stops.
    newest: AtomicU64,
    progress: Mutex<WhyProgress>,
    cache: Mutex<Vec<(WhyKey, Arc<ReasonsView>)>>,
}

#[derive(Clone, Copy, Default, Serialize)]
pub(crate) struct WhyProgress {
    running: bool,
    done: usize,
    total: usize,
}

/// What a finished split belongs to: the decision, the two actions, the
/// caller's hand groups and the state of the strategies it was read from.
struct WhyKey {
    solver: Weak<Mutex<Solver>>,
    path: String,
    base: usize,
    target: usize,
    groups: Vec<u16>,
    iteration: u32,
    locks: u64,
}

impl WhyKey {
    fn same(&self, other: &WhyKey) -> bool {
        self.solver.ptr_eq(&other.solver)
            && self.path == other.path
            && self.base == other.base
            && self.target == other.target
            && self.iteration == other.iteration
            && self.locks == other.locks
            && self.groups == other.groups
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WhyRequest {
    path: Vec<PathStep>,
    /// Action index to compare with (a check or a call). Default: the first.
    #[serde(default)]
    base: Option<usize>,
    /// Action index to explain (a bet or a raise). Default: the one used most.
    #[serde(default)]
    target: Option<usize>,
    /// A label per hand of the other player, in the order of that player's
    /// hands in `/api/node`: the reply names which labels each reason comes
    /// from. The page sends its own hand types.
    groups: Vec<u16>,
}

fn conflict(msg: &str) -> ApiError {
    (StatusCode::CONFLICT, msg.to_string())
}

const MOVED: &str = "the strategies changed while this was being worked out";
const SUPERSEDED: &str = "a newer request replaced this one";

pub(crate) async fn why_view(
    state: State<Arc<AppState>>,
    req: Json<WhyRequest>,
) -> Result<axum::response::Response, ApiError> {
    use axum::response::IntoResponse;
    let view = why_split(state, req).await?;
    Ok(Json(&*view).into_response())
}

async fn why_split(
    State(state): State<Arc<AppState>>,
    Json(req): Json<WhyRequest>,
) -> Result<Arc<ReasonsView>, ApiError> {
    let (solver, lock_gen) = crate::session_solver(&state)?;
    if lock_unpoisoned(&state.status).state == "running" {
        return Err(conflict(
            "a solve is running: stop it or let it finish first",
        ));
    }
    let me = state.why.newest.fetch_add(1, Ordering::SeqCst) + 1;
    let app = state.clone();
    tokio::task::spawn_blocking(move || run(&app, me, &solver, &lock_gen, &req))
        .await
        .map_err(|e| bad_request(e.to_string()))?
}

pub(crate) async fn why_progress(State(state): State<Arc<AppState>>) -> Json<WhyProgress> {
    Json(*lock_unpoisoned(&state.why.progress))
}

fn run(
    app: &AppState,
    me: u64,
    solver: &Arc<Mutex<Solver>>,
    lock_gen: &AtomicU64,
    req: &WhyRequest,
) -> Result<Arc<ReasonsView>, ApiError> {
    let newest = || app.why.newest.load(Ordering::SeqCst) == me;
    let set = |p: WhyProgress| {
        if newest() {
            *lock_unpoisoned(&app.why.progress) = p;
        }
    };
    let locks = lock_gen.load(Ordering::Relaxed);
    let (plan, mut acc) = {
        let mut s = lock_unpoisoned(solver);
        // the pieces lean on suit-symmetric strategies, as /api/node does
        s.ensure_symmetric();
        let plan = s
            .reasons_plan(&req.path, req.base, req.target)
            .map_err(bad_request)?;
        let acc = s.reasons_acc(&plan, &req.groups).map_err(bad_request)?;
        (plan, acc)
    };
    let key = WhyKey {
        solver: Arc::downgrade(solver),
        path: serde_json::to_string(&req.path).unwrap_or_default(),
        base: plan.base,
        target: plan.target,
        groups: req.groups.clone(),
        iteration: plan.iteration,
        locks,
    };
    if let Some((_, hit)) = lock_unpoisoned(&app.why.cache)
        .iter()
        .find(|(k, _)| k.same(&key))
    {
        return Ok(hit.clone());
    }

    let total = plan.len();
    set(WhyProgress {
        running: true,
        done: 0,
        total,
    });
    // One turn is about one piece per solver thread, then other requests get in.
    let turn = rayon::current_num_threads().max(1);
    let mut done = 0;
    let result = loop {
        if !newest() {
            return Err(conflict(SUPERSEDED));
        }
        let still_loaded = lock_unpoisoned(&app.session)
            .as_ref()
            .is_some_and(|s| Arc::ptr_eq(&s.solver, solver));
        let s = lock_unpoisoned(solver);
        if !still_loaded
            || s.iteration != plan.iteration
            || lock_gen.load(Ordering::Relaxed) != locks
        {
            drop(s);
            set(WhyProgress::default());
            return Err(conflict(MOVED));
        }
        if done >= total {
            break s.reasons_finish(&plan, &acc);
        }
        let end = (done + turn).min(total);
        s.reasons_step(&plan, done..end, &req.groups, &mut acc);
        drop(s);
        done = end;
        set(WhyProgress {
            running: true,
            done,
            total,
        });
        // a std mutex is not fair: step aside so a waiting Browse request gets it
        std::thread::sleep(std::time::Duration::from_millis(2));
    };
    let result = Arc::new(result);
    let mut cache = lock_unpoisoned(&app.why.cache);
    // splits of spots that are gone, or of strategies that have moved, go first
    cache.retain(|(k, _)| {
        k.solver.strong_count() > 0
            && !(k.solver.ptr_eq(&key.solver)
                && (k.iteration != key.iteration || k.locks != key.locks))
    });
    if cache.len() >= CACHE {
        cache.remove(0);
    }
    cache.push((key, result.clone()));
    drop(cache);
    set(WhyProgress {
        running: false,
        done: total,
        total,
    });
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{install_session, Session, StatusInfo};
    use solver::{Spot, SpotConfig};
    use std::sync::atomic::AtomicBool;

    fn session() -> (Arc<AppState>, Arc<Mutex<Solver>>) {
        let config: SpotConfig = serde_json::from_str(
            r#"{
            "board":"Ks8s4d2c", "range_oop":"QQ-99,AQs,KQs,JTs,T9s,AQo", "range_ip":"AA-TT,AKs,KQs,QJs,76s,AKo",
            "tree":{"starting_pot":20.0,"effective_stack":90.0,
                "oop":[{},{"bet":[{"PotPct":66.0}],"raise":[{"PotPct":60.0}]},{"bet":[{"PotPct":66.0}]}],
                "ip":[{},{"bet":[{"PotPct":50.0}],"raise":[{"PotPct":60.0}]},{"bet":[{"PotPct":66.0}]}]}
        }"#,
        )
        .unwrap();
        let mut solver = Solver::new(Arc::new(Spot::new(config).unwrap()));
        for _ in 0..30 {
            solver.iterate();
        }
        let solver = Arc::new(Mutex::new(solver));
        let state = Arc::new(AppState::default());
        install_session(
            &state,
            Session {
                solver: solver.clone(),
                stop: Arc::new(AtomicBool::new(false)),
                worker: None,
                lock_gen: Arc::new(AtomicU64::new(0)),
            },
            StatusInfo {
                state: "done".into(),
                ..Default::default()
            },
        );
        (state, solver)
    }

    fn request(solver: &Mutex<Solver>, path: Vec<PathStep>) -> WhyRequest {
        let s = lock_unpoisoned(solver);
        let p = s.node_view(&path).unwrap().player.unwrap() as usize;
        WhyRequest {
            path,
            base: None,
            target: None,
            groups: vec![0; s.spot.hands[1 - p].len()],
        }
    }

    #[tokio::test]
    async fn the_split_matches_the_ev_gap_and_a_second_ask_is_remembered() {
        let (state, solver) = session();
        let path = vec![PathStep::Action { index: 0 }];
        let view = why_split(State(state.clone()), Json(request(&solver, path.clone())))
            .await
            .unwrap();
        let node = lock_unpoisoned(&solver).node_view(&path).unwrap();
        // what an action is worth to each hand: with its best reply after it
        // where the range plays the action, its average play where it hardly does
        let worth = |a: usize, solved: bool| -> Vec<Option<f32>> {
            let hands = &node.players[view.player as usize].hands;
            if !solved {
                return hands
                    .iter()
                    .map(|h| h.evs.as_ref().and_then(|e| e[a]))
                    .collect();
            }
            let s = lock_unpoisoned(&solver);
            let p = view.player as usize;
            let walk = s.walk_path(&path).unwrap();
            let n = &s.spot.tree.nodes[walk.node_idx as usize];
            let child = s.spot.tree.children[n.children_start as usize + a];
            let cfv = s.traverse_br(child, p, &walk.reach[1 - p], walk.dealt);
            hands
                .iter()
                .zip(cfv)
                .map(|(h, c)| (h.valid > 1e-9).then(|| c / h.valid + n.put[p] as f32))
                .collect()
        };
        let base = worth(view.base, view.base_solved);
        let target = worth(view.target, view.target_solved);
        let mut seen = 0;
        for (i, h) in view.hands.iter().enumerate() {
            let (Some(gain), Some(parts)) = (h.gain, h.parts) else {
                continue;
            };
            let gap = target[i].unwrap() - base[i].unwrap();
            assert!((gap - gain).abs() < 5e-3, "{}: {gap} vs {gain}", h.combo);
            assert!(
                (parts.iter().sum::<f32>() - gain).abs() < 2e-3,
                "{}",
                h.combo
            );
            seen += 1;
        }
        assert!(seen > 10);
        let p = why_progress(State(state.clone())).await.0;
        assert!(!p.running);
        assert_eq!((p.done, p.total), (view.pieces, view.pieces));
        // the same question again is the very same answer, not a second run
        let again = why_split(State(state.clone()), Json(request(&solver, path.clone())))
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&view, &again));
        // more iterations: the remembered answer is no longer offered
        lock_unpoisoned(&solver).iterate();
        let fresh = why_split(State(state.clone()), Json(request(&solver, path)))
            .await
            .unwrap();
        assert!(!Arc::ptr_eq(&view, &fresh));
        assert_eq!(lock_unpoisoned(&state.why.cache).len(), 1);
    }

    #[tokio::test]
    async fn it_refuses_plainly() {
        let (state, solver) = session();
        // a chance node: nobody acts
        let err = why_split(
            State(state.clone()),
            Json(WhyRequest {
                path: vec![PathStep::Action { index: 0 }, PathStep::Action { index: 0 }],
                base: None,
                target: None,
                groups: vec![],
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        // while a solve runs
        lock_unpoisoned(&state.status).state = "running".into();
        let err = why_split(State(state.clone()), Json(request(&solver, vec![])))
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
        assert!(err.1.contains("solve is running"), "{}", err.1);
        // no spot at all
        let empty = Arc::new(AppState::default());
        let err = why_split(State(empty), Json(request(&solver, vec![])))
            .await
            .unwrap_err();
        assert!(err.1.contains("no spot"), "{}", err.1);
    }

    #[test]
    fn an_older_request_gives_way_and_changed_locks_end_it() {
        let (state, solver) = session();
        let req = request(&solver, vec![]);
        let lock_gen = lock_unpoisoned(&state.session)
            .as_ref()
            .unwrap()
            .lock_gen
            .clone();
        // a newer request has arrived since this one was numbered
        state.why.newest.store(5, Ordering::SeqCst);
        let err = run(&state, 4, &solver, &lock_gen, &req).unwrap_err();
        assert_eq!(err, conflict(SUPERSEDED));
        // the spot was replaced under it
        let other = Arc::new(Mutex::new(Solver::new(
            lock_unpoisoned(&solver).spot.clone(),
        )));
        let err = run(&state, 5, &other, &lock_gen, &req).unwrap_err();
        assert_eq!(err, conflict(MOVED));
        assert!(lock_unpoisoned(&state.why.cache).is_empty());
    }
}
