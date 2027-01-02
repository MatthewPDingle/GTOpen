//! Heads-up Browse refinement. The session owns exactly one worker and stop
//! flag, shared with the main solve. Replacement therefore cancels and joins
//! either kind before dropping its undo and installing another spot.

use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, Weak,
    },
    time::{Duration, Instant},
};

use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use solver::{
    subgame::{Engine, Look, Measurement, Subgame, Undo},
    without_locks::KeepsPlay,
    PathStep, Solver,
};

use crate::{
    bad_request, browse_lock, keep_play, lock_unpoisoned, mem_cap_beside_mb, mem_cap_is_manual,
    panic_msg, resize, session_solver, share, why, ApiError, AppState, HistoryPoint, StatusInfo,
    TrustSweep,
};

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/subgame/solve", post(solve))
        .route("/api/subgame/look", post(look))
        .route("/api/subgame/status", get(status))
        .route("/api/subgame/stop", post(stop))
        .route("/api/subgame/undo", post(undo))
}

#[derive(Default, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    #[default]
    Idle,
    Running,
    Done,
    Stopped,
}

#[derive(Clone, Default, Serialize)]
struct Info {
    state: Phase,
    path: Vec<PathStep>,
    label: String,
    pot: f64,
    suit_twins: usize,
    before_pct: Option<f64>,
    subtree_exploit_pct: Option<f64>,
    iteration: u32,
    max_iterations: u32,
    target_exploit_pct: f64,
    engine: &'static str,
    elapsed_secs: f64,
    applied: bool,
    can_undo: bool,
    undo_label: String,
    error: String,
}

impl Info {
    fn update(&mut self, m: Measurement) {
        self.iteration = m.iteration;
        self.before_pct = Some(m.before_pct);
        self.subtree_exploit_pct = Some(m.subtree_exploit_pct);
        self.engine = m.engine;
    }
}

struct Previous {
    blocks: Undo,
    label: String,
    exploit_chips: f64,
    exploit_pct: f64,
    shown_pct: Option<f64>,
    history: Vec<HistoryPoint>,
    readout: Option<solver::rnr::TrustReadout>,
    sweep: Option<TrustSweep>,
}

#[derive(Clone, Default)]
pub(super) struct Job {
    info: Info,
    owner: Weak<Mutex<Solver>>,
    started: Option<Instant>,
    // GET /status clones the readout. Never duplicate the arena snapshot.
    undo: Arc<Mutex<Option<Previous>>>,
}

