//! Reports that wait their turn, and how long a report is likely to take.
//!
//! One report runs at a time. `POST /api/reports/queue` takes the same body
//! as `/api/reports/run`: it starts the report when nothing is running and
//! otherwise keeps it in line; a report worker starts the next one as its
//! last step (`start_next`). The line lives in memory only: a restart of the
//! server forgets it, the running report included.
//!
//! The time estimate is the pace of an earlier report (its mean seconds per
//! flop) times the flops asked for: the newest report of the same spot when
//! there is one ("same"), else the newest report of any spot ("other", a
//! rough guide only). Nothing is measured or solved for it.

use std::collections::VecDeque;
use std::sync::atomic::AtomicU64;

use super::*;

/// The most reports that may wait at once.
const MAX_WAITING: usize = 50;
/// A report against a player model solves each flop a second time on half
/// the iteration budget (see `solve_board`).
const VILLAIN_FACTOR: f64 = 1.5;

struct Waiting {
    id: u64,
    req: ReportRequest,
    flops: usize,
    estimate: Option<Estimate>,
}

/// One waiting report, as `/api/reports/status` lists it.
#[derive(Clone, Serialize)]
pub(crate) struct QueueEntry {
    id: u64,
    name: String,
    flops: usize,
    /// "report" or "sweep".
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    estimate: Option<Estimate>,
}

/// How long a report is likely to take.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Estimate {
    /// Without the WHY part when `why_unknown`.
    seconds: f64,
    /// WHY was asked for and no earlier report says how long it takes here.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    why_unknown: bool,
    /// "same": going by a report of this spot. "other": by a report of
    /// another spot, or for a size sweep; a rough guide only.
    basis: &'static str,
    /// The report the pace was taken from.
    from: String,
}

/// How fast one finished (or part-finished) report ran.
#[derive(Clone, Debug)]
pub(crate) struct Pace {
    name: String,
    created: i64,
    /// The spot without its board and seat names; `None` when the file's
    /// spot could not be read.
    key: Option<String>,
    /// Mean seconds per flop without the WHY part.
    secs_per_flop: f64,
    /// Mean seconds per flop of the WHY part, when the report had one.
    why_per_flop: Option<f64>,
    villain: bool,
    /// A three-player report: another solver, so its pace says nothing about
    /// two players, nor theirs about it.
    three: bool,
}

/// What decides a spot's solve time, as one comparable string: the spot
/// without its board (a report sets one per flop) and seat names (labels).
/// The key of a three-player spot is of its own kind by its fields.
fn spot_key(spot: &serde_json::Value) -> Option<String> {
    let mut spot = spot.as_object()?.clone();
    spot.remove("board");
    spot.remove("positions");
    spot.remove("seats");
    Some(serde_json::Value::Object(spot).to_string())
}

impl Pace {
    /// The pace of a report file; `None` for size sweeps and their per-size
    /// reports (other trees, another target) and for files with no timed flop.
    pub(crate) fn of(report: &serde_json::Value) -> Option<Pace> {
        let three = is_three_report(report);
        let kind = report.get("kind").and_then(|k| k.as_str());
        if !three && kind.unwrap_or("report") != "report" {
            return None;
        }
        if report.get("sweep_parent").is_some_and(|p| !p.is_null()) {
            return None;
        }
        // (whole seconds, WHY seconds) of each timed flop; flops only: a turn
        // or river board solves in a fraction of the time. Whole seconds are
        // the flop's share of the report's time where the row has it: a flop
        // is set up and read out while its neighbours are solved, so the
        // seconds spent on each add up to more than the report took.
        let mut had_why = false;
        let times: Vec<(f64, f64)> = report
            .get("flops")?
            .as_array()?
            .iter()
            .filter(|row| {
                row.get("board")
                    .and_then(|b| b.as_str())
                    .is_some_and(is_flop)
            })
            .filter_map(|row| {
                let spent = row.get("seconds").and_then(|s| s.as_f64())?;
                let why = row
                    .get("why_seconds")
                    .and_then(|s| s.as_f64())
                    .unwrap_or(0.0);
                had_why |= why > 0.0;
                let why = why.clamp(0.0, spent.max(0.0));
                let all = row
                    .get("wall_seconds")
                    .and_then(|s| s.as_f64())
                    .unwrap_or(spent);
                // without WHY this flop would have taken what the rest did
                let why = if why > 0.0 {
                    (all - (spent - why)).max(0.0)
                } else {
                    0.0
                };
                (all.is_finite() && all > 0.0 && why.is_finite()).then_some((all, why))
            })
            .collect();
        if times.is_empty() {
            return None;
        }
        let n = times.len() as f64;
        let why = times.iter().map(|t| t.1).sum::<f64>() / n;
        // read the spot the way a request is read, so both give the same key
        let key = report.get("spot").cloned().and_then(|spot| {
            let spot = if three {
                let spot = serde_json::from_value::<multiway_api::MwSpotRequest>(spot);
                serde_json::to_value(spot.ok()?)
            } else {
                serde_json::to_value(serde_json::from_value::<SpotRequest>(spot).ok()?)
            };
            spot_key(&spot.ok()?)
        });
        Some(Pace {
            name: report.get("name")?.as_str()?.to_string(),
            created: report.get("created").and_then(|c| c.as_i64()).unwrap_or(0),
            key,
            secs_per_flop: times.iter().map(|t| t.0 - t.1).sum::<f64>() / n,
            why_per_flop: had_why.then_some(why),
            villain: report.get("villain").is_some_and(|v| !v.is_null()),
            three,
        })
    }
}

