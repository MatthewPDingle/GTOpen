//! Size-sweep reports ("dynamic sizing", feature #8): for each board, solve
//! one single-size tree per candidate size of ONE player's first bet on the
//! root street, keep the size with the highest EV for that player, refine
//! between the best size's neighbours with a golden-section search, and
//! report ties when EV gaps sit inside the solves' combined exploitability.
//! The pure math lives in `solver::size_sweep`; this file drives the solves
//! through the ordinary report machinery (`solve_board`).
//!
//! On disk a sweep is `<name>.json` with `"kind": "sweep"` (per-board points
//! and verdicts plus the all-board summary, no line summaries), and, unless
//! `keep_variants` is off, one ordinary browsable report per grid size named
//! `<name> size <label>` with `"sweep_parent": <name>`. Refinement solves
//! are recorded as points only: their sizes differ per board.

use solver::size_sweep::{self, BoardSweep, SizePoint};
use solver::warm::{WarmSource, WARM_CLOCK};

use super::*;

/// Warm starts are on unless SOLVER_WARM=0 (a test switch, to time a size
/// comparison both ways; not a setting).
pub(crate) fn warm_enabled() -> bool {
    std::env::var("SOLVER_WARM").as_deref() != Ok("0")
}

/// A solve starts from a kept one only when their sizes are at most this far
/// apart, as a ratio. Neighbours on a grid are closer (25 to 33, 75 to 125)
/// and every such pair tested took fewer rounds warm. At twice the size 20
/// of 21 did, at three times 12 of 14, and a size five times the other was
/// no head start at all, so further apart than this a solve starts cold.
pub(crate) const WARM_REACH: f64 = 2.0;

/// What a size comparison keeps of a board's finished solves, so that the
/// next size starts from a neighbour's solve and not from nothing
/// (`solver::warm`). Two solves at most: the latest one, and the one with the
/// best EV so far when that is another. The sizes of the grid are solved in
/// order, so the latest is the nearest there; the fine search then probes
/// around the best size, where one of the two is always close.
///
/// A kept solve is its regrets, half of what the solve itself held. They are
/// counted against the memory cap with the new tree (`start`), and a
/// comparison that has no room for them runs as it always did.
#[derive(Default)]
pub(crate) struct Carry {
    board: String,
    /// The size being solved.
    size: f64,
    kept: Vec<Kept>,
    /// What the solve in progress left, until its EV is known (`filed`).
    fresh: Option<WarmSource>,
    /// The size the solve in progress started from, if any.
    from: Option<f64>,
}

struct Kept {
    size: f64,
    ev_pct: f64,
    source: WarmSource,
}

impl Carry {
    fn held_mb(&self) -> f64 {
        self.kept.iter().map(|k| k.source.bytes()).sum::<u64>() as f64 / 1e6
    }

    /// The kept solve nearest to the size being solved (sizes compare by ratio).
    fn nearest(&self) -> Option<usize> {
        let far = |k: &Kept| (k.size / self.size).ln().abs();
        (0..self.kept.len()).min_by(|&a, &b| far(&self.kept[a]).total_cmp(&far(&self.kept[b])))
    }

    /// A solve of `size` on `board` is about to start.
    fn begin(&mut self, board: &str, size: f64) {
        if self.board != board || !warm_enabled() {
            self.kept.clear();
            self.board = board.to_string();
        }
        self.size = size;
        self.fresh = None;
        self.from = None;
    }

    /// Start `solver` (new, `arena_mb` of data) from the nearest kept solve.
    /// Returns where its round count begins: `WARM_CLOCK`, or 0 for a solve
    /// from nothing.
    pub(crate) fn start(&mut self, solver: &mut Solver, arena_mb: f64, cap_mb: f64) -> u32 {
        // the cap was a budget for one solve: what is kept comes out of it
        while !self.kept.is_empty() && arena_mb + self.held_mb() > cap_mb {
            let near = self.nearest().unwrap_or(0);
            let drop = if self.kept.len() > 1 { 1 - near } else { near };
            self.kept.remove(drop);
        }
        let Some(i) = self.nearest() else {
            return 0;
        };
        if (self.kept[i].size / self.size).ln().abs() > WARM_REACH.ln() + 1e-9 {
            return 0;
        }
        match solver.warm_start(&self.kept[i].source, WARM_CLOCK) {
            Ok(_) => {
                self.from = Some(self.kept[i].size);
                WARM_CLOCK
            }
            Err(_) => 0,
        }
    }