impl Job {
    fn view(&self) -> Info {
        let mut info = self.info.clone();
        if let Some(t) = self.started {
            info.elapsed_secs = t.elapsed().as_secs_f64();
        } else if let Some(u) = lock_unpoisoned(&self.undo).as_ref() {
            info.can_undo = true;
            info.undo_label.clone_from(&u.label);
        }
        info
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    path: Vec<PathStep>,
    #[serde(default = "rounds")]
    max_iterations: u32,
    #[serde(default = "target")]
    target_exploit_pct: f64,
    #[serde(default)]
    engine: Choice,
}

fn rounds() -> u32 {
    500
}
fn target() -> f64 {
    0.05
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Choice {
    #[default]
    Auto,
    Cpu,
    Gpu,
}

fn busy() -> ApiError {
    (
        StatusCode::CONFLICT,
        "a solve is running; stop it or let it finish first".into(),
    )
}

/// A change of the locks that is done, and the spot it was done to.
#[must_use]
pub(super) struct Edited<T> {
    value: T,
    spot: Arc<AtomicU64>,
}

impl<T> Edited<T> {
    /// Put it into the status. The change may have waited for the solver, which
    /// SAVE has until its file is written. If another spot was opened meanwhile,
    /// the status is that one's: then it stays as it is, and the page is told.
    pub(super) fn tell(
        self,
        state: &AppState,
        show: impl FnOnce(&mut StatusInfo, &T),
    ) -> Result<T, ApiError> {
        let open = lock_unpoisoned(&state.session);
        open.as_ref()
            .filter(|s| Arc::ptr_eq(&s.lock_gen, &self.spot))
            .ok_or_else(|| why::conflict(why::OTHER_SPOT))?;
        show(&mut lock_unpoisoned(&state.status), &self.value);
        Ok(self.value)
    }
}

/// Serialize every lock, profile, fit and trust edit with extraction and
/// publication. Check after taking the solver, even for an HTTP request that
/// arrived before the worker started. Do not hold a session lock in an edit.
pub(super) async fn edit<T: Send + 'static>(
    state: &Arc<AppState>,
    change: impl FnOnce(&mut Solver) -> Result<T, String> + Send + 'static,
) -> Result<Edited<T>, ApiError> {
    edit_if_changed(state, move |s| change(s).map(|value| (value, true))).await
}

/// Stepping an empty lock history succeeds without changing any strategies.
/// A no-op keeps the previous refinement and the lock generation intact.
pub(super) async fn edit_if_changed<T: Send + 'static>(
    state: &Arc<AppState>,
    change: impl FnOnce(&mut Solver) -> Result<(T, bool), String> + Send + 'static,
) -> Result<Edited<T>, ApiError> {
    let (solver, spot) = session_solver(state)?;
    let app = state.clone();
    tokio::task::spawn_blocking(move || {
        let mut s = browse_lock(&solver);
        if lock_unpoisoned(&app.status).refining {
            return Err(busy());
        }
        let (value, changed) = change(&mut s).map_err(bad_request)?;
        if !changed {
            return Ok(Edited { value, spot });
        }
        let mut st = lock_unpoisoned(&app.status);
        let job = &mut st.subgame;
        if job.owner.ptr_eq(&Arc::downgrade(&solver)) {
            *job = Job::default();
        }
        drop(st);
        // Release `solver` before `note_lock_edit` locks `app.session` to keep
        // the server's canonical `session -> solver -> status -> resize` order.
        drop(s);
        crate::note_lock_edit(&app, &spot);
        Ok(Edited { value, spot })
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
}

async fn status(State(app): State<Arc<AppState>>) -> Json<Info> {
    Json(lock_unpoisoned(&app.status).subgame.view())
}

/// An action the range takes less often than this has leftovers behind it, not
/// a range. Measured by gag0712 (pull request 541) on a flop and a turn: of the
/// actions under 1% three in 32 were still taken about as often in a solve that
/// goes on from there, of those from 2 to 5% 22 in 26.
const LEFTOVERS: f32 = 0.01;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LookRequest {
    path: Vec<PathStep>,
}

/// What Browse says of a point before anybody presses SOLVE there.
#[derive(Default, Serialize)]
struct Seen {
    /// How far the play from here on is from perfect, % of the pot here. None
    /// beside other work, and where SOLVE would refuse (it says why).
    pct: Option<f64>,
    /// Said where the hands that get here are leftovers.
    hands: String,
    /// How the solve stood (`state` of `/api/node`).
    state: Option<String>,
}

/// Asked for by the page itself, so it makes way for everything else, and it
/// ends when the page hangs up: that drops this future.
async fn look(
    State(app): State<Arc<AppState>>,
    Json(req): Json<LookRequest>,
) -> Result<Json<Seen>, ApiError> {
    struct HungUp(Arc<AtomicBool>);
    impl Drop for HungUp {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let (solver, _) = session_solver(&app)?;
    let state = resize::standing(&app);
    let gone = Arc::new(AtomicBool::new(false));
    let _hung_up = HungUp(gone.clone());
    tokio::task::spawn_blocking(move || {
        let going = || {
            !gone.load(Ordering::Relaxed) && !share::busy(&app) && resize::standing(&app) == state
        };
        if state.is_none() || !going() {
            return Ok(Json(Seen::default()));
        }
        let (look, hands) = {
            let s = browse_lock(&solver);
            let Ok(look) = Look::new(&s, &req.path) else {
                return Ok(Json(Seen::default()));
            };
            let rare = s.step_under(&req.path, LEFTOVERS, false);
            let hands = rare.map_err(bad_request)?;
            (look, hands.map(|rare| why::leftover_hands(&s, &rare)))
        };
        let mut pct = 0.0;
        for part in look.parts() {
            // a std mutex is not fair: step aside so a waiting Browse request gets it
            std::thread::sleep(Duration::from_millis(2));
            if !going() {
                return Ok(Json(Seen::default()));
            }
            pct += look.value(&browse_lock(&solver), part);
        }
        Ok(Json(Seen {
            pct: (pct.is_finite() && going()).then_some(pct.max(0.0)),
            hands: hands.unwrap_or_default(),
            state,
        }))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
}

async fn solve(
    State(app): State<Arc<AppState>>,
    Json(req): Json<Request>,
) -> Result<Json<Info>, ApiError> {
    tokio::task::spawn_blocking(move || launch(app, req))
        .await
        .map_err(|e| bad_request(e.to_string()))?
        .map(Json)
}

fn launch(app: Arc<AppState>, req: Request) -> Result<Info, ApiError> {
    let _ending = app.ending.try_lock().map_err(|_| busy())?;
    let mut open = lock_unpoisoned(&app.session);
    let session = open
        .as_mut()
        .ok_or_else(|| bad_request("open a two-player spot first"))?;
    if lock_unpoisoned(&app.status).busy() {
        return Err(busy());
    }
    if req.max_iterations == 0
        || !req.target_exploit_pct.is_finite()
        || req.target_exploit_pct < 0.0
    {
        return Err(bad_request(
            "give a positive iteration limit and a non-negative target",
        ));
    }
    if req.engine == Choice::Gpu && !crate::gpu_budget().1 {
        return Err(bad_request("GPU solving is unavailable on this server"));
    }
    // A just-finished main solve can still be offering its original result
    // to SHARE SOLVES. Finish that read before any refinement can publish.
    if let Some(previous) = session.worker.take() {
        let _ = previous.join();
    }
    let started = Instant::now();
    // Release WHY's full private solve and the other bet sizes before sizing
    // or copying the line: both are about the play that is about to change.
    app.why.forget_aside();
    app.resize.forget();
    let mut s = lock_unpoisoned(&session.solver);
    let without_locks = keep_play(&app, &mut s);
    let mut room = (mem_cap_beside_mb() * 1e6) as u64;
    if mem_cap_is_manual() {
        let st = lock_unpoisoned(&app.status);
        let retained = lock_unpoisoned(&st.subgame.undo)
            .as_ref()
            .map_or(0, |p| p.blocks.bytes());
        room =
            room.saturating_sub(s.arena_bytes() + s.kept_bytes() + s.spot.tree_bytes() + retained);
    }
    let sub = Subgame::new(&mut s, &req.path, room).map_err(bad_request)?;
    let info = Info {
        state: Phase::Running,
        label: s.path_description(&req.path).map_err(bad_request)?,
        path: req.path,
        suit_twins: sub.suit_twins(),
        pot: sub.pot(),
        target_exploit_pct: req.target_exploit_pct,
        max_iterations: req.max_iterations,
        ..Default::default()
    };
    let choice = req.engine;
    let solver = session.solver.clone();
    let stop = session.stop.clone();
    let generation = session.lock_gen.clone();
    stop.store(false, Ordering::Relaxed);
    app.discard_solve.store(false, Ordering::Relaxed);
    generation.fetch_add(1, Ordering::Relaxed);
    {
        let mut st = lock_unpoisoned(&app.status);
        st.refining = true;
        st.without_locks = without_locks;
        let job = &mut st.subgame;
        job.started = Some(started);
        job.owner = Arc::downgrade(&solver);
        job.info = info.clone();
    }
    drop(s);
    let state = app.clone();
    let worker = std::thread::Builder::new()
        .name("refine".into())
        .spawn(move || {
            let app = state;
            let stopped =
                || stop.load(Ordering::Relaxed) || app.discard_solve.load(Ordering::Relaxed);
            let run = || -> Result<(), String> {
                // No session/status/solver locks while the pool stands down.
                share::make_way(&app);
                if stopped() {
                    return Ok(());
                }
                #[cfg(feature = "card")]
                let (card, engine) = if (choice == Choice::Gpu
                    || choice == Choice::Auto && sub.entries() >= 50_000)
                    && crate::gpu_enabled()
                {
                    let card = crate::card::take(&stop, || {});
                    match gpu_room_mb() {
                        Some(mb) => (
                            Some(card),
                            Engine::Gpu {
                                budget: mb.saturating_mul(1_000_000),
                                fallback: choice == Choice::Auto,
                            },
                        ),
                        None if choice == Choice::Gpu => {
                            return Err(match crate::card_trouble() {
                                Some(why) => format!("GPU unavailable: {why}"),
                                None => "GPU unavailable".into(),
                            })
                        }
                        None => (None, Engine::Cpu),
                    }
                } else if choice == Choice::Gpu {
                    return Err("GPU unavailable".into());
                } else {
                    (None, Engine::Cpu)
                };
                #[cfg(not(feature = "card"))]
                let engine = {
                    let _ = choice;
                    Engine::Cpu
                };
                if stopped() {
                    return Ok(());
                }
                let result = sub.solve(
                    req.max_iterations,
                    req.target_exploit_pct,
                    engine,
                    &stop,
                    |m| {
                        lock_unpoisoned(&app.status).subgame.info.update(m);
                    },
                )?;
                #[cfg(feature = "card")]
                drop(card);
                let measurement = result.measurement;
                // STOP and replacement set the flag under this same gate.
                let _open = lock_unpoisoned(&app.session);
                if stopped() {
                    lock_unpoisoned(&app.status)
                        .subgame
                        .info
                        .update(measurement);
                    return Ok(());
                }
                let mut s = lock_unpoisoned(&solver);
                let undo = result.apply(&mut s)?;
                let mut st = lock_unpoisoned(&app.status);
                st.subgame.info.update(measurement);
                if let Some(blocks) = undo {
                    let previous = Previous {
                        blocks,
                        label: st.subgame.info.label.clone(),
                        exploit_chips: std::mem::take(&mut st.exploit_chips),
                        exploit_pct: std::mem::take(&mut st.exploit_pct),
                        shown_pct: st.shown_pct.take(),
                        history: std::mem::take(&mut st.history),
                        readout: st.trust_readout.take(),
                        sweep: st.trust_sweep.take(),
                    };
                    *lock_unpoisoned(&st.subgame.undo) = Some(previous);
                    st.subgame.info.applied = true;
                    generation.fetch_add(1, Ordering::Relaxed);
                    drop(st);
                    app.why.forget_aside();
                }
                Ok(())
            };
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
                .unwrap_or_else(|p| Err(format!("refinement failed: {}", panic_msg(p.as_ref()))));
            finish(&app, outcome, stopped());
        });
    match worker {
        Ok(handle) => session.worker = Some(handle),
        Err(e) => {
            finish(&app, Err(e.to_string()), true);
            return Err(bad_request(e.to_string()));
        }
    }
    Ok(info)
}

// Respect a manual cap, but also leave room for the desktop and any other
// work that has taken the card since the open spot was built.
#[cfg(feature = "card")]
fn gpu_room_mb() -> Option<u64> {
    if !crate::gpu_enabled() {
        return None;
    }
    let (free, _) = solver::gpu::vram_info_mb()?;
    let free = crate::beside_others(Some(free as f64))? as u64;
    let available = free.saturating_sub(crate::GPU_MARGIN_MB);
    Some(available.min(crate::gpu_manual_mb().unwrap_or(u64::MAX)))
}

fn finish(app: &AppState, result: Result<(), String>, stopped: bool) {
    let mut st = lock_unpoisoned(&app.status);
    let job = &mut st.subgame;
    if let Some(t) = job.started.take() {
        job.info.elapsed_secs = t.elapsed().as_secs_f64();
    }
    job.info.state = if !job.info.applied && (stopped || result.is_err()) {
        job.info.subtree_exploit_pct = job.info.before_pct;
        Phase::Stopped
    } else {
        Phase::Done
    };
    job.info.error = result.err().unwrap_or_default();
    st.refining = false;
}

/// Unlike /api/stop, a late click here must not stop a new main solve.
async fn stop(State(app): State<Arc<AppState>>) -> Result<Json<Info>, ApiError> {
    tokio::task::spawn_blocking(move || {
        let _ending = lock_unpoisoned(&app.ending);
        let worker = {
            let mut open = lock_unpoisoned(&app.session);
            open.as_mut()
                .filter(|_| lock_unpoisoned(&app.status).refining)
                .and_then(|s| {
                    s.stop.store(true, Ordering::Relaxed);
                    s.worker.take()
                })
        };
        if let Some(worker) = worker {
            let _ = worker.join();
        }
        Json(lock_unpoisoned(&app.status).subgame.view())
    })
    .await
    .map_err(|e| bad_request(e.to_string()))
}

async fn undo(State(app): State<Arc<AppState>>) -> Result<Json<Info>, ApiError> {
    tokio::task::spawn_blocking(move || {
        let open = lock_unpoisoned(&app.session);
        let session = open
            .as_ref()
            .ok_or_else(|| bad_request("open a two-player spot first"))?;
        if lock_unpoisoned(&app.status).busy() {
            return Err(busy());
        }
        let mut s = lock_unpoisoned(&session.solver);
        let mut st = lock_unpoisoned(&app.status);
        let p = lock_unpoisoned(&st.subgame.undo)
            .take()
            .ok_or_else(|| bad_request("no refinement to undo"))?;
        p.blocks.restore(&mut s).map_err(bad_request)?;
        st.exploit_chips = p.exploit_chips;
        st.exploit_pct = p.exploit_pct;
        st.shown_pct = p.shown_pct;
        st.history = p.history;
        st.trust_readout = p.readout;
        st.trust_sweep = p.sweep;
        session.lock_gen.fetch_add(1, Ordering::Relaxed);
        st.subgame = Job::default();
        drop(st);
        app.why.forget_aside();
        app.resize.forget();
        Ok(Json(Info::default()))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::Request as Http,
    };
    use serde_json::{json, Value};
    use std::time::Duration;
    use tower::ServiceExt;

    fn router(state: &Arc<AppState>) -> Router {
        routes()
            .route("/api/spot", post(crate::build_spot))
            .route("/api/solve", post(crate::start_solve))
            .route("/api/status", get(crate::get_status))
            .route("/api/stop", post(crate::stop_solve))
            .route("/api/node", post(crate::get_node))
            .route("/api/lock", post(crate::lock_node))
            .route("/api/locks/undo", post(crate::lock_undo))
            .route("/api/why", post(crate::why::why_view))
            .route("/api/practice/deal", post(crate::practice::deal))
            .route("/api/save", post(crate::save_solve))
            .route("/api/load", post(crate::load_solve))
            .route(
                "/api/resize",
                get(crate::resize::status).post(crate::resize::start),
            )
            .merge(crate::multiway_api::routes())
            .merge(crate::multiway4_api::routes())
            .with_state(state.clone())
    }

    fn spot() -> Value {
        let size = json!({"bet":"50 100", "raise":"a", "donk":"25"});
        let sizes = vec![size; 3];
        json!({"board":"Ks7s2d9c", "range_oop":"AA:0.73,QQ,88,AKs,AQs,QJs,65s,72s",
            "range_ip":"KK,JJ,TT,99,66,KQs,AJs,T9s,72o:0.61",
            "starting_pot":10,"effective_stack":30, "max_raises":1,
            "oop":sizes,"ip":sizes})
    }

    fn path() -> Value {
        json!([{"type":"action","index":0},{"type":"action","index":0}])
    }

    fn long_run() -> Value {
        json!({"path":path(),"engine":"cpu","max_iterations":10000000,"target_exploit_pct":0.0})
    }

    async fn call(app: &Router, path: &str, body: Option<Value>, expected: StatusCode) -> Value {
        let request = match body {
            Some(data) => Http::post(path)
                .header("content-type", "application/json")
                .body(Body::from(data.to_string())),
            None => Http::get(path).body(Body::empty()),
        }
        .unwrap();
        let reply = app.clone().oneshot(request).await.unwrap();
        let code = reply.status();
        let bytes = to_bytes(reply.into_body(), 4 << 20).await.unwrap();
        assert_eq!(code, expected, "{path} {}", String::from_utf8_lossy(&bytes));
        if code.is_success() {
            let mut reply: Value = serde_json::from_slice(&bytes).unwrap();
            if path == "/api/node" {
                // names how the solve stands (`resize::standing`): new after
                // every refinement and undo, also when the play is the same
                reply.as_object_mut().unwrap().remove("state").unwrap();
            }
            reply
        } else {
            Value::String(String::from_utf8(bytes.to_vec()).unwrap())
        }
    }

    async fn send(app: &Router, url: &str, data: Value) -> Value {
        call(app, url, Some(data), StatusCode::OK).await
    }

    async fn read(app: &Router, url: &str) -> Value {
        call(app, url, None, StatusCode::OK).await
    }

    async fn wait(app: &Router, url: &str, until: impl Fn(&Value) -> bool) -> Value {
        let now = Instant::now();
        loop {
            let st = read(app, url).await;
            assert_eq!(st["error"], "", "{st}");
            if until(&st) {
                return st;
            }
            assert!(now.elapsed() < Duration::from_secs(30), "{st}");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    const START: &str = "/api/subgame/solve";
    const STATUS: &str = "/api/subgame/status";
    const UNDO: &str = "/api/subgame/undo";
    const STOP: &str = "/api/subgame/stop";

    #[cfg(feature = "card")]
    #[tokio::test]
    #[ignore = "requires a graphics card"]
    async fn subgame_gpu_http_refines_the_line_and_restores_the_parent() {
        let state = Arc::new(AppState::default());
        let app = router(&state);
        send(&app, "/api/spot", spot()).await;
        let node = json!({"path":[{"type":"action","index":0},{"type":"action","index":0},
            {"type":"card","card":"3s"}]});
        let before = send(&app, "/api/node", node.clone()).await;
        send(&app, START, json!({"path":path(),"engine":"gpu"})).await;
        let done = wait(&app, STATUS, |s| s["state"] == "done").await;
        assert_eq!(done["engine"], "gpu");
        assert_eq!(done["applied"], true);
        assert!(
            done["subtree_exploit_pct"].as_f64().unwrap() <= 0.05,
            "{done}"
        );
        assert_ne!(before, send(&app, "/api/node", node.clone()).await);
        let (session, _) = session_solver(&state).unwrap();
        {
            let s = lock_unpoisoned(&session);
            assert_eq!(s.iteration, 0);
            assert!(solver::gpu::GpuReady::of_new(&s).is_none());
        }
        send(&app, UNDO, json!({})).await;
        assert_eq!(before, send(&app, "/api/node", node.clone()).await);

        // Browse asks for auto. Keep tiny rivers on the CPU, and exercise
        // a real device cancellation on the larger turn branch.
        send(&app, START, node.clone()).await;
        let river = wait(&app, STATUS, |s| s["state"] == "done").await;
        assert_eq!(river["engine"], "cpu");
        send(&app, UNDO, json!({})).await;
        let mut turn = long_run();
        turn["engine"] = json!("auto");
        turn["path"] = json!([{"type":"action","index":0}]);
        send(&app, START, turn).await;
        let live = wait(&app, STATUS, |s| s["iteration"].as_u64().unwrap() > 0).await;
        assert_eq!(live["engine"], "gpu");
        let stopped = send(&app, STOP, json!({})).await;
        assert_eq!(stopped["state"], "stopped");
        assert_eq!(stopped["can_undo"], false);
        assert_eq!(before, send(&app, "/api/node", node).await);
    }

    #[tokio::test]
    async fn subgame_http_progress_parent_measurement_and_exact_undo() {
        let state = Arc::new(AppState::default());
        let app = router(&state);
        assert_eq!(read(&app, STATUS).await["state"], "idle");
        send(&app, "/api/spot", spot()).await;
        send(&app, "/api/solve", json!({"max_iterations":3})).await;
        let old = wait(&app, "/api/status", |s| s["state"] == "done").await;
        assert!(old["exploit_pct"].as_f64().unwrap() > 0.0);
        let mut line = path();
        line.as_array_mut()
            .unwrap()
            .push(json!({"type":"card","card":"3s"}));
        let query = json!({"path":line});
        let before = send(&app, "/api/node", query.clone()).await;
        let (_, generation) = session_solver(&state).unwrap();
        let original = generation.load(Ordering::Relaxed);
        let ack = send(&app, START, json!({"path":path(),"engine":"cpu"})).await;
        assert_eq!(ack["state"], "running");
        assert_eq!(ack["pot"], 10.);
        let done = wait(&app, STATUS, |s| s["state"] == "done").await;
        assert_eq!(done["path"], path());
        assert_eq!(done["engine"], "cpu");
        assert_eq!(done["can_undo"], true);
        assert_eq!(done["applied"], true);
        assert!(done["iteration"].as_u64().unwrap() > 0);
        assert!(done["elapsed_secs"].as_f64().unwrap() > 0.);
        assert!(
            done["subtree_exploit_pct"].as_f64().unwrap() < done["before_pct"].as_f64().unwrap()
        );
        let after = read(&app, "/api/status").await;
        assert_eq!(after["iteration"], old["iteration"]);
        assert_eq!(after["solves"], old["solves"]);
        assert_eq!(after["history"], json!([]));
        assert_eq!(after["exploit_pct"], 0.);
        assert_eq!(after["refining"], false);
        assert_ne!(before, send(&app, "/api/node", query.clone()).await);
        let published = generation.load(Ordering::Relaxed);
        assert!(published > original);
        let restored = send(&app, UNDO, json!({})).await;
        assert_eq!(restored["can_undo"], false);
        assert!(generation.load(Ordering::Relaxed) > published);
        assert_eq!(old, read(&app, "/api/status").await);
        assert_eq!(before, send(&app, "/api/node", query).await);
        call(&app, UNDO, Some(json!({})), StatusCode::BAD_REQUEST).await;
    }

    #[tokio::test]
    async fn subgame_look_says_what_solve_starts_from_and_warns_of_leftovers() {
        const LOOK: &str = "/api/subgame/look";
        let state = Arc::new(AppState::default());
        let app = router(&state);
        send(&app, "/api/spot", spot()).await;
        // LOOK makes way for other work, the three-player solves of other tests too
        let _mw = crate::multiway_api::MW_TEST_LOCK.lock().await;
        send(&app, "/api/solve", json!({"max_iterations":40})).await;
        wait(&app, "/api/status", |s| s["state"] == "done").await;
        let ask = json!({"path":path()});
        let before = send(&app, "/api/node", ask.clone()).await;
        let seen = send(&app, LOOK, ask.clone()).await;
        assert_eq!(seen["hands"], "");
        assert_eq!(json!(resize::standing(&state)), seen["state"]);
        let off = seen["pct"].as_f64().unwrap();
        assert!(off > 0.05, "{seen}");
        // it changes nothing, and SOLVE starts and ends at its figures
        assert_eq!(before, send(&app, "/api/node", ask.clone()).await);
        send(&app, START, json!({"path":path(),"engine":"cpu"})).await;
        let done = wait(&app, STATUS, |s| s["state"] == "done").await;
        assert!((done["before_pct"].as_f64().unwrap() - off).abs() < 1e-3);
        let now = send(&app, LOOK, ask.clone()).await;
        let end = done["subtree_exploit_pct"].as_f64().unwrap();
        assert!((now["pct"].as_f64().unwrap() - end).abs() < 1e-3, "{now}");
        assert_ne!(now["state"], seen["state"]);
        // the start of the spot is no line, and other work goes first
        assert!(send(&app, LOOK, json!({"path":[]})).await["pct"].is_null());
        send(&app, START, long_run()).await;
        assert!(send(&app, LOOK, ask.clone()).await["pct"].is_null());
        send(&app, STOP, json!({})).await;
        // a check nobody makes any more: leftovers, unless the user locked it so
        let (session, _) = session_solver(&state).unwrap();
        let rare = |s: &Solver| {
            let path: Vec<PathStep> = serde_json::from_value(path()).unwrap();
            s.step_under(&path, LEFTOVERS, false).unwrap()
        };
        let freqs = json!({"path":[],"mode":{"kind":"range","freqs":[0.004,0.996,0.0]}});
        send(&app, "/api/lock", freqs).await;
        let s = lock_unpoisoned(&session);
        assert!(rare(&s).is_none());
        let step = s.step_under(&[PathStep::Action { index: 0 }], LEFTOVERS, true);
        let said = why::leftover_hands(&s, &step.unwrap().unwrap());
        assert!(
            said.starts_with("OOP takes \"Check\" on the turn only 0.4% of the time, so the hands"),
            "{said}"
        );
    }

    #[tokio::test]
    async fn subgame_rejects_bad_paths_and_keeps_a_previous_undo_on_noop() {
        let state = Arc::new(AppState::default());
        let app = router(&state);
        call(&app, START, Some(long_run()), StatusCode::BAD_REQUEST).await;
        let mut river = spot();
        river["board"] = json!("Ks7s2d9c3h");
        send(&app, "/api/spot", river).await;
        for data in [
            json!({"path":[]}),
            json!({"path":[{"type":"card","card":"Ac"}]}),
            json!({"path":path()}),
            json!({"path":[{"type":"action","index":100}]}),
            json!({"path":path(),"max_iterations":0}),
            json!({"path":path(),"target_exploit_pct":-0.1}),
        ] {
            call(&app, START, Some(data), StatusCode::BAD_REQUEST).await;
        }
        let line = json!([{"type":"action","index":0}]);
        send(&app, START, json!({"path":line})).await;
        let done = wait(&app, STATUS, |s| s["state"] == "done").await;
        assert_eq!(done["can_undo"], true);
        send(
            &app,
            START,
            json!({"path":line,"target_exploit_pct":99999.0}),
        )
        .await;
        let noop = wait(&app, STATUS, |s| s["state"] == "done").await;
        assert_eq!(noop["iteration"], 0);
        assert_eq!(noop["can_undo"], true);
        assert_eq!(noop["applied"], false);
        let (_, generation) = session_solver(&state).unwrap();
        let old = generation.load(Ordering::Relaxed);
        let history = send(&app, "/api/locks/undo", json!({})).await;
        assert!(history["label"].is_null());
        assert_eq!(generation.load(Ordering::Relaxed), old);
        assert_eq!(read(&app, STATUS).await, noop);
        send(
            &app,
            "/api/lock",
            json!({"path":[], "mode":{"kind":"range","freqs":[0.,1.,0.]}}),
        )
        .await;
        let e = call(
            &app,
            START,
            Some(json!({"path":line})),
            StatusCode::BAD_REQUEST,
        )
        .await;
        assert!(e.as_str().unwrap().contains("zero compatible"));
        assert_eq!(read(&app, STATUS).await["can_undo"], false);
    }

    #[tokio::test]
    async fn subgame_one_undo_preserves_the_previous_line_and_rejects_zero_reach() {
        let state = Arc::new(AppState::default());
        let app = router(&state);
        let mut river = spot();
        river["board"] = json!("Ks7s2d9c3h");
        send(&app, "/api/spot", river).await;
        let check = json!({"path":[{"type":"action","index":0}]});
        let bet = json!({"path":[{"type":"action","index":1}]});
        let old_bet = send(&app, "/api/node", bet.clone()).await;
        send(&app, START, check.clone()).await;
        wait(&app, STATUS, |s| {
            s["applied"] == true && s["can_undo"] == true
        })
        .await;
        let refined_check = send(&app, "/api/node", check.clone()).await;
        assert_eq!(send(&app, "/api/node", bet.clone()).await, old_bet);
        send(&app, START, bet.clone()).await;
        wait(&app, STATUS, |s| {
            s["applied"] == true && s["can_undo"] == true
        })
        .await;
        assert_ne!(send(&app, "/api/node", bet.clone()).await, old_bet);
        send(&app, UNDO, json!({})).await;
        assert_eq!(send(&app, "/api/node", check).await, refined_check);
        assert_eq!(send(&app, "/api/node", bet.clone()).await, old_bet);
        call(&app, UNDO, Some(json!({})), StatusCode::BAD_REQUEST).await;

        send(
            &app,
            "/api/lock",
            json!({
                "path":[], "mode":{"kind":"range","freqs":[1,0,0]}
            }),
        )
        .await;
        let error = call(&app, START, Some(bet), StatusCode::BAD_REQUEST).await;
        assert!(error.as_str().unwrap().contains("zero compatible"));
        assert_eq!(read(&app, STATUS).await["state"], "idle");
    }

    #[tokio::test]
    async fn subgame_excludes_main_edits_why_and_saves_and_can_be_stopped() {
        let state = Arc::new(AppState::default());
        let app = router(&state);
        send(&app, "/api/spot", spot()).await;
        let before = send(&app, "/api/node", json!({"path":path()})).await;
        send(&app, START, long_run()).await;
        let live = wait(&app, STATUS, |s| s["iteration"].as_u64().unwrap() > 0).await;
        assert_eq!(live["state"], "running");
        assert_eq!(read(&app, "/api/status").await["refining"], true);
        for (url, body) in [
            (START, long_run()),
            (UNDO, json!({})),
            ("/api/solve", json!({})),
            ("/api/lock", json!({"path":[],"mode":{"kind":"freeze"}})),
            ("/api/locks/undo", json!({})),
            ("/api/why", json!({"path":[],"groups":[]})),
            ("/api/practice/deal", json!({"street":0})),
            ("/api/save", json!({"name":"subgame_must_not_save"})),
        ] {
            call(&app, url, Some(body), StatusCode::CONFLICT).await;
        }
        assert_eq!(
            send(&app, "/api/node", json!({"path":path()})).await,
            before
        );
        let stopped = send(&app, STOP, json!({})).await;
        assert_eq!(stopped["state"], "stopped");
        assert_eq!(stopped["can_undo"], false);
        assert_eq!(stopped["before_pct"], stopped["subtree_exploit_pct"]);
        assert!(lock_unpoisoned(&state.session)
            .as_ref()
            .unwrap()
            .worker
            .is_none());
        assert_eq!(
            send(&app, "/api/node", json!({"path":path()})).await,
            before
        );
        send(
            &app,
            "/api/solve",
            json!({"max_iterations":100000,"target_exploit_pct":0.0}),
        )
        .await;
        call(&app, START, Some(long_run()), StatusCode::CONFLICT).await;
        call(&app, UNDO, Some(json!({})), StatusCode::CONFLICT).await;
        send(&app, STOP, json!({})).await;
        assert_eq!(read(&app, "/api/status").await["state"], "running");
        send(&app, "/api/stop", json!({})).await;
        assert_eq!(read(&app, STATUS).await["state"], "idle");
    }

    #[tokio::test]
    async fn subgame_why_changes_at_the_same_iteration_and_stop_keeps_the_last_undo() {
        let state = Arc::new(AppState::default());
        let app = router(&state);
        let mut river = spot();
        river["board"] = json!("Ks7s2d9c3h");
        send(&app, "/api/spot", river).await;
        send(&app, "/api/solve", json!({"max_iterations":3})).await;
        wait(&app, "/api/status", |s| s["state"] == "done").await;
        let line = json!([{"type":"action","index":0}]);
        let view = send(&app, "/api/node", json!({"path":line})).await;
        let groups = vec![0; view["players"][0]["hands"].as_array().unwrap().len()];
        let why = json!({"path":line, "base":0, "target":1, "groups":groups});
        let before = send(&app, "/api/why", why.clone()).await;
        send(&app, START, json!({"path":line})).await;
        let done = wait(&app, STATUS, |s| s["can_undo"] == true).await;
        assert_ne!(before, send(&app, "/api/why", why.clone()).await);
        let mut another = long_run();
        another["path"] = json!([{"type":"action","index":1}]);
        send(&app, START, another).await;
        let stopped = send(&app, STOP, json!({})).await;
        assert_eq!(stopped["state"], "stopped");
        assert_eq!(stopped["undo_label"], done["label"]);
        send(&app, UNDO, json!({})).await;
        assert_eq!(before, send(&app, "/api/why", why).await);
    }

    /// Browse's other bet sizes read the play that a refinement changes: what
    /// was compared goes, and nothing new is compared before it is over.
    #[tokio::test]
    async fn subgame_ends_a_comparison_of_bet_sizes_and_refuses_one_meanwhile() {
        let state = Arc::new(AppState::default());
        let app = router(&state);
        send(&app, "/api/spot", spot()).await;
        send(&app, "/api/solve", json!({"max_iterations":3})).await;
        wait(&app, "/api/status", |s| s["state"] == "done").await;
        let ask = json!({"path":[],"menus":["33","50","75","125"]});
        assert!(send(&app, "/api/resize", ask.clone()).await["id"].as_u64() > Some(0));
        send(&app, START, long_run()).await;
        assert_eq!(read(&app, "/api/resize").await["id"], 0);
        assert_eq!(state.resize.held_mb(), 0.0);
        let refused = call(&app, "/api/resize", Some(ask.clone()), StatusCode::CONFLICT).await;
        assert!(refused.as_str().unwrap().contains("A solve is running"));
        send(&app, STOP, json!({})).await;
        assert!(send(&app, "/api/resize", ask).await["id"].as_u64() > Some(0));
        state.resize.forget();
    }

    #[tokio::test]
    async fn subgame_load_and_player_count_changes_join_running_work() {
        let state = Arc::new(AppState::default());
        let app = router(&state);
        for (endpoint, players) in [("/api/load", 2), ("/api/mw/spot", 3), ("/api/mw4/spot", 4)] {
            send(&app, "/api/spot", spot()).await;
            send(&app, START, json!({"path":path(),"max_iterations":20})).await;
            wait(&app, STATUS, |s| s["can_undo"] == true).await;
            let name = format!("subgame-load-{}", std::process::id());
            let file = crate::saves_dir().join(format!("{name}.gto"));
            if players == 2 {
                assert!(!file.exists());
                send(&app, "/api/save", json!({"name":name})).await;
            }
            let (old, _) = session_solver(&state).unwrap();
            let weak = Arc::downgrade(&old);
            drop(old);
            send(&app, START, long_run()).await;
            wait(&app, STATUS, |s| s["iteration"].as_u64().unwrap() > 0).await;
            if players == 2 {
                send(&app, endpoint, json!({"name":name})).await;
                std::fs::remove_file(file).unwrap();
                assert!(session_solver(&state).is_ok());
            } else {
                let _guard = crate::multiway_api::MW_TEST_LOCK.lock().await;
                let body = json!({
                    "board":"Ks9d4c2h8d",
                    "ranges": &["AA,76s","QQ,JTs","JJ,87s","TT,65s"][..players],
                    "starting_pot":20, "stacks": &[12,18,32,32][..players],
                    "sizes":[{"bet":"","raise":""},{"bet":"","raise":""},{"bet":"50","raise":""}],
                    "max_raises":0, "allin_threshold":85
                });
                send(&app, endpoint, body).await;
                assert!(session_solver(&state).is_err());
                call(&app, START, Some(long_run()), StatusCode::BAD_REQUEST).await;
                tokio::task::spawn_blocking(|| {
                    crate::multiway_api::drop_session();
                    crate::multiway4_api::drop_session();
                })
                .await
                .unwrap();
            }
            assert!(
                weak.upgrade().is_none(),
                "{endpoint} left the old solve alive"
            );
            let st = read(&app, STATUS).await;
            assert_eq!(st["state"], "idle");
            assert_eq!(st["can_undo"], false);
            assert_eq!(read(&app, "/api/status").await["refining"], false);
        }
    }

    #[tokio::test]
    async fn subgame_replace_joins_the_worker_and_forgets_snapshots() {
        let state = Arc::new(AppState::default());
        let app = router(&state);
        send(&app, "/api/spot", spot()).await;
        let (old, _) = session_solver(&state).unwrap();
        let weak = Arc::downgrade(&old);
        drop(old);
        send(&app, START, long_run()).await;
        wait(&app, STATUS, |s| s["iteration"].as_u64().unwrap() > 0).await;
        send(&app, "/api/spot", spot()).await;
        assert!(weak.upgrade().is_none(), "old worker still has the solve");
        assert_eq!(read(&app, STATUS).await["state"], "idle");
        send(&app, START, json!({"path":path(),"max_iterations":20})).await;
        wait(&app, STATUS, |s| s["can_undo"] == true).await;
        let mut invalid = spot();
        invalid["board"] = json!("KsKs");
        call(&app, "/api/spot", Some(invalid), StatusCode::BAD_REQUEST).await;
        assert_eq!(read(&app, STATUS).await["can_undo"], true);
        send(&app, "/api/spot", spot()).await;
        assert_eq!(read(&app, STATUS).await["can_undo"], false);
        assert_eq!(read(&app, "/api/status").await["state"], "ready");
    }
}