/// A three-card board, as the canonical flop subset names them ("AhKs2d").
fn is_flop(board: &str) -> bool {
    board.trim().len() == 6
}

/// The estimate for `req` over `flops` boards, from the library's paces.
/// None for a run on turn or river boards: the paces are per flop.
fn estimate_for(paces: &[Pace], req: &ReportRequest, flops: usize) -> Option<Estimate> {
    if req.boards.iter().flatten().any(|b| !is_flop(b)) {
        return None;
    }
    let spot = match &req.three {
        Some(spot) => serde_json::to_value(spot),
        None => serde_json::to_value(&req.spot),
    };
    let key = spot.ok().and_then(|spot| spot_key(&spot));
    let paces = || paces.iter().filter(|p| p.three == req.three.is_some());
    let villain = req.villain.is_some();
    // the newest report of this spot, one run the same way first
    let same = paces()
        .filter(|p| key.is_some() && p.key == key)
        .max_by_key(|p| (p.villain == villain, p.created));
    let (pace, mut basis) = match same {
        Some(p) => (p, "same"),
        None => (paces().max_by_key(|p| p.created)?, "other"),
    };
    let mut per_flop = pace.secs_per_flop;
    if villain && !pace.villain {
        per_flop *= VILLAIN_FACTOR;
    } else if !villain && pace.villain {
        per_flop /= VILLAIN_FACTOR;
    }
    let mut solves = 1usize;
    if let Some(sweep) = &req.sweep {
        // one solve per size and per refinement, each on another tree and
        // to another target than the report the pace comes from
        solves = solver::size_sweep::normalize_sizes(&sweep.sizes).len() + sweep.refine;
        basis = "other";
    }
    // the WHY part: going by a report of this spot that had one
    let wants_why = req.why && req.sweep.is_none();
    let why = if wants_why {
        paces()
            .filter(|p| key.is_some() && p.key == key && p.why_per_flop.is_some())
            .max_by_key(|p| p.created)
            .and_then(|p| p.why_per_flop)
    } else {
        Some(0.0)
    };
    Some(Estimate {
        seconds: (per_flop * solves.max(1) as f64 + why.unwrap_or(0.0)) * flops as f64,
        why_unknown: why.is_none(),
        basis,
        from: pace.name.clone(),
    })
}

#[derive(Default)]
pub(crate) struct ReportQueue {
    waiting: Mutex<VecDeque<Waiting>>,
    next_id: AtomicU64,
    /// The library's paces as last listed; `None` until the first listing.
    pace: Mutex<Option<Vec<Pace>>>,
}

impl ReportQueue {
    pub(crate) fn set_pace(&self, pace: Vec<Pace>) {
        *lock_unpoisoned(&self.pace) = Some(pace);
    }

    pub(crate) fn entries(&self) -> Vec<QueueEntry> {
        lock_unpoisoned(&self.waiting)
            .iter()
            .map(|w| QueueEntry {
                id: w.id,
                name: w.req.name.clone(),
                flops: w.flops,
                kind: if w.req.sweep.is_some() {
                    "sweep"
                } else {
                    "report"
                },
                estimate: w.estimate.clone(),
            })
            .collect()
    }
}