    /// The solve is finished and read: its regrets are for the next size.
    pub(crate) fn leave(&mut self, solver: Solver) {
        if warm_enabled() {
            self.fresh = Some(solver.into_warm_source());
        }
    }

    /// The same from a solver that is still needed: a copy, when there is
    /// room for it.
    pub(crate) fn leave_copy(&mut self, solver: &Solver, arena_mb: f64, cap_mb: f64) {
        if !warm_enabled() {
            return;
        }
        let copy_mb = solver.regret_bytes() as f64 / 1e6;
        while !self.kept.is_empty() && arena_mb + self.held_mb() + copy_mb > cap_mb {
            self.kept.remove(0);
        }
        if arena_mb + copy_mb <= cap_mb {
            self.fresh = Some(solver.warm_source());
        }
    }

    /// File what the finished solve left, now that its EV is known: it is
    /// the latest, the best so far stays, anything else goes.
    fn filed(&mut self, ev_pct: f64) {
        let Some(source) = self.fresh.take() else {
            return;
        };
        let best = (0..self.kept.len())
            .max_by(|&a, &b| self.kept[a].ev_pct.total_cmp(&self.kept[b].ev_pct));
        let mut keep = Vec::with_capacity(2);
        if let Some(b) = best {
            let k = self.kept.swap_remove(b);
            if k.ev_pct > ev_pct {
                keep.push(k);
            }
        }
        keep.push(Kept {
            size: self.size,
            ev_pct,
            source,
        });
        self.kept = keep;
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SweepSpec {
    /// The player whose first bet on the root street is swept: 0 = OOP, 1 = IP.
    pub player: usize,
    /// Candidate sizes, % pot.
    #[serde(default = "dflt_sizes")]
    pub sizes: Vec<f64>,
    /// Convergence target per solve, % pot.
    #[serde(default = "dflt_target")]
    pub target: f64,
    /// Golden-section refinement solves per board (0 = grid only).
    #[serde(default = "dflt_refine")]
    pub refine: usize,
    #[serde(default = "dflt_iters")]
    pub max_iterations: u32,
    /// Write each grid size as an ordinary browsable report.
    #[serde(default = "dflt_keep")]
    pub keep_variants: bool,
}
fn dflt_sizes() -> Vec<f64> {
    size_sweep::DEFAULT_SIZES.to_vec()
}
fn dflt_target() -> f64 {
    size_sweep::DEFAULT_TARGET
}
fn dflt_refine() -> usize {
    size_sweep::DEFAULT_REFINE
}
fn dflt_iters() -> u32 {
    1000
}
fn dflt_keep() -> bool {
    true
}

const MAX_SIZES: usize = 12;
const MAX_REFINE: usize = 8;

/// Root street index (0 flop, 1 turn, 2 river) of a checked board.
pub(crate) fn street_of(board: &str) -> usize {
    solver::cards::parse_cards(board)
        .map(|c| c.len().clamp(3, 5) - 3)
        .unwrap_or(0)
}

/// The spot with `player`'s first bet on `street` replaced by one size.
pub(crate) fn spot_with_size(
    spot: &SpotRequest,
    player: usize,
    street: usize,
    size: f64,
) -> Result<SpotRequest, String> {
    let mut sr = spot.clone();
    let side = if player == 0 { &mut sr.oop } else { &mut sr.ip };
    let Some(st) = side.get_mut(street) else {
        return Err("sizing needs flop, turn and river entries for both players".into());
    };
    st.bet = size_sweep::size_token(size);
    Ok(sr)
}

fn variant_name(name: &str, size: f64) -> String {
    format!("{} size {}", name.trim(), size_sweep::size_label(size))
}

pub(crate) fn validate(spec: &SweepSpec, req: &ReportRequest) -> Result<(), String> {
    if spec.player > 1 {
        return Err("sweep player must be 0 (OOP) or 1 (IP)".into());
    }
    let grid = size_sweep::normalize_sizes(&spec.sizes);
    if grid.len() != spec.sizes.len() {
        return Err("sweep sizes must be distinct positive numbers (% pot)".into());
    }
    if grid.is_empty() || grid.len() > MAX_SIZES {
        return Err(format!("give 1 to {MAX_SIZES} sweep sizes"));
    }
    if grid.iter().any(|s| *s > 1000.0) {
        return Err("sweep sizes are % pot and at most 1000".into());
    }
    if !(spec.target.is_finite() && spec.target > 0.0) {
        return Err("sweep target must be a positive % of the pot".into());
    }
    if spec.refine > MAX_REFINE {
        return Err(format!("at most {MAX_REFINE} refinement solves per board"));
    }
    if spec.max_iterations == 0 {
        return Err("sweep max_iterations must be positive".into());
    }
    if req
        .villain
        .as_ref()
        .is_some_and(|v| v.player == spec.player)
    {
        return Err("the swept player must be the hero, not the locked villain".into());
    }
    for street in 0..3 {
        let mut probe = spot_with_size(&req.spot, spec.player, street, grid[0])?;
        probe.board = "AhKs2d".into();
        probe.to_spot_config()?;
    }
    for &s in &grid {
        report_path(&variant_name(&req.name, s))?;
    }
    Ok(())
}

fn write_json_atomic(path: &std::path::Path, v: &serde_json::Value) -> Result<(), String> {
    let text = serde_json::to_string(v).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

struct Variant {
    size: f64,
    req: ReportRequest,
    path: std::path::PathBuf,
    lines_dir: std::path::PathBuf,
    rows: Vec<serde_json::Value>,
}

/// The sweep file: per-board rows + the all-board summary.
fn sweep_json(
    req: &ReportRequest,
    spec: &SweepSpec,
    grid: &[f64],
    variants: &[Variant],
    rows: &[serde_json::Value],
    boards: &[BoardSweep],
    complete: bool,
) -> serde_json::Value {
    serde_json::json!({
        "name": req.name,
        "kind": "sweep",
        "created": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        "spot": req.spot,
        "villain": req.villain,
        "sweep": spec,
        "grid": grid,
        "target_pct": spec.target,
        "complete": complete,
        "lines": false,
        "variants": variants.iter().map(|v| serde_json::json!({"size": v.size, "name": v.req.name})).collect::<Vec<_>>(),
        "flops": rows,
        "summary": size_sweep::summarize(grid, boards),
    })
}

/// How often the choosing player bets at his first decision of the street
/// (root for OOP, after a root check for IP), reach-weighted.
fn bet_freq(b: &BoardSolve, player: usize) -> Option<f64> {
    let node = if player == 0 {
        b.root.as_ref()?
    } else {
        &b.vs_check
    };
    if node.get("actor")?.as_u64()? as usize != player {
        return None;
    }
    let kinds = node.get("kinds")?.as_array()?;
    let freqs = node.get("freqs")?.as_array()?;
    let check: f64 = kinds
        .iter()
        .zip(freqs)
        .filter(|(k, _)| k.as_str() == Some("check"))
        .filter_map(|(_, f)| f.as_f64())
        .sum();
    Some((1.0 - check).clamp(0.0, 1.0))
}

/// One candidate size solved on one board: the summary point and the
/// details the Best size view shows.
#[allow(clippy::too_many_arguments)] // the sweep's solve context, passed as plain pieces by its call sites
fn solve_size(
    stop: &AtomicBool,
    req: &ReportRequest,
    spec: &SweepSpec,
    board: &str,
    size: f64,
    refined: bool,
    storage: StoragePolicy,
    cap_mb: f64,
    lines_dir: Option<&std::path::Path>,
    carry: &mut Carry,
) -> Result<(SizePoint, serde_json::Value, BoardSolve), BoardErr> {
    let sr =
        spot_with_size(&req.spot, spec.player, street_of(board), size).map_err(BoardErr::Failed)?;
    carry.begin(board, size);
    let b = solve_board(
        stop,
        &sr,
        board,
        req.villain.as_ref(),
        spec.max_iterations,
        spec.target,
        storage,
        cap_mb,
        lines_dir,
        false,
        None,
        Some(carry),
    )?;
    let pot = req.spot.starting_pot;
    let ev = |p: usize| {
        b.players
            .get(p)
            .and_then(|x| x.get("ev"))
            .and_then(|x| x.as_f64())
            .unwrap_or(0.0)
    };
    let point = SizePoint {
        size,
        ev_pct: ev(spec.player) / pot * 100.0,
        exploit_pct: b.adapt_exploit_pct.unwrap_or(b.exploit_pct),
        refined,
    };
    carry.filed(point.ev_pct);
    let detail = serde_json::json!({
        "size": size, "refined": refined, "ev_pct": point.ev_pct, "exploit_pct": point.exploit_pct,
        "ev": [ev(0), ev(1)], "bet_freq": bet_freq(&b, spec.player),
        "iterations": b.iterations, "seconds": b.seconds, "engine": b.engine,
        // the size whose solve this one started from (null: from nothing)
        "warm_from": carry.from,
    });
    Ok((point, detail, b))
}

pub(crate) fn start(
    state: Arc<AppState>,
    req: ReportRequest,
    path: std::path::PathBuf,
    flops: Vec<(String, u32)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut spec = req.sweep.clone().expect("sweep request");
    let grid = size_sweep::normalize_sizes(&spec.sizes);
    spec.sizes = grid.clone();
    let street0 = street_of(&flops[0].0);
    let mut variants = Vec::new();
    if spec.keep_variants {
        for &size in &grid {
            let name = variant_name(&req.name, size);
            let mut vreq = req.clone();
            vreq.spot =
                spot_with_size(&req.spot, spec.player, street0, size).map_err(bad_request)?;
            vreq.name = name.clone();
            vreq.sweep = None;
            vreq.sweep_parent = Some(req.name.clone());
            vreq.target = spec.target;
            vreq.max_iterations = spec.max_iterations;
            variants.push(Variant {
                size,
                path: report_path(&name).map_err(bad_request)?,
                lines_dir: report_lines_dir(&name).map_err(bad_request)?,
                req: vreq,
                rows: Vec::new(),
            });
        }
    }
    let own_lines_dir = report_lines_dir(&req.name).map_err(bad_request)?;
    let variant_names: Vec<String> = variants.iter().map(|v| v.req.name.clone()).collect();
    claim_report_with_variants(&state, &req.name, flops.len(), variant_names)?;
    // a sweep's own name holds no line summaries; a re-run must not inherit
    // boards from an older run of any of its variants, nor the variants of
    // sizes (and maybe a spot) that only the older run had
    let _ = std::fs::remove_dir_all(&own_lines_dir);
    delete_variants(&path);
    for v in &variants {
        let _ = std::fs::remove_dir_all(&v.lines_dir);
        if let Err(e) = std::fs::create_dir_all(&v.lines_dir) {
            {
                let mut r = lock_unpoisoned(&state.report);
                r.running = false;
                r.variants.clear();
            }
            crate::report_queue::start_next(&state);
            return Err(bad_request(e.to_string()));
        }
    }
    let solves_per_board = grid.len() + spec.refine;
    let app = state.clone();
    std::thread::spawn(move || {
        let t0 = std::time::Instant::now();
        // Same unwind guard as report_run: a panic must not leave the
        // report status running forever.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run(&app, &req, &spec, &grid, &path, &flops, &mut variants, t0)
        }));
        let mut r = lock_unpoisoned(&app.report);
        r.running = false;
        r.variants.clear();
        r.step.clear();
        r.seconds = t0.elapsed().as_secs_f64();
        match outcome {
            Ok((done, err)) => {
                r.done = done;
                r.error = err;
                drop(r); // the next report in the queue takes this lock
            }
            Err(p) => {
                let msg = format!("report crashed: {}", panic_msg(p.as_ref()));
                eprintln!("sweep worker panicked: {}", panic_msg(p.as_ref()));
                r.error = msg.clone();
                drop(r);
                mark_report_failed(&path, &msg);
            }
        }
        crate::report_queue::start_next(&app);
    });
    Ok(Json(
        serde_json::json!({"ok": true, "kind": "sweep", "solves_per_board": solves_per_board}),
    ))
}

#[allow(clippy::too_many_arguments)]
fn run(
    app: &AppState,
    req: &ReportRequest,
    spec: &SweepSpec,
    grid: &[f64],
    path: &std::path::Path,
    flops: &[(String, u32)],
    variants: &mut [Variant],
    t0: std::time::Instant,
) -> (usize, String) {
    let mut rows: Vec<serde_json::Value> = Vec::new();
    let mut boards: Vec<BoardSweep> = Vec::new();
    let mut err = String::new();
    let mut stopped = false;
    let write_all = |rows: &[serde_json::Value],
                     boards: &[BoardSweep],
                     variants: &[Variant],
                     complete: bool| {
        let mut res = write_json_atomic(
            path,
            &sweep_json(req, spec, grid, variants, rows, boards, complete),
        );
        for v in variants {
            if let Err(e) = write_report(&v.path, &v.req, &v.rows, complete) {
                res = res.and(Err(e));
            }
        }
        res
    };
    // claim the files up front (empty partials), like report_run
    let _ = write_all(&rows, &boards, variants, false);
    let storage = batch_storage_policy();
    let cap_mb = mem_cap_beside_mb();
    let mut carry = Carry::default();
    let stop = &app.report_stop;
    let status = |i: usize, board: &str, step: String| {
        let mut r = lock_unpoisoned(&app.report);
        r.done = i;
        r.board = board.to_string();
        r.step = step;
        r.seconds = t0.elapsed().as_secs_f64();
    };
    'boards: for (i, (board, weight)) in flops.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            stopped = true;
            break;
        }
        let mut points: Vec<SizePoint> = Vec::new();
        let mut details: Vec<serde_json::Value> = Vec::new();
        // variant rows are committed only once the whole board is done, so
        // a STOP mid-board leaves every file at the same set of boards
        let mut vrows: Vec<serde_json::Value> = Vec::new();
        for (k, &size) in grid.iter().enumerate() {
            status(
                i,
                board,
                format!(
                    "size {}% ({}/{})",
                    size_sweep::size_token(size),
                    k + 1,
                    grid.len()
                ),
            );
            let lines_dir = variants.get(k).map(|v| v.lines_dir.as_path());
            match solve_size(
                stop, req, spec, board, size, false, storage, cap_mb, lines_dir, &mut carry,
            ) {
                Ok((p, d, b)) => {
                    points.push(p);
                    details.push(d);
                    vrows.push(b.row(board, *weight));
                }
                Err(BoardErr::Stopped) => {
                    stopped = true;
                    break 'boards;
                }
                Err(BoardErr::Failed(e)) => {
                    err = e;
                    break 'boards;
                }
            }
        }
        let mut n_refine = 0;
        let refined = size_sweep::refine(&mut points, spec.refine, |size| {
            n_refine += 1;
            status(
                i,
                board,
                format!(
                    "refine {}% ({}/{})",
                    size_sweep::size_token(size),
                    n_refine,
                    spec.refine
                ),
            );
            let (p, d, _) = solve_size(
                stop, req, spec, board, size, true, storage, cap_mb, None, &mut carry,
            )?;
            details.push(d);
            Ok(p)
        });
        let edge = match refined {
            Ok(edge) => edge,
            Err(BoardErr::Stopped) => {
                stopped = true;
                break;
            }
            Err(BoardErr::Failed(e)) => {
                err = e;
                break;
            }
        };
        let Some(verdict) = size_sweep::verdict(&points, edge) else {
            continue;
        };
        details.sort_by(|a, b| {
            a["size"]
                .as_f64()
                .unwrap_or(0.0)
                .partial_cmp(&b["size"].as_f64().unwrap_or(0.0))
                .unwrap()
        });
        rows.push(serde_json::json!({
            "board": board, "weight": weight, "points": details, "verdict": verdict,
        }));
        boards.push(BoardSweep {
            board: board.clone(),
            weight: *weight,
            points,
            verdict,
        });
        for (v, row) in variants.iter_mut().zip(vrows) {
            v.rows.push(row);
        }
        lock_unpoisoned(&app.report_cache).clear();
        let _ = write_all(&rows, &boards, variants, false);
    }
    let done = rows.len();
    if let Err(e) = write_all(&rows, &boards, variants, err.is_empty() && !stopped) {
        if err.is_empty() {
            err = e;
        }
    }
    if !err.is_empty() {
        mark_report_failed(path, &err);
        for v in variants.iter() {
            mark_report_failed(&v.path, &err);
        }
    }
    (done, err)
}