/// The estimate for a request, reading the library once when it has not been
/// listed since the server started.
fn estimate_of(state: &AppState, req: &ReportRequest, flops: usize) -> Option<Estimate> {
    if lock_unpoisoned(&state.report_queue.pace).is_none() {
        report_library(state);
    }
    let paces = lock_unpoisoned(&state.report_queue.pace);
    estimate_for(paces.as_deref().unwrap_or(&[]), req, flops)
}

/// `POST /api/reports/estimate`: the body of a run request (the name may be
/// empty); replies `{flops, estimate?: {seconds, basis, from}}`.
pub(crate) async fn estimate(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ReportRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    report_check_spot(&req)?;
    let flops = report_boards(&req).map_err(bad_request)?.len();
    let found = tokio::task::spawn_blocking(move || estimate_of(&state, &req, flops))
        .await
        .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(serde_json::json!({"flops": flops, "estimate": found})))
}

/// `POST /api/reports/queue`: run the report now, or keep it in line while
/// another one runs. Replies `{ok, queued, position?, id?}`.
pub(crate) async fn add(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ReportRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let flops = report_check(&req)?;
    let estimate = {
        let state = state.clone();
        let req = req.clone();
        let n = flops.len();
        tokio::task::spawn_blocking(move || estimate_of(&state, &req, n))
            .await
            .map_err(|e| bad_request(e.to_string()))?
    };
    let mut slot = Some((req, flops, estimate));
    loop {
        // Checked and pushed under the report + hands status locks (same lock
        // order as `claim_report` and `hands::run`): a worker clears its
        // `running` flag before calling `start_next`, so a report queued here
        // is always seen by whichever run it waits for.
        let queued: Result<Option<serde_json::Value>, ApiError> = {
            let status = lock_unpoisoned(&state.report);
            state.hands.with_running(|hands_running| {
                if status.running || hands_running {
                    let mut waiting = lock_unpoisoned(&state.report_queue.waiting);
                    let name = &slot.as_ref().unwrap().0.name;
                    if (status.running && status.writes(name))
                        || waiting.iter().any(|w| same_report(&w.req.name, name))
                    {
                        return Err((
                            StatusCode::CONFLICT,
                            "a report with this name is already running or waiting".into(),
                        ));
                    }
                    if waiting.len() >= MAX_WAITING {
                        return Err((
                            StatusCode::CONFLICT,
                            format!("the queue is full ({MAX_WAITING} reports)"),
                        ));
                    }
                    let (req, flops, estimate) = slot.take().unwrap();
                    let id = state.report_queue.next_id.fetch_add(1, Ordering::Relaxed) + 1;
                    waiting.push_back(Waiting {
                        id,
                        req,
                        flops: flops.len(),
                        estimate,
                    });
                    return Ok(Some(serde_json::json!({
                        "ok": true, "queued": true, "position": waiting.len(), "id": id,
                        "behind_hands": hands_running,
                    })));
                }
                Ok(None)
            })
        };
        if let Some(reply) = queued? {
            return Ok(Json(reply));
        }
        let (req_launch, flops_launch, est_saved) = slot.take().unwrap();
        let st = state.clone();
        let req_c = req_launch.clone();
        let flops_c = flops_launch.clone();
        let launched = tokio::task::spawn_blocking(move || report_launch(st, req_c, flops_c))
            .await
            .map_err(|e| bad_request(e.to_string()))?;
        match launched {
            Ok(Json(mut reply)) => {
                reply["queued"] = serde_json::json!(false);
                return Ok(Json(reply));
            }
            Err((StatusCode::CONFLICT, _)) => {
                slot = Some((req_launch, flops_launch, est_saved));
            }
            Err(e) => return Err(e),
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct QueueId {
    id: u64,
}

/// `POST /api/reports/queue/remove {id}`: take a waiting report out of line.
pub(crate) async fn remove(
    State(state): State<Arc<AppState>>,
    Json(req): Json<QueueId>,
) -> Json<serde_json::Value> {
    let mut waiting = lock_unpoisoned(&state.report_queue.waiting);
    let before = waiting.len();
    waiting.retain(|w| w.id != req.id);
    Json(serde_json::json!({"ok": true, "removed": waiting.len() < before}))
}

/// Start the report that has waited longest, if any. A report worker calls
/// this as its last step, with the status lock released.
pub(crate) fn start_next(app: &Arc<AppState>) {
    loop {
        let Some(next) = lock_unpoisoned(&app.report_queue.waiting).pop_front() else {
            return;
        };
        let name = next.req.name.clone();
        let started = report_check(&next.req)
            .and_then(|flops| report_launch(app.clone(), next.req.clone(), flops));
        match started {
            Ok(_) => return,
            Err((StatusCode::CONFLICT, _)) => {
                // another run took the slot first (Browse's best size box):
                // keep the place in line, that run starts this one when it ends
                lock_unpoisoned(&app.report_queue.waiting).push_front(next);
                return;
            }
            Err((_, why)) => {
                // checked when it was added, so this is rare (a full disk):
                // say so and go on with the one after it
                eprintln!("queued report {name:?} could not start: {why}");
                let mut status = lock_unpoisoned(&app.report);
                if !status.running {
                    *status = ReportStatus {
                        name,
                        error: format!("could not start: {why}"),
                        ..Default::default()
                    };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(name: &str, pot: f64) -> ReportRequest {
        serde_json::from_value(serde_json::json!({
            "name": name,
            "flops": 47,
            "spot": {
                "board": "AhKs2d", "range_oop": "QQ,JJ,AKs", "range_ip": "AA,KK,T9s",
                "starting_pot": pot, "effective_stack": 90.0,
                "oop": [{"bet": "33", "raise": "60", "donk": ""}, {"bet": "75", "raise": "60", "donk": ""}, {"bet": "75", "raise": "60", "donk": ""}],
                "ip": [{"bet": "33", "raise": "60", "donk": ""}, {"bet": "75", "raise": "60", "donk": ""}, {"bet": "75", "raise": "60", "donk": ""}],
            },
        }))
        .unwrap()
    }

    /// A report file as `write_report` leaves it.
    fn file(
        req: &ReportRequest,
        created: i64,
        seconds: &[f64],
        villain: bool,
    ) -> serde_json::Value {
        let mut spot = serde_json::to_value(&req.spot).unwrap();
        spot["board"] = serde_json::json!("7c7d2h");
        spot["positions"] = serde_json::json!(["BB", "BTN"]);
        serde_json::json!({
            "name": req.name, "created": created, "spot": spot,
            "villain": if villain { serde_json::json!({"name": "fish"}) } else { serde_json::Value::Null },
            "sweep_parent": null,
            "flops": seconds.iter().map(|s| serde_json::json!({"board": "AhKs2d", "seconds": s})).collect::<Vec<_>>(),
        })
    }

    #[test]
    fn pace_is_the_mean_seconds_per_flop_of_an_ordinary_report() {
        let req = request("a", 20.0);
        let pace = Pace::of(&file(&req, 5, &[10.0, 30.0], false)).unwrap();
        assert_eq!(pace.secs_per_flop, 20.0);
        assert!(!pace.villain);
        assert!(pace.key.is_some());
        // no timed flop yet, a size sweep, and a sweep's per-size report: no pace
        assert!(Pace::of(&file(&req, 5, &[], false)).is_none());
        let mut sweep = file(&req, 5, &[10.0], false);
        sweep["kind"] = serde_json::json!("sweep");
        assert!(Pace::of(&sweep).is_none());
        let mut variant = file(&req, 5, &[10.0], false);
        variant["sweep_parent"] = serde_json::json!("a");
        assert!(Pace::of(&variant).is_none());
        // the WHY part is timed apart from the solve
        let mut with_why = file(&req, 5, &[30.0, 50.0], false);
        with_why["flops"][0]["why_seconds"] = serde_json::json!(10.0);
        with_why["flops"][1]["why_seconds"] = serde_json::json!(20.0);
        let pace = Pace::of(&with_why).unwrap();
        assert_eq!((pace.secs_per_flop, pace.why_per_flop), (25.0, Some(15.0)));
        let mut wants = request("a", 20.0);
        wants.why = true;
        let e = estimate_for(std::slice::from_ref(&pace), &wants, 10).unwrap();
        assert_eq!((e.seconds, e.why_unknown), (400.0, false));
        assert_eq!(estimate_for(&[pace], &req, 10).unwrap().seconds, 250.0);
        // overlapped flops: 25 s were spent on the first (10 of them WHY) and
        // it made the report 18 s longer, of which 3 would not have been there
        // without WHY; the WHY of the second was all in its neighbours' shade
        let mut overlapped = file(&req, 5, &[25.0, 25.0], false);
        for (i, (why, wall)) in [(10.0, 18.0), (4.0, 20.0)].into_iter().enumerate() {
            overlapped["flops"][i]["why_seconds"] = serde_json::json!(why);
            overlapped["flops"][i]["wall_seconds"] = serde_json::json!(wall);
        }
        let pace = Pace::of(&overlapped).unwrap();
        assert_eq!((pace.secs_per_flop, pace.why_per_flop), (17.5, Some(1.5)));
        // asked for, and no report of this spot has timed it: said, not guessed
        let plain = Pace::of(&file(&req, 5, &[10.0], false)).unwrap();
        let e = estimate_for(&[plain], &wants, 10).unwrap();
        assert_eq!((e.seconds, e.why_unknown), (100.0, true));
        // a river board is no guide to a flop
        let mut river = file(&req, 5, &[10.0, 0.5], false);
        river["flops"][1]["board"] = serde_json::json!("AhKs2d7c3s");
        assert_eq!(Pace::of(&river).unwrap().secs_per_flop, 10.0);
        let mut on_rivers = request("a", 20.0);
        on_rivers.boards = Some(vec!["AhKs2d7c3s".into()]);
        let paces = [Pace::of(&file(&req, 5, &[10.0], false)).unwrap()];
        assert!(estimate_for(&paces, &on_rivers, 1).is_none());
    }

    #[test]
    fn estimate_prefers_a_report_of_the_same_spot() {
        let (a, b) = (request("a", 20.0), request("b", 60.0));
        let paces = vec![
            Pace::of(&file(&a, 1, &[10.0], false)).unwrap(),
            Pace::of(&file(&b, 9, &[100.0], false)).unwrap(),
        ];
        // board and seat names do not make it another spot
        let mut again = request("a again", 20.0);
        again.spot.board = "2c2d2h".into();
        again.spot.positions = Some(["SB".into(), "BB".into()]);
        let e = estimate_for(&paces, &again, 47).unwrap();
        assert_eq!((e.seconds, e.basis, e.from.as_str()), (470.0, "same", "a"));
        // an unknown spot goes by the newest report, marked as rough
        let e = estimate_for(&paces, &request("c", 33.0), 10).unwrap();
        assert_eq!(
            (e.seconds, e.basis, e.from.as_str()),
            (1000.0, "other", "b")
        );
        assert!(estimate_for(&[], &again, 47).is_none());
    }

    #[test]
    fn estimate_counts_the_player_model_and_the_sweep_solves() {
        let a = request("a", 20.0);
        let plain = vec![Pace::of(&file(&a, 1, &[10.0], false)).unwrap()];
        let mut vs: ReportRequest = request("a", 20.0);
        vs.villain = Some(
            serde_json::from_value(serde_json::json!({
                "player": 1, "name": "fish",
                "stats": {"cbet": [50.0, 50.0, 50.0], "fold_to_bet": [50.0, 50.0, 50.0],
                          "raise_bet": 8.0, "donk": 10.0, "bet_size": "min"},
            }))
            .unwrap(),
        );
        assert_eq!(estimate_for(&plain, &vs, 10).unwrap().seconds, 150.0);
        // a report that ran against a model is the closer match for one that will
        let both = vec![
            plain[0].clone(),
            Pace::of(&file(&a, 0, &[18.0], true)).unwrap(),
        ];
        assert_eq!(estimate_for(&both, &vs, 10).unwrap().seconds, 180.0);
        assert_eq!(estimate_for(&both, &a, 10).unwrap().seconds, 100.0);

        let mut sweep = request("a", 20.0);
        sweep.sweep = Some(
            serde_json::from_value(
                serde_json::json!({"player": 0, "sizes": [33, 75], "refine": 3}),
            )
            .unwrap(),
        );
        let e = estimate_for(&plain, &sweep, 10).unwrap();
        assert_eq!((e.seconds, e.basis), (500.0, "other"));
    }

    async fn post(
        app: &Router,
        uri: &str,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        use tower::ServiceExt;
        let response = app
            .clone()
            .oneshot(
                axum::http::Request::post(uri)
                    .header("content-type", "application/json")
                    .body(axum::body::Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&bytes).to_string();
        (
            status,
            serde_json::from_str(&text).unwrap_or(serde_json::json!(text)),
        )
    }

    #[tokio::test]
    async fn reports_wait_in_line_while_one_runs() {
        let state = Arc::new(AppState::default());
        // no library scan in a unit test: the pace is "listed, empty"
        state.report_queue.set_pace(Vec::new());
        let app = Router::new()
            .route("/api/reports/queue", post_route())
            .route("/api/reports/queue/remove", axum::routing::post(remove))
            .with_state(state.clone());
        // a report is running
        {
            let mut r = lock_unpoisoned(&state.report);
            r.running = true;
            r.name = "now".into();
        }
        let body = |name: &str| {
            let mut b = serde_json::json!({"name": name, "flops": 47});
            b["spot"] = serde_json::to_value(&request(name, 20.0).spot).unwrap();
            b
        };
        let (status, first) = post(&app, "/api/reports/queue", body("first")).await;
        assert_eq!(status, StatusCode::OK, "{first}");
        assert_eq!(
            (first["queued"].as_bool(), first["position"].as_u64()),
            (Some(true), Some(1))
        );
        let (_, second) = post(&app, "/api/reports/queue", body("second")).await;
        assert_eq!(second["position"], 2);
        // a name that is running or waiting is refused, however it is spelled
        for name in ["first", "now", "fi/rst", "First", "NOW"] {
            let (status, _) = post(&app, "/api/reports/queue", body(name)).await;
            assert_eq!(status, StatusCode::CONFLICT, "{name}");
        }
        // a bad request never joins the line
        let mut bad = body("third");
        bad["spot"]["starting_pot"] = serde_json::json!(-1.0);
        let (status, _) = post(&app, "/api/reports/queue", bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let entries = state.report_queue.entries();
        assert_eq!(
            entries
                .iter()
                .map(|e| (e.name.as_str(), e.flops, e.kind))
                .collect::<Vec<_>>(),
            vec![("first", 47, "report"), ("second", 47, "report")]
        );
        // while the slot is taken, the next report keeps its place
        start_next(&state);
        assert_eq!(state.report_queue.entries()[0].name, "first");

        let (_, gone) = post(
            &app,
            "/api/reports/queue/remove",
            serde_json::json!({"id": first["id"]}),
        )
        .await;
        assert_eq!(gone["removed"], true);
        let (_, gone) = post(
            &app,
            "/api/reports/queue/remove",
            serde_json::json!({"id": first["id"]}),
        )
        .await;
        assert_eq!(gone["removed"], false);
        assert_eq!(state.report_queue.entries().len(), 1);
        assert_eq!(state.report_queue.entries()[0].name, "second");
    }

    #[tokio::test]
    async fn reports_queue_while_my_hands_runs() {
        let state = Arc::new(AppState::default());
        state.report_queue.set_pace(Vec::new());
        let app = Router::new()
            .route("/api/reports/queue", post_route())
            .with_state(state.clone());
        // Simulate a finished earlier report and an active My Hands check.
        {
            let mut r = lock_unpoisoned(&state.report);
            r.running = false;
            r.name = "earlier".into();
        }
        state.hands.set_running_for_test(true);

        let body = |name: &str| {
            let mut b = serde_json::json!({"name": name, "flops": 47});
            b["spot"] = serde_json::to_value(&request(name, 20.0).spot).unwrap();
            b
        };
        // Re-running an earlier (non-running) report name must queue, not 409.
        let (status, first) = post(&app, "/api/reports/queue", body("earlier")).await;
        assert_eq!(status, StatusCode::OK, "{first}");
        assert_eq!(
            (first["queued"].as_bool(), first["position"].as_u64()),
            (Some(true), Some(1))
        );
        assert_eq!(first["behind_hands"].as_bool(), Some(true));
        // Duplicate of a waiting name still 409s.
        let (status, _) = post(&app, "/api/reports/queue", body("earlier")).await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, second) = post(&app, "/api/reports/queue", body("next")).await;
        assert_eq!(status, StatusCode::OK, "{second}");
        assert_eq!(
            (second["queued"].as_bool(), second["position"].as_u64()),
            (Some(true), Some(2))
        );
        state.hands.set_running_for_test(false);
    }

    fn post_route() -> axum::routing::MethodRouter<Arc<AppState>> {
        axum::routing::post(add)
    }
}