/// The variant report names a sweep file lists (for delete).
pub(crate) fn variant_names(sweep: &serde_json::Value) -> Vec<String> {
    sweep
        .get("variants")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.get("name")?.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// River, OOP to act with a perfectly polarized range (sets + air) into
    /// a pure bluff-catcher: the bettor's equilibrium EV rises with the bet
    /// size, so the sweep must pick the largest candidate and flag the edge.
    fn polar_river() -> ReportRequest {
        let spot: SpotRequest = serde_json::from_value(serde_json::json!({
            "board": "Ks9h5d3c2s",
            "range_oop": "KK,99,QJs,QTs,JTs",
            "range_ip": "AK",
            "starting_pot": 10.0,
            "effective_stack": 100.0,
            "allin_threshold": 100,
            "max_raises": 0,
            "oop": [
                {"bet": "50", "raise": "", "donk": ""},
                {"bet": "50", "raise": "", "donk": ""},
                {"bet": "50", "raise": "", "donk": ""}
            ],
            "ip": [
                {"bet": "", "raise": "", "donk": ""},
                {"bet": "", "raise": "", "donk": ""},
                {"bet": "", "raise": "", "donk": ""}
            ]
        }))
        .unwrap();
        serde_json::from_value::<ReportRequest>(serde_json::json!({
            "name": "unit sweep", "spot": spot, "boards": ["Ks9h5d3c2s"],
            "sweep": {"player": 0, "sizes": [25, 50, 100, 200], "target": 0.05,
                      "refine": 3, "max_iterations": 4000, "keep_variants": false}
        }))
        .unwrap()
    }

    #[test]
    fn sweep_requests_validate() {
        let req = polar_river();
        let spec = req.sweep.clone().unwrap();
        validate(&spec, &req).unwrap();
        for bad in [
            serde_json::json!({"player": 2}),
            serde_json::json!({"player": 0, "sizes": []}),
            serde_json::json!({"player": 0, "sizes": [33, 33]}),
            serde_json::json!({"player": 0, "sizes": [-5]}),
            serde_json::json!({"player": 0, "target": 0}),
            serde_json::json!({"player": 0, "refine": 9}),
        ] {
            let spec: SweepSpec = serde_json::from_value(bad.clone()).unwrap();
            assert!(validate(&spec, &req).is_err(), "{bad}");
        }
        let spec: SweepSpec = serde_json::from_value(serde_json::json!({"player": 1})).unwrap();
        assert_eq!(spec.sizes, size_sweep::DEFAULT_SIZES.to_vec());
        assert_eq!(spec.target, 0.15);
        assert!(spec.keep_variants);
        assert!(
            serde_json::from_value::<SweepSpec>(serde_json::json!({"player": 0, "size": [5]}))
                .is_err()
        );
        let sr = spot_with_size(&req.spot, 1, 0, 12.5).unwrap();
        assert_eq!(sr.ip[0].bet, "12.5");
        assert_eq!(sr.oop[0].bet, "50");
        assert_eq!(variant_name("BTN v BB", 12.5), "BTN v BB size 12_5");
    }

    /// The polar river's sizes solved in order with `carry`: the points and
    /// the details (rounds, what each started from).
    fn solve_sizes(carry: &mut Carry, sizes: &[f64]) -> Vec<(SizePoint, serde_json::Value)> {
        let req = polar_river();
        let spec = req.sweep.clone().unwrap();
        let stop = AtomicBool::new(false);
        sizes
            .iter()
            .map(|&size| {
                let (p, d, _) = solve_size(
                    &stop,
                    &req,
                    &spec,
                    "Ks9h5d3c2s",
                    size,
                    false,
                    StoragePolicy::Fixed(Storage::Compressed),
                    1e6,
                    None,
                    carry,
                )
                .unwrap_or_else(|_| panic!("solve of {size} failed"));
                (p, d)
            })
            .collect()
    }

    #[test]
    fn each_size_starts_from_its_neighbour_and_agrees_with_a_cold_solve() {
        let sizes = [25.0, 50.0, 100.0, 200.0];
        let mut carry = Carry::default();
        let warm = solve_sizes(&mut carry, &sizes);
        let cold: Vec<_> = sizes
            .iter()
            .flat_map(|&s| solve_sizes(&mut Carry::default(), &[s]))
            .collect();
        let rounds = |v: &[(SizePoint, serde_json::Value)]| -> u64 {
            v.iter()
                .map(|(_, d)| d["iterations"].as_u64().unwrap())
                .sum()
        };
        for (k, ((w, wd), (c, cd))) in warm.iter().zip(&cold).enumerate() {
            assert!(cd["warm_from"].is_null());
            match k {
                0 => assert!(wd["warm_from"].is_null(), "the first size has no neighbour"),
                _ => assert_eq!(wd["warm_from"], sizes[k - 1], "size {}", sizes[k]),
            }
            // the same accuracy, so the same EV within it
            assert!(
                w.exploit_pct <= 0.05 + 1e-9,
                "{}: {}",
                w.size,
                w.exploit_pct
            );
            assert!(
                (w.ev_pct - c.ev_pct).abs() <= w.exploit_pct + c.exploit_pct + 1e-6,
                "{}: warm EV {} vs cold {}",
                w.size,
                w.ev_pct,
                c.ev_pct
            );
            // rounds are the solve's own, not counted from the warm clock
            assert_eq!(wd["iterations"].as_u64().unwrap() % 20, 0, "{wd}");
        }
        assert!(
            rounds(&warm[1..]) < rounds(&cold[1..]),
            "warm {} rounds, cold {}",
            rounds(&warm[1..]),
            rounds(&cold[1..])
        );
        // EV rises with the size here, so the latest solve is also the best:
        // one solve is kept, and a new board starts from nothing
        assert_eq!(carry.kept.len(), 1);
        assert_eq!(carry.kept[0].size, 200.0);
        carry.begin("Ks9h5d3c2h", 50.0);
        assert!(carry.kept.is_empty());
    }

    #[test]
    fn the_latest_and_the_best_solve_are_kept_and_the_nearest_is_used() {
        let source = || {
            let req = polar_river();
            let cfg = req.spot.to_spot_config().unwrap();
            Solver::with_storage(Arc::new(Spot::new(cfg).unwrap()), Storage::F32).into_warm_source()
        };
        let mut carry = Carry::default();
        let board = "Ks9h5d3c2s";
        // a grid whose EV peaks at 50
        for (size, ev) in [(25.0, 1.0), (50.0, 3.0), (75.0, 2.0), (125.0, 0.5)] {
            carry.begin(board, size);
            carry.fresh = Some(source());
            carry.filed(ev);
        }
        let mut sizes: Vec<f64> = carry.kept.iter().map(|k| k.size).collect();
        sizes.sort_by(f64::total_cmp);
        assert_eq!(sizes, vec![50.0, 125.0], "the best and the latest");
        // the fine search probes beside the best size: it starts from there
        carry.begin(board, 60.0);
        assert_eq!(carry.kept[carry.nearest().unwrap()].size, 50.0);
        carry.fresh = Some(source());
        carry.filed(3.5);
        // the probe is now both the latest and the best
        assert_eq!(carry.kept.len(), 1);
        assert_eq!(carry.kept[0].size, 60.0);
        let req = polar_river();
        let new_solver = |size: f64| {
            let cfg = spot_with_size(&req.spot, 0, 2, size)
                .unwrap()
                .to_spot_config()
                .unwrap();
            Solver::with_storage(Arc::new(Spot::new(cfg).unwrap()), Storage::F32)
        };
        // a size far from everything kept starts cold, and nothing is lost
        let mut solver = new_solver(200.0);
        carry.begin(board, 200.0);
        assert_eq!(carry.start(&mut solver, 1.0, 1e6), 0);
        assert_eq!(carry.kept.len(), 1);
        let mut solver = new_solver(100.0);
        carry.begin(board, 100.0);
        assert_eq!(carry.start(&mut solver, 1.0, 1e6), WARM_CLOCK);
        assert_eq!(carry.from, Some(60.0));
        // no room under the cap: what is kept goes, the solve starts cold
        let mut solver = new_solver(55.0);
        carry.begin(board, 55.0);
        assert_eq!(carry.start(&mut solver, 10.0, 10.0), 0);
        assert!(carry.kept.is_empty());
        assert_eq!(solver.iteration, 0);
    }

    #[test]
    fn polarized_river_bettor_picks_the_largest_size() {
        let req = polar_river();
        let spec = req.sweep.clone().unwrap();
        let stop = AtomicBool::new(false);
        let board = "Ks9h5d3c2s";
        let mut points = Vec::new();
        let mut freqs = Vec::new();
        for &size in &spec.sizes {
            let (p, d, _) = solve_size(
                &stop,
                &req,
                &spec,
                board,
                size,
                false,
                StoragePolicy::Fixed(Storage::F32),
                1e6,
                None,
                &mut Carry::default(),
            )
            .unwrap_or_else(|e| match e {
                BoardErr::Failed(e) => panic!("{e}"),
                BoardErr::Stopped => panic!("stopped"),
            });
            assert!(
                p.exploit_pct <= 0.05 + 1e-9,
                "{size}: exploit {}",
                p.exploit_pct
            );
            freqs.push(d["bet_freq"].as_f64().unwrap());
            points.push(p);
        }
        for w in points.windows(2) {
            assert!(
                w[1].ev_pct > w[0].ev_pct,
                "EV must rise with size: {points:?}"
            );
        }
        // and by the textbook amount: value bets win P + bP/(1+b) against a
        // caller who calls 1/(1+b), bluffs and checks win 0, so the bettor's
        // EV is proportional to (1+2b)/(1+b)
        let theory = |pct: f64| {
            let b = pct / 100.0;
            (1.0 + 2.0 * b) / (1.0 + b)
        };
        for p in &points {
            let ratio = p.ev_pct / points[0].ev_pct;
            let want = theory(p.size) / theory(points[0].size);
            assert!(
                (ratio - want).abs() < 0.005,
                "{}: EV ratio {ratio} vs theory {want}",
                p.size
            );
        }
        // polarized bettor: bets all value + some air; a bigger bet bluffs
        // MORE (b/(1+b) of the value), so the bet frequency rises too
        for w in freqs.windows(2) {
            assert!(w[1] > w[0] - 1e-3, "bet frequencies {freqs:?}");
        }
        let edge = size_sweep::refine(&mut points, spec.refine, |_| -> Result<SizePoint, ()> {
            panic!("an edge optimum must not refine")
        })
        .unwrap();
        let v = size_sweep::verdict(&points, edge).unwrap();
        assert_eq!(v.best, 200.0);
        assert!(v.edge);
        assert_eq!(
            v.ties,
            vec![200.0],
            "EV gaps here are far above solver noise"
        );
    }
}
